//! Transport abstraction, TLS 1.3 + channel-bound mutual authentication,
//! and bounded length-prefixed frame/chunk I/O.

use std::net::SocketAddr;

use hs_protocol::{
    ControlMessage, DeviceInfo, MAX_CHUNK_BYTES, MAX_CONTROL_FRAME_BYTES, PROTOCOL_VERSION,
    ProtocolError,
};
use hs_security::{
    DeviceIdentity, SecurityError, TlsServerMaterials, build_auth_transcript,
    build_tls_client_config, fingerprint_for_public_key,
};
use rand::RngCore;
use rand::rngs::OsRng;
use rustls::pki_types::ServerName;
use thiserror::Error;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_rustls::{TlsAcceptor, TlsConnector, TlsStream};

#[derive(Debug, Error)]
pub enum NetworkError {
    #[error("network I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("protocol error: {0}")]
    Protocol(#[from] ProtocolError),
    #[error("security error: {0}")]
    Security(#[from] SecurityError),
    #[error("tls handshake failed: {0}")]
    Tls(String),
    #[error("peer authentication failed: {0}")]
    Authentication(String),
    #[error("unexpected handshake message")]
    UnexpectedHandshake,
}

/// An authenticated, TLS-encrypted peer session.
pub struct AuthenticatedSession<S> {
    pub stream: S,
    pub peer_device: DeviceInfo,
}

/// Writes a length-prefixed JSON control frame with bounded size enforcement.
pub async fn write_control_frame<W: AsyncWrite + Unpin>(
    writer: &mut W,
    message: &ControlMessage,
) -> Result<(), NetworkError> {
    let payload =
        serde_json::to_vec(message).map_err(|e| ProtocolError::Serialization(e.to_string()))?;
    if payload.len() > MAX_CONTROL_FRAME_BYTES {
        return Err(ProtocolError::FrameTooLarge(payload.len(), MAX_CONTROL_FRAME_BYTES).into());
    }
    let len = payload.len() as u32;
    writer.write_all(&len.to_be_bytes()).await?;
    writer.write_all(&payload).await?;
    writer.flush().await?;
    Ok(())
}

/// Reads a length-prefixed JSON control frame, rejecting oversized payloads before allocation.
pub async fn read_control_frame<R: AsyncRead + Unpin>(
    reader: &mut R,
) -> Result<ControlMessage, NetworkError> {
    let mut len_buf = [0u8; 4];
    reader.read_exact(&mut len_buf).await?;
    let len = u32::from_be_bytes(len_buf) as usize;
    if len > MAX_CONTROL_FRAME_BYTES {
        return Err(ProtocolError::FrameTooLarge(len, MAX_CONTROL_FRAME_BYTES).into());
    }
    let mut payload = vec![0u8; len];
    reader.read_exact(&mut payload).await?;
    let msg = serde_json::from_slice(&payload)
        .map_err(|e| ProtocolError::Serialization(e.to_string()))?;
    Ok(msg)
}

/// Writes raw chunk bytes directly (length is already declared in `ChunkHeader`).
pub async fn write_chunk_bytes<W: AsyncWrite + Unpin>(
    writer: &mut W,
    bytes: &[u8],
) -> Result<(), NetworkError> {
    if bytes.len() > MAX_CHUNK_BYTES {
        return Err(ProtocolError::FrameTooLarge(bytes.len(), MAX_CHUNK_BYTES).into());
    }
    writer.write_all(bytes).await?;
    Ok(())
}

/// Reads exactly `len` chunk bytes into `buf`, enforcing `MAX_CHUNK_BYTES`.
pub async fn read_chunk_bytes<R: AsyncRead + Unpin>(
    reader: &mut R,
    len: usize,
    buf: &mut Vec<u8>,
) -> Result<(), NetworkError> {
    if len > MAX_CHUNK_BYTES {
        return Err(ProtocolError::FrameTooLarge(len, MAX_CHUNK_BYTES).into());
    }
    buf.resize(len, 0);
    reader.read_exact(buf).await?;
    Ok(())
}

/// Connects to `addr` over TCP + TLS and performs channel-bound mutual Ed25519 authentication.
pub async fn connect_tls_and_authenticate(
    addr: SocketAddr,
    local_device: &DeviceInfo,
    identity: &DeviceIdentity,
) -> Result<AuthenticatedSession<TlsStream<TcpStream>>, NetworkError> {
    let tcp = TcpStream::connect(addr).await?;
    tcp.set_nodelay(true)?;
    connect_tls_and_authenticate_stream(tcp, local_device, identity).await
}

/// Performs a TLS client handshake and channel-bound mutual Ed25519
/// authentication over any existing bidirectional byte stream (for example a
/// relayed connection).
pub async fn connect_tls_and_authenticate_stream<S>(
    stream: S,
    local_device: &DeviceInfo,
    identity: &DeviceIdentity,
) -> Result<AuthenticatedSession<TlsStream<S>>, NetworkError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let client_config = build_tls_client_config()?;
    let connector = TlsConnector::from(client_config);
    let server_name =
        ServerName::try_from("hollowsend.local").map_err(|e| NetworkError::Tls(e.to_string()))?;

    let mut tls_stream = TlsStream::Client(
        connector
            .connect(server_name, stream)
            .await
            .map_err(|e| NetworkError::Tls(e.to_string()))?,
    );

    let server_cert_der = match &tls_stream {
        TlsStream::Client(c) => c
            .get_ref()
            .1
            .peer_certificates()
            .and_then(|certs| certs.first())
            .map(|c| c.as_ref().to_vec())
            .ok_or_else(|| NetworkError::Tls("missing peer TLS certificate".to_string()))?,
        TlsStream::Server(_) => unreachable!(),
    };

    let mut client_nonce = [0u8; 32];
    OsRng.fill_bytes(&mut client_nonce);

    write_control_frame(
        &mut tls_stream,
        &ControlMessage::Hello {
            device: local_device.clone(),
            public_key: identity.public_key_bytes(),
            nonce: client_nonce,
        },
    )
    .await?;

    let (peer_device, peer_pub, server_nonce, server_sig) =
        match read_control_frame(&mut tls_stream).await? {
            ControlMessage::HelloAck {
                device,
                public_key,
                nonce,
                signature,
            } => (device, public_key, nonce, signature),
            _ => return Err(NetworkError::UnexpectedHandshake),
        };

    verify_peer_identity(&peer_device, &peer_pub)?;
    let sig_arr: [u8; 64] = server_sig
        .try_into()
        .map_err(|_| NetworkError::Authentication("invalid signature length".to_string()))?;
    let expected_transcript = build_auth_transcript(&client_nonce, &server_cert_der);
    DeviceIdentity::verify(&peer_pub, &expected_transcript, &sig_arr)?;

    let client_transcript = build_auth_transcript(&server_nonce, &server_cert_der);
    let client_sig = identity.sign(&client_transcript);
    write_control_frame(
        &mut tls_stream,
        &ControlMessage::HelloConfirm {
            signature: client_sig.to_vec(),
        },
    )
    .await?;

    Ok(AuthenticatedSession {
        stream: tls_stream,
        peer_device,
    })
}

/// Accepts an incoming TCP connection, upgrades to TLS, and performs channel-bound
/// mutual Ed25519 authentication.
pub async fn accept_tls_and_authenticate(
    tcp: TcpStream,
    tls_materials: &TlsServerMaterials,
    local_device: &DeviceInfo,
    identity: &DeviceIdentity,
) -> Result<AuthenticatedSession<TlsStream<TcpStream>>, NetworkError> {
    tcp.set_nodelay(true)?;
    accept_tls_and_authenticate_stream(tcp, tls_materials, local_device, identity).await
}

/// Performs a TLS server handshake and channel-bound mutual Ed25519
/// authentication over any existing bidirectional byte stream.
pub async fn accept_tls_and_authenticate_stream<S>(
    stream: S,
    tls_materials: &TlsServerMaterials,
    local_device: &DeviceInfo,
    identity: &DeviceIdentity,
) -> Result<AuthenticatedSession<TlsStream<S>>, NetworkError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let acceptor = TlsAcceptor::from(tls_materials.server_config.clone());
    let mut tls_stream = TlsStream::Server(
        acceptor
            .accept(stream)
            .await
            .map_err(|e| NetworkError::Tls(e.to_string()))?,
    );

