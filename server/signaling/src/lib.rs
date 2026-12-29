//! Optional, self-hostable signaling rendezvous server for HollowSend.
//! Only brokers temporary, single-use peer connection metadata (never file contents).

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Duration, Utc};
use hs_protocol::DeviceInfo;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

const MAX_SIGNAL_FRAME_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SignalRequest {
    RegisterInvite {
        code: String,
        device: DeviceInfo,
        reachable_addrs: Vec<SocketAddr>,
        ttl_secs: u64,
    },
    ResolveInvite {
        code: String,
    },
    /// Opens an outbound-only opaque relay channel. Two peers sending the same
    /// session_id are bridged with `copy_bidirectional`; the server never sees plaintext.
    RelayConnect {
        session_id: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SignalResponse {
    Registered,
    Resolved {
        device: DeviceInfo,
        reachable_addrs: Vec<SocketAddr>,
    },
    RelayWaiting,
    RelayPaired,
    NotFound,
    Expired,
    AlreadyUsed,
    Error {
        message: String,
    },
}

struct StoredInvite {
    device: DeviceInfo,
    reachable_addrs: Vec<SocketAddr>,
    expires_at: DateTime<Utc>,
    consumed: bool,
}

struct WaitingRelay {
    stream: TcpStream,
    created_at: DateTime<Utc>,
}

#[derive(Default)]
pub struct SignalingState {
    invites: Mutex<HashMap<String, StoredInvite>>,
    relays: Mutex<HashMap<String, WaitingRelay>>,
}

enum RelaySlotResult {
    Parked,
    Paired(TcpStream, TcpStream),
    LockError(TcpStream),
}

impl SignalingState {
    pub fn handle(&self, req: SignalRequest, now: DateTime<Utc>) -> SignalResponse {
        let Ok(mut guard) = self.invites.lock() else {
            return SignalResponse::Error {
                message: "signaling state lock error".to_string(),
            };
        };

        // Prune expired entries opportunistically
        guard.retain(|_, v| now < v.expires_at + Duration::minutes(5));

        match req {
            SignalRequest::RegisterInvite {
                code,
                device,
                reachable_addrs,
                ttl_secs,
            } => {
                let ttl = ttl_secs.clamp(30, 1800) as i64;
                guard.insert(
                    code.trim().to_uppercase(),
                    StoredInvite {
                        device,
                        reachable_addrs,
                        expires_at: now + Duration::seconds(ttl),
                        consumed: false,
                    },
                );
                SignalResponse::Registered
            }
            SignalRequest::ResolveInvite { code } => {
                let key = code.trim().to_uppercase();
                match guard.get_mut(&key) {
                    None => SignalResponse::NotFound,
                    Some(entry) if entry.consumed => SignalResponse::AlreadyUsed,
                    Some(entry) if now >= entry.expires_at => SignalResponse::Expired,
                    Some(entry) => {
                        entry.consumed = true;
                        SignalResponse::Resolved {
                            device: entry.device.clone(),
                            reachable_addrs: entry.reachable_addrs.clone(),
                        }
                    }
                }
            }
            SignalRequest::RelayConnect { .. } => SignalResponse::Error {
                message: "relay must be handled on the live TCP stream".to_string(),
            },
        }
    }

    fn take_or_park_relay(
        &self,
        session_id: &str,
        stream: TcpStream,
        now: DateTime<Utc>,
    ) -> RelaySlotResult {
        let Ok(mut guard) = self.relays.lock() else {
            return RelaySlotResult::LockError(stream);
        };
        // Drop stale waiting relay sockets older than 2 minutes.
        guard.retain(|_, v| now < v.created_at + Duration::minutes(2));
        if let Some(waiting) = guard.remove(session_id) {
            RelaySlotResult::Paired(waiting.stream, stream)
        } else {
            guard.insert(
                session_id.to_string(),
                WaitingRelay {
                    stream,
                    created_at: now,
                },
            );
            RelaySlotResult::Parked
        }
    }
}

pub async fn run_signaling_server(
    bind_addr: SocketAddr,
    cancel: CancellationToken,
) -> Result<SocketAddr, std::io::Error> {
    let listener = TcpListener::bind(bind_addr).await?;
    let local_addr = listener.local_addr()?;
    let state = Arc::new(SignalingState::default());

    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = cancel.cancelled() => break,
                accepted = listener.accept() => {
                    let Ok((stream, _)) = accepted else {
                        continue;
                    };
                    let st = Arc::clone(&state);
                    tokio::spawn(async move {
                        if let Err(e) = handle_client(stream, st).await {
                            warn!("signaling client error: {e}");
                        }
                    });
                }
            }
        }
    });

    Ok(local_addr)
}

