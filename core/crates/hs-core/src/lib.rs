//! High-level HollowSend core facade coordinating identity, discovery,
//! TLS networking, and streaming transfers for Desktop and Android clients.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use hs_discovery::{
    DiscoveredPeer, DiscoveryConfig, DiscoveryEvent, DiscoveryService, DiscoverySource,
};
use hs_network::{
    NetworkError, accept_tls_and_authenticate, accept_tls_and_authenticate_stream,
    connect_tls_and_authenticate, connect_tls_and_authenticate_stream, read_control_frame,
    write_control_frame,
};
use hs_protocol::{
    ControlMessage, DeviceInfo, DevicePlatform, FileEntry, PROTOCOL_VERSION, RemoteRoute,
    normalize_signaling_addr, reverse_relay_session_id,
};
use hs_security::{
    DeviceIdentity, FileTrustStore, InMemoryTrustStore, InviteToken, TlsServerMaterials,
    TrustStore, TrustedPeer, build_tls_server_config,
};
use hs_signaling::{SignalRequest, SignalResponse, connect_relay_stream, send_signal_request};
use hs_transfer::{
    ChunkConfig, OutgoingFile, TransferError, TransferProgress, receive_transfer_from_offer,
    send_transfer,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{broadcast, mpsc, oneshot};
use tokio_rustls::TlsStream;
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signaling_addr: Option<String>,
    /// Row-major boolean QR matrix (`true` = dark module) for `link`.
    pub qr_modules: Vec<Vec<bool>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteTarget {
    Direct(SocketAddr),
    DirectCandidates(Vec<SocketAddr>),
    DirectHost(String),
    Invite {
        code: String,
        signaling_addr: Option<String>,
        addresses: Vec<SocketAddr>,
    },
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
    #[error("signaling error: {0}")]
    Signaling(String),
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
    device_name: RwLock<String>,
    identity: DeviceIdentity,
    trust_store: Arc<dyn TrustStore>,
    events: broadcast::Sender<CoreEvent>,
    pending_approvals: Arc<Mutex<HashMap<Uuid, oneshot::Sender<bool>>>>,
    pending_pairs: Arc<Mutex<HashMap<Uuid, oneshot::Sender<bool>>>>,
    actual_listen_port: Mutex<u16>,
    active_invite: Mutex<Option<(InviteToken, RemoteInvite)>>,
    tls_materials: Mutex<Option<Arc<TlsServerMaterials>>>,
    discovery: Mutex<Option<Arc<DiscoveryService>>>,
    shutdown: CancellationToken,
    relay_listeners: Mutex<HashMap<String, CancellationToken>>,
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
        let initial_name = {
            let trimmed = config.device_name.trim();
            if trimmed.is_empty() {
                "HollowSend Device".to_string()
            } else {
                trimmed.to_string()
            }
        };
        Arc::new(Self {
            config,
            device_name: RwLock::new(initial_name),
            identity,
            trust_store,
            events,
            pending_approvals: Arc::new(Mutex::new(HashMap::new())),
            pending_pairs: Arc::new(Mutex::new(HashMap::new())),
            actual_listen_port: Mutex::new(initial_port),
            active_invite: Mutex::new(None),
            tls_materials: Mutex::new(None),
            discovery: Mutex::new(None),
            shutdown: CancellationToken::new(),
            relay_listeners: Mutex::new(HashMap::new()),
        })
    }

    fn tls_server_materials(&self) -> Result<Arc<TlsServerMaterials>, CoreError> {
        if let Ok(guard) = self.tls_materials.lock()
            && let Some(materials) = guard.as_ref()
        {
            return Ok(Arc::clone(materials));
        }
        let materials = Arc::new(build_tls_server_config()?);
        if let Ok(mut guard) = self.tls_materials.lock() {
            if let Some(existing) = guard.as_ref() {
                return Ok(Arc::clone(existing));
            }
            *guard = Some(Arc::clone(&materials));
        }
        Ok(materials)
    }

    pub fn local_device_info(&self) -> DeviceInfo {
        let name = self
            .device_name
            .read()
            .map(|g| g.clone())
            .unwrap_or_else(|_| self.config.device_name.clone());
        DeviceInfo {
            device_id: self.identity.device_id,
            name,
            platform: self.config.platform,
            protocol_version: PROTOCOL_VERSION,
            fingerprint: self.identity.fingerprint(),
        }
    }

    /// Updates the local device's advertised name at runtime and propagates it
    /// to LAN discovery beacons and subsequent handshakes/invitations.
    pub fn set_device_name(&self, name: &str) -> String {
        let trimmed = name.trim();
        if !trimmed.is_empty() {
            if let Ok(mut guard) = self.device_name.write() {
                *guard = trimmed.to_string();
            }
            if let Ok(guard) = self.discovery.lock()
                && let Some(disc) = guard.as_ref()
            {
                disc.set_device_name(trimmed);
            }
        }
        self.local_device_info().name
    }

    pub fn subscribe(&self) -> broadcast::Receiver<CoreEvent> {
        self.events.subscribe()
    }

    pub fn trust_store(&self) -> &dyn TrustStore {
        self.trust_store.as_ref()
    }

    pub fn trust_peer(&self, peer: &DeviceInfo) {
        self.trust_peer_with_route(peer, None);
    }

    pub fn trust_peer_with_route(&self, peer: &DeviceInfo, remote_route: Option<RemoteRoute>) {
        let existing_route = self
            .trust_store
            .get_peer(&peer.fingerprint)
            .and_then(|p| p.remote_route);
        self.trust_store.trust_peer(TrustedPeer {
            device_id: peer.device_id,
            name: peer.name.clone(),
            platform: peer.platform,
            fingerprint: peer.fingerprint.clone(),
            paired_at: chrono::Utc::now(),
            remote_route: remote_route.or(existing_route),
        });
    }

    pub fn list_trusted_peers(&self) -> Vec<TrustedPeer> {
        self.trust_store.list_trusted()
    }

    pub fn remembered_remote_peers(&self) -> Vec<DiscoveredPeer> {
        self.trust_store
            .list_trusted()
            .into_iter()
            .filter_map(|tp| {
                let route = tp.remote_route?;
                Some(DiscoveredPeer {
                    device: DeviceInfo {
                        device_id: tp.device_id,
                        name: tp.name,
                        platform: tp.platform,
                        protocol_version: PROTOCOL_VERSION,
                        fingerprint: tp.fingerprint,
                    },
                    addresses: Vec::new(),
                    source: DiscoverySource::Remembered,
                    last_seen: tp.paired_at,
                    is_trusted: true,
                    remote_route: Some(route),
                })
            })
            .collect()
    }

    pub fn revoke_trusted_peer(&self, fingerprint: &str) -> bool {
        if let Some(peer) = self.trust_store.get_peer(fingerprint)
            && let Some(route) = peer.remote_route
        {
            let key = format!(
                "{}|{}",
                route.signaling_addr,
                route.inbound_session_id.to_uppercase()
            );
            if let Ok(mut guard) = self.relay_listeners.lock()
                && let Some(token) = guard.remove(&key)
            {
                token.cancel();
            }
        }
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
    fn build_invite(
        reachable_addrs: &[SocketAddr],
        signaling_addr: Option<String>,
    ) -> (InviteToken, RemoteInvite) {
        let token = InviteToken::generate(hs_security::chrono_minutes(10));
        let mut link = format!("hollowsend://connect?code={}", token.code);
        if let Some(ref sig) = signaling_addr {
            link.push_str(&format!("&sig={sig}"));
        }
        for addr in reachable_addrs {
            link.push_str(&format!("&addr={addr}"));
        }
        let qr_modules = generate_qr_matrix(&link);
        let invite = RemoteInvite {
            code: token.code.clone(),
            link,
            expires_at: token.expires_at.to_rfc3339(),
            qr_modules,
            signaling_addr,
        };
        (token, invite)
    }

    /// Returns the active short-lived remote connection code, `hollowsend://` link,
    /// and QR matrix, reusing the existing invite while it is still valid and
    /// matching the advertised address list.
    pub fn generate_remote_invite(&self, reachable_addrs: &[SocketAddr]) -> RemoteInvite {
        let now = chrono::Utc::now();
        if let Ok(guard) = self.active_invite.lock()
            && let Some((token, invite)) = guard.as_ref()
            && token.is_valid(now)
            && invite.signaling_addr.is_none()
        {
            let link_matches = {
                let mut link = format!("hollowsend://connect?code={}", token.code);
                for addr in reachable_addrs {
                    link.push_str(&format!("&addr={addr}"));
                }
                invite.link == link
            };
            if link_matches {
                return invite.clone();
            }
        }
        let (token, invite) = Self::build_invite(reachable_addrs, None);
        if let Ok(mut guard) = self.active_invite.lock() {
            *guard = Some((token, invite.clone()));
        }
        invite
    }

    /// Generates an invitation, registers its short code and relay session with
    /// `signaling_addr`, and starts listening on the relay for inbound pairing
    /// and transfers from the remote peer.
    pub async fn generate_remote_invite_with_signaling(
        self: &Arc<Self>,
        reachable_addrs: &[SocketAddr],
        signaling_addr: &str,
    ) -> Result<RemoteInvite, CoreError> {
        let normalized_sig = normalize_signaling_addr(signaling_addr)
            .map_err(|e| CoreError::InvalidRemoteTarget(e.to_string()))?;
        let (token, invite) = Self::build_invite(reachable_addrs, Some(normalized_sig.clone()));
        let resp = tokio::time::timeout(
            Duration::from_secs(10),
            send_signal_request(
                normalized_sig.as_str(),
                &SignalRequest::RegisterInvite {
                    code: invite.code.clone(),
                    device: self.local_device_info(),
                    reachable_addrs: reachable_addrs.to_vec(),
                    ttl_secs: 600,
                },
            ),
        )
        .await
        .map_err(|_| CoreError::Signaling("signaling server timed out".to_string()))?
        .map_err(|e| CoreError::Signaling(format!("signaling server unreachable: {e}")))?;

        let relay_session_id = match resp {
            SignalResponse::Registered { relay_session_id } => relay_session_id,
            SignalResponse::Error { message } => return Err(CoreError::Signaling(message)),
            other => {
                return Err(CoreError::Signaling(format!(
                    "unexpected signaling response: {other:?}"
                )));
            }
        };

        self.spawn_relay_listener(normalized_sig, relay_session_id);
        if let Ok(mut guard) = self.active_invite.lock() {
            *guard = Some((token, invite.clone()));
        }
        Ok(invite)
    }

    /// Parses a user-entered connection code, `hollowsend://connect?...` link, or direct `host[:port]`.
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
        if let Ok(ip) = trimmed.parse::<IpAddr>() {
            return Ok(RemoteTarget::Direct(SocketAddr::new(ip, 48722)));
        }
        let query_opt = trimmed
            .strip_prefix("hollowsend://connect?")
            .or_else(|| trimmed.strip_prefix("hollowsend://connect/?"));
        if let Some(query) = query_opt {
            let mut code = None;
            let mut signaling_addr = None;
            let mut addrs = Vec::new();
            for pair in query.split('&') {
                if let Some((k, v)) = pair.split_once('=') {
                    match k {
                        "code" => code = Some(v.trim().to_uppercase()),
                        "sig" => {
                            let normalized = normalize_signaling_addr(v).map_err(|_| {
                                CoreError::InvalidRemoteTarget(format!(
                                    "invalid signaling address '{v}'"
                                ))
                            })?;
                            signaling_addr = Some(normalized);
                        }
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
            if let Some(code) = code.filter(|c| !c.is_empty()) {
                return Ok(RemoteTarget::Invite {
                    code,
                    signaling_addr,
                    addresses: addrs,
                });
            }
            if addrs.len() == 1 {
                return Ok(RemoteTarget::Direct(addrs[0]));
            }
            if addrs.len() > 1 {
                return Ok(RemoteTarget::DirectCandidates(addrs));
            }
            return Err(CoreError::InvalidRemoteTarget(
                "invitation link contains neither a code nor an address".to_string(),
            ));
        }
        if let Some((host, port_str)) = trimmed.rsplit_once(':')
            && !host.is_empty()
            && !host.contains('/')
            && !trimmed.chars().any(char::is_whitespace)
            && port_str.parse::<u16>().is_ok_and(|p| p > 0)
        {
            return Ok(RemoteTarget::DirectHost(trimmed.to_string()));
        }
        Ok(RemoteTarget::Invite {
            code: trimmed.to_uppercase(),
            signaling_addr: None,
            addresses: Vec::new(),
        })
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

    /// Resolves a QR/link/code/address target: direct addresses are tried
    /// first, then the signaling server resolves the code and the relay is used
    /// only when direct connection attempts fail.
    pub async fn connect_remote_target(
        self: &Arc<Self>,
        input: &str,
        configured_signaling: Option<&str>,
    ) -> Result<DiscoveredPeer, CoreError> {
        let normalized_configured = match configured_signaling
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(raw) => Some(
                normalize_signaling_addr(raw)
                    .map_err(|e| CoreError::InvalidRemoteTarget(e.to_string()))?,
            ),
            None => None,
        };
        let target = Self::parse_remote_target(input)?;
        match target {
            RemoteTarget::Direct(addr) => self.request_pair_candidates(&[addr]).await,
            RemoteTarget::DirectCandidates(addrs) => self.request_pair_candidates(&addrs).await,
            RemoteTarget::DirectHost(host_port) => {
                let resolved: Vec<SocketAddr> = tokio::net::lookup_host(&host_port)
                    .await
                    .map_err(|e| {
                        CoreError::InvalidRemoteTarget(format!(
                            "could not resolve host '{host_port}': {e}"
                        ))
                    })?
                    .collect();
                self.request_pair_candidates(&resolved).await
            }
            RemoteTarget::Invite {
                code,
                signaling_addr,
                addresses,
            } => {
                let mut direct_failure = None;
                if !addresses.is_empty() {
                    match self.request_pair_candidates(&addresses).await {
                        Ok(peer) => return Ok(peer),
                        Err(error) => direct_failure = Some(error),
                    }
                }

                let sig_addr = signaling_addr.or(normalized_configured).ok_or_else(|| {
                    CoreError::InvalidRemoteTarget(
                        "short codes need a signaling server address; enter it in settings or scan/paste the full hollowsend:// link"
                            .to_string(),
                    )
                })?;
                let response = tokio::time::timeout(
                    Duration::from_secs(10),
                    send_signal_request(sig_addr.as_str(), &SignalRequest::ResolveInvite { code }),
                )
                .await
                .map_err(|_| CoreError::Signaling("signaling server timed out".to_string()))?
                .map_err(|e| CoreError::Signaling(format!("signaling server unreachable: {e}")))?;

                match response {
                    SignalResponse::Resolved {
                        reachable_addrs,
                        relay_session_id,
                        ..
                    } => {
                        let remaining: Vec<SocketAddr> = reachable_addrs
                            .iter()
                            .copied()
                            .filter(|addr| !addresses.contains(addr))
                            .collect();
                        if !remaining.is_empty() {
                            match self.request_pair_candidates(&remaining).await {
                                Ok(peer) => return Ok(peer),
                                Err(error) => direct_failure = Some(error),
                            }
                        }

                        let route = self.enter_relay_route(sig_addr.clone(), relay_session_id);
                        match self.pair_via_relay(&sig_addr, &route).await {
                            Ok(peer) => Ok(peer),
                            Err(relay_error) => Err(CoreError::Signaling(match direct_failure {
                                Some(direct_error) => format!(
                                    "direct connection failed ({direct_error}); relay failed ({relay_error})"
                                ),
                                None => relay_error.to_string(),
                            })),
                        }
                    }
                    SignalResponse::NotFound => Err(CoreError::Signaling(
                        "connection code not found".to_string(),
                    )),
                    SignalResponse::Expired => {
                        Err(CoreError::Signaling("connection code expired".to_string()))
                    }
                    SignalResponse::AlreadyUsed => Err(CoreError::Signaling(
                        "connection code was already used".to_string(),
                    )),
                    SignalResponse::Error { message } => Err(CoreError::Signaling(message)),
                    other => Err(CoreError::Signaling(format!(
                        "unexpected signaling response: {other:?}"
                    ))),
                }
            }
        }
    }

    fn enter_relay_route(
        self: &Arc<Self>,
        signaling_addr: String,
        remote_inbound_session_id: String,
    ) -> RemoteRoute {
        let local_inbound = reverse_relay_session_id(&remote_inbound_session_id);
        self.spawn_relay_listener(signaling_addr.clone(), local_inbound.clone());
        RemoteRoute {
            signaling_addr,
            outbound_session_id: remote_inbound_session_id,
            inbound_session_id: local_inbound,
        }
    }

    /// Starts (if not already running) a background relay listener that accepts
    /// inbound TLS sessions for `session_id` and keeps accepting for later
    /// transfers until the node shuts down.
    fn spawn_relay_listener(self: &Arc<Self>, signaling_addr: String, session_id: String) {
        let session_key = session_id.to_uppercase();
        let key = format!("{signaling_addr}|{session_key}");
        let listener_cancel = self.shutdown.child_token();
        {
            let Ok(mut guard) = self.relay_listeners.lock() else {
                return;
            };
            if guard.contains_key(&key) {
                return;
            }
            guard.insert(key, listener_cancel.clone());
        }

        let node = Arc::clone(self);
        tokio::spawn(async move {
            info!("relay listener active for session {session_key}");
            loop {
                let relay_stream = tokio::select! {
                    _ = listener_cancel.cancelled() => break,
                    res = connect_relay_stream(signaling_addr.as_str(), &session_key) => match res {
                        Ok(stream) => stream,
                        Err(error) => {
                            warn!("relay listener connection failed: {error}");
                            tokio::time::sleep(Duration::from_secs(2)).await;
                            continue;
                        }
                    }
                };

                let tls_materials = match node.tls_server_materials() {
                    Ok(materials) => materials,
                    Err(error) => {
                        warn!("relay listener TLS setup failed: {error}");
                        break;
                    }
                };
                let local_device = node.local_device_info();
                let session_result = tokio::select! {
                    _ = listener_cancel.cancelled() => break,
                    res = tokio::time::timeout(
                        Duration::from_secs(20),
                        accept_tls_and_authenticate_stream(
                            relay_stream,
                            &tls_materials,
                            &local_device,
                            &node.identity,
                        ),
                    ) => res,
                };
                let session = match session_result {
                    Ok(Ok(session)) => session,
                    Ok(Err(error)) => {
                        warn!("relayed inbound handshake failed: {error}");
                        continue;
                    }
                    Err(_) => {
                        warn!("relayed inbound handshake timed out");
                        continue;
                    }
                };

                let peer_route = RemoteRoute {
                    signaling_addr: signaling_addr.clone(),
                    outbound_session_id: reverse_relay_session_id(&session_key),
                    inbound_session_id: session_key.clone(),
                };
                let peer_ip = signaling_addr
                    .parse::<SocketAddr>()
                    .map(|a| a.ip())
                    .unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED));
                let peer_device = session.peer_device.clone();
                let conn_cancel = listener_cancel.child_token();
                let node_conn = Arc::clone(&node);
                tokio::spawn(async move {
                    if let Err(error) = node_conn
                        .handle_authenticated_session(
                            session.stream,
                            peer_device,
                            peer_ip,
                            Some(peer_route),
                            conn_cancel,
                        )
                        .await
                    {
                        warn!("relayed inbound session ended: {error}");
                    }
                });
            }
        });
    }

    async fn connected_relay_session(
        &self,
        signaling_addr: &str,
        session_id: &str,
    ) -> Result<TlsStream<TcpStream>, CoreError> {
        let tcp = tokio::time::timeout(
            Duration::from_secs(15),
            connect_relay_stream(signaling_addr, session_id),
        )
        .await
        .map_err(|_| CoreError::Signaling("relay connection timed out".to_string()))?
        .map_err(|e| CoreError::Signaling(format!("relay connection failed: {e}")))?;
        let session = tokio::time::timeout(
            Duration::from_secs(15),
            connect_tls_and_authenticate_stream(tcp, &self.local_device_info(), &self.identity),
        )
        .await
        .map_err(|_| CoreError::Signaling("relayed TLS handshake timed out".to_string()))?
        .map_err(|e| CoreError::Signaling(format!("relayed TLS handshake failed: {e}")))?;
        if session.peer_device.device_id == self.identity.device_id
            || session.peer_device.fingerprint == self.identity.fingerprint()
        {
            return Err(CoreError::CannotConnectToSelf);
        }
        Ok(session.stream)
    }

    async fn pair_via_relay(
        &self,
        signaling_addr: &str,
        route: &RemoteRoute,
    ) -> Result<DiscoveredPeer, CoreError> {
        let stream = self
            .connected_relay_session(signaling_addr, &route.outbound_session_id)
            .await?;
        self.pair_over_established_stream(stream, Vec::new(), Some(route.clone()))
            .await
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
            let session = match tokio::time::timeout(
                Duration::from_secs(timeout_secs),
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

            return self
                .pair_over_established_stream(session.stream, vec![*peer_addr], None)
                .await;
        }

        Err(CoreError::Io(std::io::Error::new(
            std::io::ErrorKind::NotConnected,
            format!(
                "Could not reach the other device directly ({}). Provide a signaling server for relay fallback.",
                failures.join("; ")
            ),
        )))
    }

    async fn pair_over_established_stream(
        &self,
        mut stream: TlsStream<TcpStream>,
        base_addrs: Vec<SocketAddr>,
        remote_route: Option<RemoteRoute>,
    ) -> Result<DiscoveredPeer, CoreError> {
        let my_port = self.actual_listen_port();
        let pair_response = tokio::time::timeout(Duration::from_secs(120), async {
            write_control_frame(
                &mut stream,
                &ControlMessage::PairRequest {
                    device: self.local_device_info(),
                    listen_port: my_port,
                },
            )
            .await?;
            read_control_frame(&mut stream).await
        })
        .await;

        match pair_response {
            Ok(Ok(ControlMessage::PairAccept {
                device,
                listen_port,
            })) => {
                self.trust_peer_with_route(&device, remote_route.clone());
                let addresses = base_addrs
                    .into_iter()
                    .map(|addr| SocketAddr::new(addr.ip(), listen_port))
                    .collect();
                let peer = DiscoveredPeer {
                    device,
                    addresses,
                    source: DiscoverySource::Manual,
                    last_seen: hs_discovery::utc_now(),
                    is_trusted: true,
                    remote_route,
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
        }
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
        let tls_materials = self.tls_server_materials()?;
        let shutdown_bridge = self.shutdown.clone();
        let lifecycle_cancel = cancel.clone();
        tokio::spawn(async move {
            lifecycle_cancel.cancelled().await;
            shutdown_bridge.cancel();
        });

        let discovery = DiscoveryService::new(
            self.local_device_info(),
            local_addr.port(),
            self.config.discovery.clone(),
        );
        if let Ok(mut guard) = self.discovery.lock() {
            *guard = Some(Arc::clone(&discovery));
        }
        discovery.start(cancel.clone());

        for peer in self.remembered_remote_peers() {
            if let Some(ref route) = peer.remote_route {
                self.spawn_relay_listener(
                    route.signaling_addr.clone(),
                    route.inbound_session_id.clone(),
                );
            }
            let _ = self.events.send(CoreEvent::PeerDiscovered(peer));
        }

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
        tcp: TcpStream,
        tls: &TlsServerMaterials,
        cancel: CancellationToken,
    ) -> Result<(), CoreError> {
        let remote_ip = tcp.peer_addr()?.ip();
        let session =
            accept_tls_and_authenticate(tcp, tls, &self.local_device_info(), &self.identity)
                .await?;
        let peer_device = session.peer_device.clone();
        self.handle_authenticated_session(session.stream, peer_device, remote_ip, None, cancel)
            .await
    }

    async fn handle_authenticated_session(
        self: &Arc<Self>,
        mut stream: TlsStream<TcpStream>,
        peer_device: DeviceInfo,
        remote_ip: IpAddr,
        remote_route: Option<RemoteRoute>,
        cancel: CancellationToken,
    ) -> Result<(), CoreError> {
        if peer_device.device_id == self.identity.device_id
            || peer_device.fingerprint == self.identity.fingerprint()
        {
            return Ok(());
        }

        let first_frame = read_control_frame(&mut stream).await?;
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
                let my_port = self.actual_listen_port();
                write_control_frame(
                    &mut stream,
                    &ControlMessage::PairAccept {
                        device: self.local_device_info(),
                        listen_port: my_port,
                    },
                )
                .await?;
                self.trust_peer_with_route(&device, remote_route.clone());
                let addresses = if remote_route.is_some() {
                    Vec::new()
                } else {
                    vec![peer_addr]
                };
                let _ = self.events.send(CoreEvent::PeerDiscovered(DiscoveredPeer {
                    device,
                    addresses,
                    source: DiscoverySource::Manual,
                    last_seen: hs_discovery::utc_now(),
                    is_trusted: true,
                    remote_route,
                }));
            } else {
                let _ = write_control_frame(
                    &mut stream,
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
            &mut stream,
            &peer_device,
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

    /// Tries advertised direct addresses in order, then falls back to the
    /// remembered relay route for remote peers.
    pub async fn send_files_candidates(
        &self,
        peer_addrs: &[SocketAddr],
        peer_name: &str,
        files: &[OutgoingFile],
        cancel: CancellationToken,
    ) -> Result<Uuid, CoreError> {
        self.send_files_with_route(peer_addrs, None, peer_name, files, cancel)
            .await
    }

    /// Like [`Self::send_files_candidates`] but accepts an optional remote relay route.
    pub async fn send_files_with_route(
        &self,
        peer_addrs: &[SocketAddr],
        remote_route: Option<&RemoteRoute>,
        peer_name: &str,
        files: &[OutgoingFile],
        cancel: CancellationToken,
    ) -> Result<Uuid, CoreError> {
        if peer_addrs.is_empty() && remote_route.is_none() {
            return Err(CoreError::InvalidRemoteTarget(
                "peer has no usable addresses".to_string(),
            ));
        }

        let mut failures = Vec::with_capacity(peer_addrs.len());
        for peer_addr in peer_addrs {
            let timeout_secs = if peer_addrs.len() == 1 { 10 } else { 4 };
            let session = match tokio::time::timeout(
                Duration::from_secs(timeout_secs),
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

            return self
                .send_files_over_stream(session.stream, peer_name, files, &cancel)
                .await;
        }

        if let Some(route) = remote_route {
            let stream = match self
                .connected_relay_session(&route.signaling_addr, &route.outbound_session_id)
                .await
            {
                Ok(stream) => stream,
                Err(error) => {
                    let detail = if failures.is_empty() {
                        String::new()
                    } else {
                        format!("; direct attempts: {}", failures.join("; "))
                    };
                    return Err(CoreError::Signaling(format!(
                        "relay transfer failed ({error}){detail}"
                    )));
                }
            };
            return self
                .send_files_over_stream(stream, peer_name, files, &cancel)
                .await;
        }

        Err(CoreError::Io(std::io::Error::new(
            std::io::ErrorKind::NotConnected,
            format!(
                "Could not reach the other device directly ({}).",
                failures.join("; ")
            ),
        )))
    }

    async fn send_files_over_stream(
        &self,
        mut stream: TlsStream<TcpStream>,
        peer_name: &str,
        files: &[OutgoingFile],
        cancel: &CancellationToken,
    ) -> Result<Uuid, CoreError> {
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
            cancel,
        )
        .await?;
        Ok(tid)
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
            RemoteTarget::Invite {
                code: invite.code.clone(),
                signaling_addr: None,
                addresses: addrs.to_vec(),
            }
        );
    }

    #[test]
    fn set_device_name_updates_local_device_info() {
        let node = HollowSendNode::new(HollowSendConfig {
            device_name: "Old Name".to_string(),
            platform: DevicePlatform::Android,
            ..Default::default()
        });
        assert_eq!(node.local_device_info().name, "Old Name");
        assert_eq!(node.set_device_name("  Pixel Pro  "), "Pixel Pro");
        assert_eq!(node.local_device_info().name, "Pixel Pro");
        // Empty input preserves current name.
        assert_eq!(node.set_device_name("   "), "Pixel Pro");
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

    #[tokio::test]
    async fn remote_invite_pairs_and_transfers_bidirectionally_via_relay() {
        let root = std::env::temp_dir().join(format!("hs-relay-e2e-{}", Uuid::new_v4()));
        let dir_a = root.join("a");
        let dir_b = root.join("b");
        fs::create_dir_all(&dir_a).await.unwrap();
        fs::create_dir_all(&dir_b).await.unwrap();

        let cancel = CancellationToken::new();
        let sig_addr =
            hs_signaling::run_signaling_server("127.0.0.1:0".parse().unwrap(), cancel.clone())
                .await
                .unwrap();

        let disc_cfg = DiscoveryConfig {
            enable_mdns: false,
            enable_udp_multicast: false,
            enable_udp_broadcast_fallback: false,
            ..Default::default()
        };

        let node_a = HollowSendNode::new(HollowSendConfig {
            device_name: "AliceDesktop".to_string(),
            platform: DevicePlatform::Linux,
            listen_port: 0,
            download_dir: dir_a.clone(),
            identity_path: None,
            trust_store_path: None,
            discovery: disc_cfg.clone(),
            chunk: ChunkConfig::default(),
        });
        let node_b = HollowSendNode::new(HollowSendConfig {
            device_name: "BobPhone".to_string(),
            platform: DevicePlatform::Android,
            listen_port: 0,
            download_dir: dir_b.clone(),
            identity_path: None,
            trust_store_path: None,
            discovery: disc_cfg,
            chunk: ChunkConfig::default(),
        });

        node_a.start(cancel.clone()).await.unwrap();
        node_b.start(cancel.clone()).await.unwrap();

        // Update Alice's name before generating invite to verify the new name is seen by Bob.
        node_a.set_device_name("AliceRenamed");

        let mut events_a = node_a.subscribe();
        let a_clone = Arc::clone(&node_a);
        let (a_peer_tx, a_peer_rx) = oneshot::channel();
        tokio::spawn(async move {
            let mut peer_tx = Some(a_peer_tx);
            while let Ok(evt) = events_a.recv().await {
                match evt {
                    CoreEvent::IncomingPairRequest { request_id, .. } => {
                        a_clone.respond_to_pair(request_id, true);
                    }
                    CoreEvent::PeerDiscovered(peer) if peer.remote_route.is_some() => {
                        if let Some(tx) = peer_tx.take() {
                            let _ = tx.send(peer);
                        }
                    }
                    CoreEvent::IncomingTransferRequest { transfer_id, .. } => {
                        a_clone.respond_to_transfer(transfer_id, true);
                    }
                    _ => {}
                }
            }
        });

        let mut events_b = node_b.subscribe();
        let b_clone = Arc::clone(&node_b);
        tokio::spawn(async move {
            while let Ok(evt) = events_b.recv().await {
                if let CoreEvent::IncomingTransferRequest { transfer_id, .. } = evt {
                    b_clone.respond_to_transfer(transfer_id, true);
                }
            }
        });

        // Empty direct address list forces relay path.
        let invite = node_a
            .generate_remote_invite_with_signaling(&[], &sig_addr.to_string())
            .await
            .unwrap();
        assert!(invite.link.contains("&sig="));

        let peer_a_for_b = node_b
            .connect_remote_target(&invite.link, None)
            .await
            .unwrap();
        assert_eq!(peer_a_for_b.device.name, "AliceRenamed");
        assert!(peer_a_for_b.addresses.is_empty());
        assert!(peer_a_for_b.remote_route.is_some());

        let peer_b_for_a = tokio::time::timeout(Duration::from_secs(5), a_peer_rx)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(peer_b_for_a.device.name, "BobPhone");
        assert!(peer_b_for_a.remote_route.is_some());

        // B -> A via relay
        let file_from_b = dir_b.join("from_bob.txt");
        let payload_b = b"Remote relay payload from Bob!".repeat(32);
        fs::write(&file_from_b, &payload_b).await.unwrap();
        node_b
            .send_files_with_route(
                &peer_a_for_b.addresses,
                peer_a_for_b.remote_route.as_ref(),
                &peer_a_for_b.device.name,
                &[OutgoingFile {
                    relative_path: "from_bob.txt".to_string(),
                    source_path: file_from_b,
                }],
                cancel.clone(),
            )
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert_eq!(
            fs::read(dir_a.join("from_bob.txt")).await.unwrap(),
            payload_b
        );

        // A -> B via reverse relay
        let file_from_a = dir_a.join("from_alice.txt");
        let payload_a = b"Remote relay reply from Alice!".repeat(32);
        fs::write(&file_from_a, &payload_a).await.unwrap();
        node_a
            .send_files_with_route(
                &peer_b_for_a.addresses,
                peer_b_for_a.remote_route.as_ref(),
                &peer_b_for_a.device.name,
                &[OutgoingFile {
                    relative_path: "from_alice.txt".to_string(),
                    source_path: file_from_a,
                }],
                cancel.clone(),
            )
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert_eq!(
            fs::read(dir_b.join("from_alice.txt")).await.unwrap(),
            payload_a
        );

        cancel.cancel();
        let _ = fs::remove_dir_all(&root).await;
    }
}