    let (peer_device, peer_pub, client_nonce) = match read_control_frame(&mut tls_stream).await? {
        ControlMessage::Hello {
            device,
            public_key,
            nonce,
        } => (device, public_key, nonce),
        _ => return Err(NetworkError::UnexpectedHandshake),
    };

    verify_peer_identity(&peer_device, &peer_pub)?;

    let mut server_nonce = [0u8; 32];
    OsRng.fill_bytes(&mut server_nonce);
    let server_transcript = build_auth_transcript(&client_nonce, &tls_materials.cert_der);
    let server_sig = identity.sign(&server_transcript);

    write_control_frame(
        &mut tls_stream,
        &ControlMessage::HelloAck {
            device: local_device.clone(),
            public_key: identity.public_key_bytes(),
            nonce: server_nonce,
            signature: server_sig.to_vec(),
        },
    )
    .await?;

    let client_sig = match read_control_frame(&mut tls_stream).await? {
        ControlMessage::HelloConfirm { signature } => signature,
        _ => return Err(NetworkError::UnexpectedHandshake),
    };

    let sig_arr: [u8; 64] = client_sig
        .try_into()
        .map_err(|_| NetworkError::Authentication("invalid signature length".to_string()))?;
    let expected_client_transcript = build_auth_transcript(&server_nonce, &tls_materials.cert_der);
    DeviceIdentity::verify(&peer_pub, &expected_client_transcript, &sig_arr)?;

