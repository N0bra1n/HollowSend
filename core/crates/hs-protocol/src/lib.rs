//! Wire protocol definitions, versioned control messages, and path safety validation
//! for HollowSend.

use std::net::SocketAddr;

use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

/// Current wire protocol version.
pub const PROTOCOL_VERSION: u16 = 1;

/// Maximum allowed control frame payload size (1 MiB) to prevent memory exhaustion.
pub const MAX_CONTROL_FRAME_BYTES: usize = 1024 * 1024;

/// Maximum allowed data chunk payload size (4 MiB).
pub const MAX_CHUNK_BYTES: usize = 4 * 1024 * 1024;

/// Supported device platforms.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DevicePlatform {
    Android,
    Linux,
    Windows,
    MacOs,
    Ios,
    #[default]
    Unknown,
}

/// Public device metadata exchanged during discovery and session handshake.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceInfo {
    pub device_id: Uuid,
    pub name: String,
    pub platform: DevicePlatform,
    pub protocol_version: u16,
    /// Hex-encoded BLAKE3 fingerprint of the device's Ed25519 identity public key.
    pub fingerprint: String,
}

/// Default TCP port for the optional HollowSend signaling & relay service.
pub const DEFAULT_SIGNALING_PORT: u16 = 48730;

/// Authenticated relay route remembered for a paired remote device.
///
/// Both sides connect outbound to `signaling_addr`: this node dials
/// `outbound_session_id` to reach the peer and listens for the peer on
/// `inbound_session_id`. Both directional sessions are still protected by the
/// same channel-bound TLS + Ed25519 authentication as direct connections.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteRoute {
    pub signaling_addr: String,
    pub outbound_session_id: String,
    pub inbound_session_id: String,
}

/// Derives the relay session ID the peer uses to reach the other side.
pub fn reverse_relay_session_id(session_id: &str) -> String {
    format!("{}-R", session_id.trim().to_uppercase())
}

/// Normalizes a user-supplied signaling server target (`host:port`, `ip:port`,
/// `[ipv6]:port`, or bare `host`/`ip` using [`DEFAULT_SIGNALING_PORT`]).
pub fn normalize_signaling_addr(raw: &str) -> Result<String, ProtocolError> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.chars().any(char::is_whitespace)
        || trimmed.contains('/')
        || trimmed.contains('?')
        || trimmed.contains('&')
    {
        return Err(ProtocolError::InvalidPath(format!(
            "invalid signaling server '{raw}'"
        )));
    }
    if let Ok(addr) = trimmed.parse::<SocketAddr>() {
        return Ok(addr.to_string());
    }
    if let Ok(ip) = trimmed.parse::<std::net::IpAddr>() {
        return Ok(SocketAddr::new(ip, DEFAULT_SIGNALING_PORT).to_string());
    }
    if let Some((host, port_str)) = trimmed.rsplit_once(':')
        && !host.is_empty()
        && !host.contains(':')
    {
        let port: u16 = port_str
            .parse()
            .ok()
            .filter(|p| *p > 0)
            .ok_or_else(|| ProtocolError::InvalidPath(format!("invalid port in '{raw}'")))?;
        return Ok(format!("{host}:{port}"));
    }
    if trimmed.contains(':') {
        return Err(ProtocolError::InvalidPath(format!(
            "invalid signaling server '{raw}'"
        )));
    }
    Ok(format!("{trimmed}:{DEFAULT_SIGNALING_PORT}"))
}

/// Metadata for a single file or relative path in a transfer offer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEntry {
    pub file_id: u32,
    /// Validated relative path using forward slashes (e.g. `photos/vacation.jpg`).
    pub relative_path: String,
    pub size_bytes: u64,
    /// Optional BLAKE3 digest known up front (or verified at completion).
    pub blake3_hash: Option<[u8; 32]>,
}