async fn handle_client(
    mut stream: TcpStream,
    state: Arc<SignalingState>,
) -> Result<(), std::io::Error> {
    let mut len_buf = [0u8; 4];
    stream.read_exact(&mut len_buf).await?;
    let len = u32::from_be_bytes(len_buf) as usize;
    if len > MAX_SIGNAL_FRAME_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "signaling request too large",
        ));
    }
    let mut buf = vec![0u8; len];
    stream.read_exact(&mut buf).await?;

    let req = match serde_json::from_slice::<SignalRequest>(&buf) {
        Ok(req) => req,
        Err(e) => {
            let response = SignalResponse::Error {
                message: format!("invalid request: {e}"),
            };
            write_signal_frame(&mut stream, &response).await?;
            return Ok(());
        }
    };

    if let SignalRequest::RelayConnect { session_id } = req {
        let key = session_id.trim().to_uppercase();
        if key.len() < 4 || key.len() > 128 {
            write_signal_frame(
                &mut stream,
                &SignalResponse::Error {
                    message: "invalid relay session_id".to_string(),
                },
            )
            .await?;
            return Ok(());
        }

        match state.take_or_park_relay(&key, stream, Utc::now()) {
            RelaySlotResult::Parked => return Ok(()),
            RelaySlotResult::Paired(mut peer_a, mut peer_b) => {
                let _ = write_signal_frame(&mut peer_a, &SignalResponse::RelayPaired).await;
                let _ = write_signal_frame(&mut peer_b, &SignalResponse::RelayPaired).await;
                let _ = tokio::io::copy_bidirectional(&mut peer_a, &mut peer_b).await;
                return Ok(());
            }
            RelaySlotResult::LockError(mut s) => {
                let _ = write_signal_frame(
                    &mut s,
                    &SignalResponse::Error {
                        message: "relay lock error".to_string(),
                    },
                )
                .await;
                return Ok(());
            }
        }
    }

    let response = state.handle(req, Utc::now());
    write_signal_frame(&mut stream, &response).await?;
    Ok(())
}

async fn write_signal_frame(
    stream: &mut TcpStream,
    response: &SignalResponse,
) -> Result<(), std::io::Error> {
    let out = serde_json::to_vec(response)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let out_len = out.len() as u32;
    stream.write_all(&out_len.to_be_bytes()).await?;
    stream.write_all(&out).await?;
    stream.flush().await?;
    Ok(())
}

/// Sends a single signaling request to `server_addr` and returns the response.
pub async fn send_signal_request(
    server_addr: SocketAddr,
    req: &SignalRequest,
) -> Result<SignalResponse, std::io::Error> {
    let mut stream = TcpStream::connect(server_addr).await?;
    let payload = serde_json::to_vec(req)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let len = payload.len() as u32;
    stream.write_all(&len.to_be_bytes()).await?;
    stream.write_all(&payload).await?;
    stream.flush().await?;

    let mut resp_len_buf = [0u8; 4];
    stream.read_exact(&mut resp_len_buf).await?;
    let resp_len = u32::from_be_bytes(resp_len_buf) as usize;
    if resp_len > MAX_SIGNAL_FRAME_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "signaling response too large",
        ));
    }
    let mut resp_buf = vec![0u8; resp_len];
    stream.read_exact(&mut resp_buf).await?;
    serde_json::from_slice(&resp_buf)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
}