    Ok(AuthenticatedSession {
        stream: tls_stream,
        peer_device,
    })
}

fn verify_peer_identity(device: &DeviceInfo, public_key: &[u8; 32]) -> Result<(), NetworkError> {
    if device.protocol_version != PROTOCOL_VERSION {
        return Err(NetworkError::Authentication(format!(
            "unsupported protocol version {}",
            device.protocol_version
        )));
    }
    let expected_fp = fingerprint_for_public_key(public_key);
    if device.fingerprint != expected_fp {
        return Err(NetworkError::Authentication(
            "peer fingerprint does not match public key".to_string(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use hs_protocol::DevicePlatform;
    use hs_security::build_tls_server_config;
    use tokio::net::TcpListener;
    use uuid::Uuid;

    fn make_device(name: &str) -> (DeviceInfo, DeviceIdentity) {
        let id = DeviceIdentity::generate(Uuid::new_v4());
        let info = DeviceInfo {
            device_id: id.device_id,
            name: name.to_string(),
            platform: DevicePlatform::Linux,
            protocol_version: PROTOCOL_VERSION,
            fingerprint: id.fingerprint(),
        };
        (info, id)
    }

    #[tokio::test]
    async fn frame_roundtrip_over_duplex() {
        let (mut client, mut server) = tokio::io::duplex(4096);
        let (info, id) = make_device("TestLinux");
        let msg = ControlMessage::Hello {
            device: info,
            public_key: id.public_key_bytes(),
            nonce: [7u8; 32],
        };

        write_control_frame(&mut client, &msg).await.unwrap();
        let received = read_control_frame(&mut server).await.unwrap();
        assert_eq!(msg, received);
    }

    #[tokio::test]
    async fn tls_mutual_auth_succeeds_over_tcp() {
        let (server_info, server_id) = make_device("Server");
        let (client_info, client_id) = make_device("Client");
        let tls_materials = build_tls_server_config().unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server_info_clone = server_info.clone();
        let server_task = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            accept_tls_and_authenticate(tcp, &tls_materials, &server_info_clone, &server_id).await
        });

        let client_session = connect_tls_and_authenticate(addr, &client_info, &client_id)
            .await
            .unwrap();
        let server_session = server_task.await.unwrap().unwrap();

        assert_eq!(client_session.peer_device, server_info);
        assert_eq!(server_session.peer_device, client_info);
    }
}