/// Versioned control messages exchanged over an authenticated, encrypted session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ControlMessage {
    Hello {
        device: DeviceInfo,
        public_key: [u8; 32],
        nonce: [u8; 32],
    },
    HelloAck {
        device: DeviceInfo,
        public_key: [u8; 32],
        nonce: [u8; 32],
        /// Ed25519 signature over `("hollowsend-auth-v1" || peer_nonce || server_cert_blake3)`.
        signature: Vec<u8>,
    },
    HelloConfirm {
        /// Ed25519 signature over `("hollowsend-auth-v1" || responder_nonce || server_cert_blake3)`.
        signature: Vec<u8>,
    },
    PairRequest {
        device: DeviceInfo,
        listen_port: u16,
    },
    PairAccept {
        device: DeviceInfo,
        listen_port: u16,
    },
    PairDecline {
        reason: Option<String>,
    },
    TransferOffer {
        transfer_id: Uuid,
        files: Vec<FileEntry>,
        total_bytes: u64,
    },
    TransferAccept {
        transfer_id: Uuid,
        /// Byte offsets already present on the receiver for resume support.
        resume_offsets: Vec<(u32, u64)>,
    },
    TransferDecline {
        transfer_id: Uuid,
        reason: Option<String>,
    },
    ChunkHeader {
        transfer_id: Uuid,
        file_id: u32,
        offset: u64,
        length: u32,
        chunk_blake3: [u8; 32],
    },
    ChunkAck {
        transfer_id: Uuid,
        file_id: u32,
        next_offset: u64,
    },
    FileComplete {
        transfer_id: Uuid,
        file_id: u32,
        file_blake3: [u8; 32],
    },
    TransferComplete {
        transfer_id: Uuid,
    },
    TransferCancel {
        transfer_id: Uuid,
        reason: Option<String>,
    },
    Error {
        code: ProtocolErrorCode,
        message: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProtocolErrorCode {
    UnsupportedVersion,
    InvalidPath,
    IntegrityMismatch,
    Unauthorized,
    Rejected,
    Internal,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ProtocolError {
    #[error("invalid relative file path: {0}")]
    InvalidPath(String),
    #[error("frame size {0} exceeds maximum allowed {1}")]
    FrameTooLarge(usize, usize),
    #[error("serialization error: {0}")]
    Serialization(String),
}

/// Validates a peer-supplied relative path against path traversal, absolute paths,
/// backslashes, Windows drive prefixes, null bytes, and empty segments.
pub fn validate_relative_path(raw: &str) -> Result<String, ProtocolError> {
    if raw.is_empty() || raw.contains('\0') {
        return Err(ProtocolError::InvalidPath(raw.to_string()));
    }
    if raw.starts_with('/') || raw.starts_with('\\') || raw.contains('\\') {
        return Err(ProtocolError::InvalidPath(raw.to_string()));
    }
    // Reject Windows drive letters like "C:foo" or "C:/foo"
    let bytes = raw.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Err(ProtocolError::InvalidPath(raw.to_string()));
    }

    let mut normalized_parts = Vec::new();
    for segment in raw.split('/') {
        if segment.is_empty() || segment == "." || segment == ".." {
            return Err(ProtocolError::InvalidPath(raw.to_string()));
        }
        normalized_parts.push(segment);
    }

    Ok(normalized_parts.join("/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_relative_paths_succeed() {
        assert_eq!(validate_relative_path("report.pdf").unwrap(), "report.pdf");
        assert_eq!(
            validate_relative_path("photos/2026/img.png").unwrap(),
            "photos/2026/img.png"
        );
    }

    #[test]
    fn traversal_and_absolute_paths_are_rejected() {
        let bad = [
            "",
            "/",
            "/etc/passwd",
            "../secret.txt",
            "a/../../b",
            "a/./b",
            "a//b",
            "C:\\Windows\\System32",
            "C:relative.txt",
            "foo\\bar",
            "bad\0name.txt",
        ];
        for path in bad {
            assert!(
                validate_relative_path(path).is_err(),
                "expected rejection for path: {path:?}"
            );
        }
    }

    #[test]
    fn control_message_roundtrip_json() {
        let msg = ControlMessage::TransferOffer {
            transfer_id: Uuid::new_v4(),
            files: vec![FileEntry {
                file_id: 0,
                relative_path: "docs/spec.md".to_string(),
                size_bytes: 1024,
                blake3_hash: None,
            }],
            total_bytes: 1024,
        };
        let encoded = serde_json::to_vec(&msg).unwrap();
        let decoded: ControlMessage = serde_json::from_slice(&encoded).unwrap();
        assert_eq!(msg, decoded);
    }
}
