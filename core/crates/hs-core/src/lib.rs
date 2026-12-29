//! High-level HollowSend core facade coordinating identity, discovery,
//! TLS networking, and streaming transfers for Desktop and Android clients.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use hs_discovery::{
    DiscoveredPeer, DiscoveryConfig, DiscoveryEvent, DiscoveryService, DiscoverySource,
};
use hs_network::{
    NetworkError, accept_tls_and_authenticate, connect_tls_and_authenticate, read_control_frame,
    write_control_frame,
};
use hs_protocol::{ControlMessage, DeviceInfo, DevicePlatform, FileEntry, PROTOCOL_VERSION};
use hs_security::{
    DeviceIdentity, FileTrustStore, InMemoryTrustStore, InviteToken, TrustStore, TrustedPeer,
    build_tls_server_config,
};
use hs_transfer::{
    ChunkConfig, OutgoingFile, TransferError, TransferProgress, receive_transfer_from_offer,
    send_transfer,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::net::TcpListener;
use tokio::sync::{broadcast, mpsc, oneshot};
use tokio_util::sync::CancellationToken;
use tracing::warn;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HollowSendConfig {
    pub device_name: String,
    pub platform: DevicePlatform,
    pub listen_port: u16,
    pub download_dir: PathBuf,
    pub identity_path: Option<PathBuf>,
    pub trust_store_path: Option<PathBuf>,
    pub discovery: DiscoveryConfig,
    pub chunk: ChunkConfig,
}

impl Default for HollowSendConfig {
    fn default() -> Self {
        Self {
            device_name: "HollowSend Device".to_string(),
            platform: DevicePlatform::Unknown,
            listen_port: 48722,
            download_dir: PathBuf::from("."),
            identity_path: None,
            trust_store_path: None,
            discovery: DiscoveryConfig::default(),
            chunk: ChunkConfig::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CoreEvent {
    PeerDiscovered(DiscoveredPeer),
    PeerRemoved {
        device_id: Uuid,
    },
    IncomingPairRequest {
        request_id: Uuid,
        peer: DeviceInfo,
        peer_addr: SocketAddr,
    },
    IncomingTransferRequest {
        transfer_id: Uuid,
        peer: DeviceInfo,
        files: Vec<FileEntry>,
        total_bytes: u64,
    },
    TransferProgress(TransferProgress),
    TransferCompleted {
        transfer_id: Uuid,
        saved_paths: Vec<PathBuf>,
    },
    TransferFailed {
        transfer_id: Option<Uuid>,
        error: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RemoteInvite {
    pub code: String,
    pub link: String,
    pub expires_at: String,
    /// Row-major boolean QR matrix (`true` = dark module) for `link`.
    pub qr_modules: Vec<Vec<bool>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteTarget {
    Direct(SocketAddr),
    DirectCandidates(Vec<SocketAddr>),
    InviteCode(String),
}

#[derive(Debug, Error)]
pub enum CoreError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("discovery error: {0}")]
    Discovery(#[from] hs_discovery::DiscoveryError),
    #[error("network error: {0}")]
    Network(#[from] NetworkError),
    #[error("transfer error: {0}")]
    Transfer(#[from] TransferError),
    #[error("security error: {0}")]
    Security(#[from] hs_security::SecurityError),
    #[error("invalid remote target: {0}")]
    InvalidRemoteTarget(String),
    #[error("connection request was declined")]
    PairDeclined,
    #[error("cannot connect to this device itself")]
    CannotConnectToSelf,
}

/// Primary runtime node for HollowSend.
pub struct HollowSendNode {
    config: HollowSendConfig,
    identity: DeviceIdentity,
    trust_store: Arc<dyn TrustStore>,
    events: broadcast::Sender<CoreEvent>,
    pending_approvals: Arc<Mutex<HashMap<Uuid, oneshot::Sender<bool>>>>,
    pending_pairs: Arc<Mutex<HashMap<Uuid, oneshot::Sender<bool>>>>,
    actual_listen_port: Mutex<u16>,
    active_invite: Mutex<Option<(InviteToken, RemoteInvite)>>,
}

impl HollowSendNode {
    pub fn new(config: HollowSendConfig) -> Arc<Self> {
        let identity = match &config.identity_path {
            Some(path) => DeviceIdentity::load_or_create(path),
            None => DeviceIdentity::generate(Uuid::new_v4()),
        };
        let trust_store: Arc<dyn TrustStore> = match &config.trust_store_path {
            Some(path) => match FileTrustStore::load_or_create(path) {
                Ok(store) => Arc::new(store),
                Err(e) => {
                    warn!("Failed to load trust store at {}: {e}", path.display());
                    Arc::new(InMemoryTrustStore::default())
                }
            },
            None => Arc::new(InMemoryTrustStore::default()),
        };
        let (events, _) = broadcast::channel(256);
        let initial_port = config.listen_port;
        Arc::new(Self {
            config,
            identity,
            trust_store,
            events,
            pending_approvals: Arc::new(Mutex::new(HashMap::new())),
            pending_pairs: Arc::new(Mutex::new(HashMap::new())),
            actual_listen_port: Mutex::new(initial_port),
            active_invite: Mutex::new(None),
        })
    }

    pub fn local_device_info(&self) -> DeviceInfo {
        DeviceInfo {
            device_id: self.identity.device_id,
            name: self.config.device_name.clone(),
            platform: self.config.platform,
            protocol_version: PROTOCOL_VERSION,
            fingerprint: self.identity.fingerprint(),
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<CoreEvent> {
        self.events.subscribe()
    }

    pub fn trust_store(&self) -> &dyn TrustStore {
        self.trust_store.as_ref()
    }

    pub fn trust_peer(&self, peer: &DeviceInfo) {
        self.trust_store.trust_peer(TrustedPeer {
            device_id: peer.device_id,
            name: peer.name.clone(),
            fingerprint: peer.fingerprint.clone(),
            paired_at: chrono::Utc::now(),
        });
    }

    pub fn list_trusted_peers(&self) -> Vec<TrustedPeer> {
        self.trust_store.list_trusted()
    }

    pub fn revoke_trusted_peer(&self, fingerprint: &str) -> bool {
        self.trust_store.revoke_peer(fingerprint)
    }

    pub fn config(&self) -> &HollowSendConfig {
        &self.config
    }

    pub fn actual_listen_port(&self) -> u16 {
        self.actual_listen_port
            .lock()
            .map(|g| *g)
            .unwrap_or(self.config.listen_port)
    }

    /// Returns the active short-lived remote connection code, `hollowsend://` link,
    /// and QR matrix, reusing the existing invite while it is still valid and
    /// matching the advertised address list.
    pub fn generate_remote_invite(&self, reachable_addrs: &[SocketAddr]) -> RemoteInvite {
        let now = chrono::Utc::now();
        let link_for = |code: &str| {
            let mut link = format!("hollowsend://connect?code={code}");
            for addr in reachable_addrs {
                link.push_str(&format!("&addr={addr}"));
            }
            link
        };
        if let Ok(guard) = self.active_invite.lock()
            && let Some((token, invite)) = guard.as_ref()
            && token.is_valid(now)
            && invite.link == link_for(&token.code)
        {
            return invite.clone();
        }
        let token = InviteToken::generate(hs_security::chrono_minutes(10));
        let link = link_for(&token.code);
        let qr_modules = generate_qr_matrix(&link);
        let invite = RemoteInvite {
            code: token.code.clone(),
            link,
            expires_at: token.expires_at.to_rfc3339(),
            qr_modules,
        };
        if let Ok(mut guard) = self.active_invite.lock() {
            *guard = Some((token, invite.clone()));
        }
        invite
    }

    /// Parses a user-entered connection code, `hollowsend://connect?...` link, or direct `ip[:port]`.
    pub fn parse_remote_target(input: &str) -> Result<RemoteTarget, CoreError> {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return Err(CoreError::InvalidRemoteTarget(
                "connection code or address cannot be empty".to_string(),
            ));
        }
        if let Ok(addr) = trimmed.parse::<SocketAddr>() {
            return Ok(RemoteTarget::Direct(addr));
        }
        if let Ok(ip) = trimmed.parse::<std::net::IpAddr>() {
            return Ok(RemoteTarget::Direct(SocketAddr::new(ip, 48722)));
        }
        if let Some(query) = trimmed.strip_prefix("hollowsend://connect?") {
            let mut code = None;
            let mut addrs = Vec::new();
            for pair in query.split('&') {
                if let Some((k, v)) = pair.split_once('=') {
                    match k {
                        "code" => code = Some(v.to_string()),
                        "addr" => {
                            if let Ok(addr) = v.parse::<SocketAddr>()
                                && !addrs.contains(&addr)
                            {
                                addrs.push(addr);
                            }
                        }
                        _ => {}
                    }
                }
            }
            if addrs.len() == 1 {
                return Ok(RemoteTarget::Direct(addrs[0]));
            }
            if addrs.len() > 1 {
                return Ok(RemoteTarget::DirectCandidates(addrs));
            }
            if let Some(c) = code {
                return Ok(RemoteTarget::InviteCode(c));
            }
        }
        Ok(RemoteTarget::InviteCode(trimmed.to_uppercase()))
    }

    /// Resolves a pending incoming transfer request (`true` = accept, `false` = decline).
    pub fn respond_to_transfer(&self, transfer_id: Uuid, accept: bool) -> bool {
        let sender = self
            .pending_approvals
            .lock()
            .ok()
            .and_then(|mut map| map.remove(&transfer_id));
        if let Some(tx) = sender {
            tx.send(accept).is_ok()
        } else {
            false
        }
    }

    /// Resolves a pending incoming pair request (`true` = accept, `false` = decline).
    pub fn respond_to_pair(&self, request_id: Uuid, accept: bool) -> bool {
        let sender = self
            .pending_pairs
            .lock()
            .ok()
            .and_then(|mut map| map.remove(&request_id));
        if let Some(tx) = sender {
            tx.send(accept).is_ok()
        } else {
            false
        }
    }

    /// Sends a connection/pairing request to `peer_addr`. Both devices add each other
    /// to their device lists upon acceptance.
    pub async fn request_pair(&self, peer_addr: SocketAddr) -> Result<DiscoveredPeer, CoreError> {
        self.request_pair_candidates(&[peer_addr]).await
    }

    /// Tries advertised connection addresses in order, then pairs over the first reachable one.
    pub async fn request_pair_candidates(
        &self,
        peer_addrs: &[SocketAddr],
    ) -> Result<DiscoveredPeer, CoreError> {
        if peer_addrs.is_empty() {
            return Err(CoreError::InvalidRemoteTarget(
                "invitation contains no usable addresses".to_string(),
            ));
        }

        let mut failures = Vec::with_capacity(peer_addrs.len());
        for peer_addr in peer_addrs {
            let timeout_secs = if peer_addrs.len() == 1 { 10 } else { 3 };
            let mut session = match tokio::time::timeout(
                std::time::Duration::from_secs(timeout_secs),
                connect_tls_and_authenticate(*peer_addr, &self.local_device_info(), &self.identity),
            )
            .await
            {
                Ok(Ok(session)) => session,
                Ok(Err(error)) => {
                    failures.push(format!("{peer_addr}: {error}"));
                    continue;
                }
                Err(_) => {
                    failures.push(format!("{peer_addr}: connection timed out"));
                    continue;
                }
            };

            if session.peer_device.device_id == self.identity.device_id
                || session.peer_device.fingerprint == self.identity.fingerprint()
            {
                return Err(CoreError::CannotConnectToSelf);
            }

            let my_port = self
                .actual_listen_port
                .lock()
                .map(|g| *g)
                .unwrap_or(self.config.listen_port);

            let pair_response = tokio::time::timeout(std::time::Duration::from_secs(120), async {
                write_control_frame(
                    &mut session.stream,
                    &ControlMessage::PairRequest {
                        device: self.local_device_info(),
                        listen_port: my_port,
                    },
                )
                .await?;
                read_control_frame(&mut session.stream).await
            })
            .await;

            return match pair_response {
                Ok(Ok(ControlMessage::PairAccept {
                    device,
                    listen_port,
                })) => {
                    self.trust_peer(&device);
                    let resolved_addr = SocketAddr::new(peer_addr.ip(), listen_port);
                    let peer = DiscoveredPeer {
                        device,
                        addresses: vec![resolved_addr],
                        source: DiscoverySource::Manual,
                        last_seen: hs_discovery::utc_now(),
                        is_trusted: true,
                    };
                    let _ = self.events.send(CoreEvent::PeerDiscovered(peer.clone()));
                    Ok(peer)
                }
                Ok(Ok(ControlMessage::PairDecline { .. })) => Err(CoreError::PairDeclined),
                Ok(Ok(_)) => Err(CoreError::Transfer(TransferError::UnexpectedMessage)),
                Ok(Err(error)) => Err(error.into()),
                Err(_) => Err(CoreError::Io(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "Timed out waiting for the other device to accept the connection request",
                ))),
            };
        }

        Err(CoreError::Io(std::io::Error::new(
            std::io::ErrorKind::NotConnected,
            format!(
                "Could not reach the other device directly ({}). HollowSend currently requires both devices to be reachable on the same local network.",
                failures.join("; ")
            ),
        )))
    }

    /// Starts the TLS transfer listener and LAN discovery tasks, returning the bound
    /// listener address.
    pub async fn start(
        self: &Arc<Self>,
        cancel: CancellationToken,
    ) -> Result<SocketAddr, CoreError> {
        let bind_addr: SocketAddr = ([0, 0, 0, 0], self.config.listen_port).into();
        let listener = TcpListener::bind(bind_addr).await?;
        let local_addr = listener.local_addr()?;
        if let Ok(mut g) = self.actual_listen_port.lock() {
            *g = local_addr.port();
        }
        let tls_materials = Arc::new(build_tls_server_config()?);

        let discovery = DiscoveryService::new(
            self.local_device_info(),
            local_addr.port(),
            self.config.discovery.clone(),
        );
        discovery.start(cancel.clone());

        let mut disc_rx = discovery.subscribe();
        let events_tx = self.events.clone();
        let disc_cancel = cancel.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = disc_cancel.cancelled() => break,
                    evt = disc_rx.recv() => {
                        match evt {
                            Ok(DiscoveryEvent::PeerUpdated(peer)) => {
                                let _ = events_tx.send(CoreEvent::PeerDiscovered(peer));
                            }
                            Ok(DiscoveryEvent::PeerLost { device_id }) => {
                                let _ = events_tx.send(CoreEvent::PeerRemoved { device_id });
                            }
                            Err(_) => break,
                        }
                    }
                }
            }
        });

        let this = Arc::clone(self);
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = cancel.cancelled() => break,
                    accepted = listener.accept() => {
                        let Ok((tcp, _)) = accepted else {
                            continue;
                        };
                        let node = Arc::clone(&this);
                        let tls = Arc::clone(&tls_materials);
                        let conn_cancel = cancel.child_token();
                        tokio::spawn(async move {
                            if let Err(e) = node.handle_incoming_connection(tcp, &tls, conn_cancel).await {
                                warn!("incoming session ended: {e}");
                            }
                        });
                    }
                }
            }
        });

        Ok(local_addr)
    }

    async fn handle_incoming_connection(
        self: &Arc<Self>,
        tcp: tokio::net::TcpStream,
        tls: &hs_security::TlsServerMaterials,
        cancel: CancellationToken,
    ) -> Result<(), CoreError> {
        let remote_ip = tcp.peer_addr()?.ip();
        let mut session =
            accept_tls_and_authenticate(tcp, tls, &self.local_device_info(), &self.identity)
                .await?;

        if session.peer_device.device_id == self.identity.device_id
            || session.peer_device.fingerprint == self.identity.fingerprint()
        {
            return Ok(());
        }

        let first_frame = read_control_frame(&mut session.stream).await?;
        if let ControlMessage::PairRequest {
            device,
            listen_port,
        } = first_frame
        {
            let request_id = Uuid::new_v4();
            let peer_addr = SocketAddr::new(remote_ip, listen_port);
            let (tx, rx) = oneshot::channel();
            if let Ok(mut map) = self.pending_pairs.lock() {
                map.insert(request_id, tx);
            }
            let _ = self.events.send(CoreEvent::IncomingPairRequest {
                request_id,
                peer: device.clone(),
                peer_addr,
            });
            let accepted = rx.await.unwrap_or(false);
            if accepted {
                let my_port = self
                    .actual_listen_port
                    .lock()
                    .map(|g| *g)
                    .unwrap_or(self.config.listen_port);
                write_control_frame(
                    &mut session.stream,
                    &ControlMessage::PairAccept {
                        device: self.local_device_info(),
                        listen_port: my_port,
                    },
                )
                .await?;
                self.trust_peer(&device);
                let _ = self.events.send(CoreEvent::PeerDiscovered(DiscoveredPeer {
                    device,
                    addresses: vec![peer_addr],
                    source: DiscoverySource::Manual,
                    last_seen: hs_discovery::utc_now(),
                    is_trusted: true,
                }));
            } else {
                let _ = write_control_frame(
                    &mut session.stream,
                    &ControlMessage::PairDecline {
                        reason: Some("declined by user".to_string()),
                    },
                )
                .await;
            }
            return Ok(());
        }

        let (prog_tx, mut prog_rx) = mpsc::channel(32);
        let events_tx = self.events.clone();
        tokio::spawn(async move {
            while let Some(p) = prog_rx.recv().await {
                let _ = events_tx.send(CoreEvent::TransferProgress(p));
            }
        });

        let pending = Arc::clone(&self.pending_approvals);
        let events = self.events.clone();
        let saved = receive_transfer_from_offer(
            &mut session.stream,
            &session.peer_device,
            &self.config.download_dir,
            first_frame,
            move |offer| async move {
                let (tx, rx) = oneshot::channel();
                if let Ok(mut map) = pending.lock() {
                    map.insert(offer.transfer_id, tx);
                }
                let _ = events.send(CoreEvent::IncomingTransferRequest {
                    transfer_id: offer.transfer_id,
                    peer: offer.peer,
                    files: offer.files,
                    total_bytes: offer.total_bytes,
                });
                rx.await.unwrap_or(false)
            },
            Some(&prog_tx),
            &cancel,
        )
        .await;

        match saved {
            Ok(paths) => {
                let _ = self.events.send(CoreEvent::TransferCompleted {
                    transfer_id: Uuid::nil(),
                    saved_paths: paths,
                });
                Ok(())
            }
            Err(e) => {
                let _ = self.events.send(CoreEvent::TransferFailed {
                    transfer_id: None,
                    error: e.to_string(),
                });
                Err(e.into())
            }
        }
    }

    /// Connects to `peer_addr` over TLS, authenticates, and streams `files`.
    pub async fn send_files(
        &self,
        peer_addr: SocketAddr,
        peer_name: &str,
        files: &[OutgoingFile],
        cancel: CancellationToken,
    ) -> Result<Uuid, CoreError> {
        self.send_files_candidates(&[peer_addr], peer_name, files, cancel)
            .await
    }

    /// Tries advertised addresses in order, then streams `files` over the first reachable one.
    pub async fn send_files_candidates(
        &self,
        peer_addrs: &[SocketAddr],
        peer_name: &str,
        files: &[OutgoingFile],
        cancel: CancellationToken,
    ) -> Result<Uuid, CoreError> {
        if peer_addrs.is_empty() {
            return Err(CoreError::InvalidRemoteTarget(
                "peer has no usable addresses".to_string(),
            ));
        }

        let mut failures = Vec::with_capacity(peer_addrs.len());
        for peer_addr in peer_addrs {
            let timeout_secs = if peer_addrs.len() == 1 { 10 } else { 4 };
            let session = match tokio::time::timeout(
                std::time::Duration::from_secs(timeout_secs),
                connect_tls_and_authenticate(*peer_addr, &self.local_device_info(), &self.identity),
            )
            .await
            {
                Ok(Ok(session)) => session,
                Ok(Err(error)) => {
                    failures.push(format!("{peer_addr}: {error}"));
                    continue;
                }
                Err(_) => {
                    failures.push(format!("{peer_addr}: connection timed out"));
                    continue;
                }
            };

            if session.peer_device.device_id == self.identity.device_id
                || session.peer_device.fingerprint == self.identity.fingerprint()
            {
                return Err(CoreError::CannotConnectToSelf);
            }

            let mut stream = session.stream;
            let (prog_tx, mut prog_rx) = mpsc::channel(32);
            let events_tx = self.events.clone();
            tokio::spawn(async move {
                while let Some(p) = prog_rx.recv().await {
                    let _ = events_tx.send(CoreEvent::TransferProgress(p));
                }
            });

            let tid = send_transfer(
                &mut stream,
                peer_name,
                files,
                self.config.chunk,
                Some(&prog_tx),
                &cancel,
            )
            .await?;

            return Ok(tid);
        }

        Err(CoreError::Io(std::io::Error::new(
            std::io::ErrorKind::NotConnected,
            format!(
                "Could not reach the other device directly ({}). HollowSend currently requires both devices to be reachable on the same local network.",
                failures.join("; ")
            ),
        )))
    }
}

fn generate_qr_matrix(data: &str) -> Vec<Vec<bool>> {
    let Ok(code) = qrcode::QrCode::new(data.as_bytes()) else {
        return Vec::new();
    };
    let width = code.width();
    let colors = code.into_colors();
    colors
        .chunks(width)
        .map(|row| {
            row.iter()
                .map(|c| matches!(c, qrcode::Color::Dark))
                .collect()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::fs;

    #[test]
    fn node_exposes_valid_device_info() {
        let node = HollowSendNode::new(HollowSendConfig {
            device_name: "Desktop Test".to_string(),
            platform: DevicePlatform::Linux,
            ..Default::default()
        });
        let info = node.local_device_info();
        assert_eq!(info.name, "Desktop Test");
        assert_eq!(info.platform, DevicePlatform::Linux);
        assert_eq!(info.protocol_version, PROTOCOL_VERSION);
        assert_eq!(info.fingerprint.len(), 64);
    }

    #[test]
    fn invite_link_preserves_all_connection_addresses() {
        let node = HollowSendNode::new(HollowSendConfig::default());
        let addrs = [
            "192.168.1.20:48722".parse().unwrap(),
            "10.0.0.20:48722".parse().unwrap(),
        ];
        let invite = node.generate_remote_invite(&addrs);

        assert!(invite.link.contains("&addr=192.168.1.20:48722"));
        assert!(invite.link.contains("&addr=10.0.0.20:48722"));
        assert_eq!(
            HollowSendNode::parse_remote_target(&invite.link).unwrap(),
            RemoteTarget::DirectCandidates(addrs.to_vec())
        );
    }

    #[tokio::test]
    async fn end_to_end_tls_transfer_between_two_nodes_in_both_directions() {
        let root = std::env::temp_dir().join(format!("hs-node-e2e-{}", Uuid::new_v4()));
        let src_dir = root.join("src");
        let dst_dir = root.join("dst");
        fs::create_dir_all(&src_dir).await.unwrap();
        fs::create_dir_all(&dst_dir).await.unwrap();

        let src_file = src_dir.join("hello.txt");
        let payload = b"HollowSend end-to-end encrypted transfer payload!".repeat(100);
        fs::write(&src_file, &payload).await.unwrap();

        let disc_cfg = DiscoveryConfig {
            enable_mdns: false,
            enable_udp_multicast: false,
            enable_udp_broadcast_fallback: false,
            ..Default::default()
        };

        let receiver = HollowSendNode::new(HollowSendConfig {
            device_name: "Receiver".to_string(),
            platform: DevicePlatform::Linux,
            listen_port: 0,
            download_dir: dst_dir.clone(),
            identity_path: None,
            trust_store_path: None,
            discovery: disc_cfg.clone(),
            chunk: ChunkConfig::default(),
        });

        let sender = HollowSendNode::new(HollowSendConfig {
            device_name: "Sender".to_string(),
            platform: DevicePlatform::Android,
            listen_port: 0,
            download_dir: src_dir.clone(),
            identity_path: None,
            trust_store_path: None,
            discovery: disc_cfg,
            chunk: ChunkConfig::default(),
        });

        let cancel = CancellationToken::new();
        let sender_addr = sender.start(cancel.clone()).await.unwrap();
        let recv_addr = receiver.start(cancel.clone()).await.unwrap();
        let connect_addr: SocketAddr = format!("127.0.0.1:{}", recv_addr.port()).parse().unwrap();

        let mut recv_events = receiver.subscribe();
        let recv_clone = Arc::clone(&receiver);
        tokio::spawn(async move {
            while let Ok(evt) = recv_events.recv().await {
                match evt {
                    CoreEvent::IncomingPairRequest { request_id, .. } => {
                        recv_clone.respond_to_pair(request_id, true);
                    }
                    CoreEvent::IncomingTransferRequest { transfer_id, .. } => {
                        recv_clone.respond_to_transfer(transfer_id, true);
                        break;
                    }
                    _ => {}
                }
            }
        });

        let unreachable_addr: SocketAddr = "127.0.0.1:0".parse().unwrap();
        let paired = sender
            .request_pair_candidates(&[unreachable_addr, connect_addr])
            .await
            .unwrap();
        let tid = sender
            .send_files_candidates(
                &[unreachable_addr, paired.addresses[0]],
                "Receiver",
                &[OutgoingFile {
                    relative_path: "hello.txt".to_string(),
                    source_path: src_file,
                }],
                cancel.clone(),
            )
            .await
            .unwrap();
        assert_ne!(tid, Uuid::nil());

        // Give the receiver task a brief moment to finish writing & renaming
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert_eq!(fs::read(dst_dir.join("hello.txt")).await.unwrap(), payload);

        let mut sender_events = sender.subscribe();
        let sender_clone = Arc::clone(&sender);
        tokio::spawn(async move {
            while let Ok(evt) = sender_events.recv().await {
                if let CoreEvent::IncomingTransferRequest { transfer_id, .. } = evt {
                    sender_clone.respond_to_transfer(transfer_id, true);
                    break;
                }
            }
        });

        let reverse_file = dst_dir.join("reply.txt");
        let reverse_payload = b"Reply from the other peer".to_vec();
        fs::write(&reverse_file, &reverse_payload).await.unwrap();
        receiver
            .send_files(
                sender_addr,
                "Sender",
                &[OutgoingFile {
                    relative_path: "reply.txt".to_string(),
                    source_path: reverse_file,
                }],
                cancel.clone(),
            )
            .await
            .unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert_eq!(
            fs::read(src_dir.join("reply.txt")).await.unwrap(),
            reverse_payload
        );

        cancel.cancel();
        let _ = fs::remove_dir_all(&root).await;
    }

    #[tokio::test]
    async fn pair_request_adds_both_devices_when_accepted() {
        let disc_cfg = DiscoveryConfig {
            enable_mdns: false,
            enable_udp_multicast: false,
            enable_udp_broadcast_fallback: false,
            ..Default::default()
        };

        let host_b = HollowSendNode::new(HollowSendConfig {
            device_name: "Desktop-B".to_string(),
            platform: DevicePlatform::Linux,
            listen_port: 0,
            download_dir: std::env::temp_dir(),
            identity_path: None,
            trust_store_path: None,
            discovery: disc_cfg.clone(),
            chunk: ChunkConfig::default(),
        });
        let host_a = HollowSendNode::new(HollowSendConfig {
            device_name: "Android-A".to_string(),
            platform: DevicePlatform::Android,
            listen_port: 0,
            download_dir: std::env::temp_dir(),
            identity_path: None,
            trust_store_path: None,
            discovery: disc_cfg,
            chunk: ChunkConfig::default(),
        });

        let cancel = CancellationToken::new();
        let b_addr = host_b.start(cancel.clone()).await.unwrap();
        let connect_addr: SocketAddr = format!("127.0.0.1:{}", b_addr.port()).parse().unwrap();

        let mut b_events = host_b.subscribe();
        let b_clone = Arc::clone(&host_b);
        tokio::spawn(async move {
            while let Ok(evt) = b_events.recv().await {
                if let CoreEvent::IncomingPairRequest { request_id, .. } = evt {
                    b_clone.respond_to_pair(request_id, true);
                    break;
                }
            }
        });

        let unreachable_addr: SocketAddr = "127.0.0.1:0".parse().unwrap();
        let paired = host_a
            .request_pair_candidates(&[unreachable_addr, connect_addr])
            .await
            .unwrap();
        assert_eq!(paired.device.name, "Desktop-B");
        assert!(paired.is_trusted);
        assert_eq!(host_a.list_trusted_peers().len(), 1);
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert_eq!(host_b.list_trusted_peers().len(), 1);
        assert_eq!(host_b.list_trusted_peers()[0].name, "Android-A");

        cancel.cancel();
    }

    #[tokio::test]
    async fn cannot_pair_with_self() {
        let disc_cfg = DiscoveryConfig {
            enable_mdns: false,
            enable_udp_multicast: false,
            enable_udp_broadcast_fallback: false,
            ..Default::default()
        };
        let node = HollowSendNode::new(HollowSendConfig {
            device_name: "SelfNode".to_string(),
            platform: DevicePlatform::Linux,
            listen_port: 0,
            download_dir: std::env::temp_dir(),
            identity_path: None,
            trust_store_path: None,
            discovery: disc_cfg,
            chunk: ChunkConfig::default(),
        });
        let cancel = CancellationToken::new();
        let addr = node.start(cancel.clone()).await.unwrap();
        let connect_addr: SocketAddr = format!("127.0.0.1:{}", addr.port()).parse().unwrap();

        let err = node.request_pair(connect_addr).await.unwrap_err();
        assert!(matches!(err, CoreError::CannotConnectToSelf));
        cancel.cancel();
    }
}