pub fn log_startup(addr: SocketAddr) {
    info!("HollowSend signaling server listening on {addr}");
}

#[cfg(test)]
mod tests {
    use super::*;
    use hs_protocol::{DevicePlatform, PROTOCOL_VERSION};
    use uuid::Uuid;

    #[tokio::test]
    async fn invite_register_resolve_and_single_use_enforced() {
        let cancel = CancellationToken::new();
        let addr = run_signaling_server("127.0.0.1:0".parse().unwrap(), cancel.clone())
            .await
            .unwrap();

        let dev = DeviceInfo {
            device_id: Uuid::new_v4(),
            name: "RemoteHost".to_string(),
            platform: DevicePlatform::Linux,
            protocol_version: PROTOCOL_VERSION,
            fingerprint: "fp-remote".to_string(),
        };
        let peer_addr: SocketAddr = "203.0.113.10:48722".parse().unwrap();

        let reg = send_signal_request(
            addr,
            &SignalRequest::RegisterInvite {
                code: "ABCD-EFGH".to_string(),
                device: dev.clone(),
                reachable_addrs: vec![peer_addr],
                ttl_secs: 120,
            },
        )
        .await
        .unwrap();
        assert_eq!(reg, SignalResponse::Registered);

        let first = send_signal_request(
            addr,
            &SignalRequest::ResolveInvite {
                code: "abcd-efgh".to_string(),
            },
        )
        .await
        .unwrap();
        assert_eq!(
            first,
            SignalResponse::Resolved {
                device: dev,
                reachable_addrs: vec![peer_addr]
            }
        );

        let second = send_signal_request(
            addr,
            &SignalRequest::ResolveInvite {
                code: "ABCD-EFGH".to_string(),
            },
        )
        .await
        .unwrap();
        assert_eq!(second, SignalResponse::AlreadyUsed);

        cancel.cancel();
    }

    #[tokio::test]
    async fn relay_bridges_two_outbound_peers_bidirectionally() {
        let cancel = CancellationToken::new();
        let addr = run_signaling_server("127.0.0.1:0".parse().unwrap(), cancel.clone())
            .await
            .unwrap();

        async fn dial_relay(server: SocketAddr, session_id: &str) -> (TcpStream, SignalResponse) {
            let mut s = TcpStream::connect(server).await.unwrap();
            let req = SignalRequest::RelayConnect {
                session_id: session_id.to_string(),
            };
            let payload = serde_json::to_vec(&req).unwrap();
            s.write_all(&(payload.len() as u32).to_be_bytes())
                .await
                .unwrap();
            s.write_all(&payload).await.unwrap();
            s.flush().await.unwrap();

            let mut len_buf = [0u8; 4];
            s.read_exact(&mut len_buf).await.unwrap();
            let mut resp_buf = vec![0u8; u32::from_be_bytes(len_buf) as usize];
            s.read_exact(&mut resp_buf).await.unwrap();
            let resp: SignalResponse = serde_json::from_slice(&resp_buf).unwrap();
            (s, resp)
        }

        let task_a = tokio::spawn(dial_relay(addr, "SESSION-42"));
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        let task_b = tokio::spawn(dial_relay(addr, "session-42"));

        let (mut peer_a, resp_a) = task_a.await.unwrap();
        let (mut peer_b, resp_b) = task_b.await.unwrap();
        assert_eq!(resp_a, SignalResponse::RelayPaired);
        assert_eq!(resp_b, SignalResponse::RelayPaired);

        peer_a.write_all(b"encrypted-blob-from-a").await.unwrap();
        peer_a.flush().await.unwrap();
        let mut recv_b = [0u8; 21];
        peer_b.read_exact(&mut recv_b).await.unwrap();
        assert_eq!(&recv_b, b"encrypted-blob-from-a");

        peer_b.write_all(b"reply-from-b").await.unwrap();
        peer_b.flush().await.unwrap();
        let mut recv_a = [0u8; 12];
        peer_a.read_exact(&mut recv_a).await.unwrap();
        assert_eq!(&recv_a, b"reply-from-b");

        cancel.cancel();
    }
}
