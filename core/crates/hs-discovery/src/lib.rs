//! Device discovery orchestration (mDNS/DNS-SD, UDP multicast/broadcast fallback,
//! manual IP:port peers, and remembered trusted devices).

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket as StdUdpSocket};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use chrono::{DateTime, Utc};
use hs_protocol::{DeviceInfo, RemoteRoute};
use mdns_sd::{ServiceDaemon, ServiceEvent, ServiceInfo};
use serde::{Deserialize, Serialize};
use socket2::{Domain, Protocol, Socket, Type};
use thiserror::Error;
use tokio::net::UdpSocket;
use tokio::sync::{broadcast, watch};
use tokio_util::sync::CancellationToken;
use tracing::{debug, warn};
use uuid::Uuid;

const MDNS_SERVICE_TYPE: &str = "_hollowsend._tcp.local.";

pub type DateTimeUtc = DateTime<Utc>;

pub fn utc_now() -> DateTimeUtc {
    Utc::now()
}

/// Returns the first non-loopback, non-link-local IPv4 address on the host, if any.
pub fn primary_lan_ipv4() -> Option<Ipv4Addr> {
    all_lan_ipv4s().into_iter().next()
}

/// Returns all non-loopback, non-link-local IPv4 addresses on active host interfaces.
pub fn all_lan_ipv4s() -> Vec<Ipv4Addr> {
    let mut addrs = Vec::new();
    let Ok(ifaces) = if_addrs::get_if_addrs() else {
        return addrs;
    };
    for iface in ifaces {
        if let if_addrs::IfAddr::V4(v4) = iface.addr
            && !v4.ip.is_loopback()
            && !v4.ip.is_link_local()
            && !addrs.contains(&v4.ip)
        {
            addrs.push(v4.ip);
        }
    }
    addrs
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiscoverySource {
    Mdns,
    UdpMulticast,
    UdpBroadcast,
    Manual,
    Remembered,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveredPeer {
    pub device: DeviceInfo,
    pub addresses: Vec<SocketAddr>,
    pub source: DiscoverySource,
    pub last_seen: DateTime<Utc>,
    pub is_trusted: bool,
    /// Present when the peer was reached through a signaling relay or resolved
    /// through one, so later transfers can fall back to the same relay route.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_route: Option<RemoteRoute>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiscoveryEvent {
    PeerUpdated(DiscoveredPeer),
    PeerLost { device_id: Uuid },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveryConfig {
    pub enable_mdns: bool,
    pub enable_udp_multicast: bool,
    pub enable_udp_broadcast_fallback: bool,
    pub multicast_addr: String,
    pub discovery_port: u16,
    pub announce_interval_secs: u64,
    pub peer_ttl_secs: u64,
}

impl Default for DiscoveryConfig {
    fn default() -> Self {
        Self {
            enable_mdns: true,
            enable_udp_multicast: true,
            enable_udp_broadcast_fallback: true,
            multicast_addr: "239.255.72.83".to_string(),
            discovery_port: 48721,
            announce_interval_secs: 3,
            peer_ttl_secs: 15,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct DiscoveryBeacon {
    device: DeviceInfo,
    transfer_port: u16,
}

#[derive(Debug, Error)]
pub enum DiscoveryError {
    #[error("discovery I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("discovery backend error: {0}")]
    Backend(String),
}

/// Thread-safe peer registry that deduplicates by `device_id` and expires stale LAN peers.
#[derive(Default)]
pub struct PeerRegistry {
    peers: RwLock<HashMap<Uuid, DiscoveredPeer>>,
}

impl PeerRegistry {
    pub fn upsert(
        &self,
        device: DeviceInfo,
        addr: SocketAddr,
        source: DiscoverySource,
        is_trusted: bool,
        now: DateTime<Utc>,
    ) -> DiscoveredPeer {
        let mut guard = self.peers.write().expect("peer registry lock poisoned");
        let entry = guard
            .entry(device.device_id)
            .or_insert_with(|| DiscoveredPeer {
                device: device.clone(),
                addresses: vec![addr],
                source,
                last_seen: now,
                is_trusted,
                remote_route: None,
            });

        entry.device = device;
        entry.last_seen = now;
        entry.is_trusted = entry.is_trusted || is_trusted;
        if !entry.addresses.contains(&addr) {
            entry.addresses.push(addr);
        }
        if matches!(source, DiscoverySource::Mdns | DiscoverySource::Manual) {
            entry.source = source;
        }
        entry.clone()
    }

    pub fn prune_expired(&self, now: DateTime<Utc>, ttl: chrono::Duration) -> Vec<Uuid> {
        let mut guard = self.peers.write().expect("peer registry lock poisoned");
        let expired: Vec<Uuid> = guard
            .iter()
            .filter(|(_, peer)| {
                !matches!(
                    peer.source,
                    DiscoverySource::Manual | DiscoverySource::Remembered
                ) && (now - peer.last_seen) > ttl
            })
            .map(|(id, _)| *id)
            .collect();
        for id in &expired {
            guard.remove(id);
        }
        expired
    }

    pub fn list(&self) -> Vec<DiscoveredPeer> {
        self.peers
            .read()
            .map(|guard| guard.values().cloned().collect())
            .unwrap_or_default()
    }
}

/// Coordinates mDNS, UDP multicast/broadcast fallback, and manual peer registration.
pub struct DiscoveryService {
    local_device: RwLock<DeviceInfo>,
    name_tx: watch::Sender<String>,
    transfer_port: u16,
    config: DiscoveryConfig,
    registry: Arc<PeerRegistry>,
    events: broadcast::Sender<DiscoveryEvent>,
}

impl DiscoveryService {
    pub fn new(local_device: DeviceInfo, transfer_port: u16, config: DiscoveryConfig) -> Arc<Self> {
        let (events, _) = broadcast::channel(128);
        let (name_tx, _) = watch::channel(local_device.name.clone());
        Arc::new(Self {
            local_device: RwLock::new(local_device),
            name_tx,
            transfer_port,
            config,
            registry: Arc::new(PeerRegistry::default()),
            events,
        })
    }

    pub fn local_device(&self) -> DeviceInfo {
        self.local_device
            .read()
            .expect("local device lock poisoned")
            .clone()
    }

    pub fn set_device_name(&self, name: &str) {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return;
        }
        if let Ok(mut guard) = self.local_device.write() {
            guard.name = trimmed.to_string();
        }
        let _ = self.name_tx.send(trimmed.to_string());
    }

    pub fn subscribe(&self) -> broadcast::Receiver<DiscoveryEvent> {
        self.events.subscribe()
    }

    pub fn peers(&self) -> Vec<DiscoveredPeer> {
        self.registry.list()
    }

    pub fn add_manual_peer(&self, device: DeviceInfo, addr: SocketAddr, is_trusted: bool) {
        let peer = self.registry.upsert(
            device,
            addr,
            DiscoverySource::Manual,
            is_trusted,
            Utc::now(),
        );
        let _ = self.events.send(DiscoveryEvent::PeerUpdated(peer));
    }

    /// Starts background discovery tasks until `cancel` is triggered.
    pub fn start(self: &Arc<Self>, cancel: CancellationToken) {
        if self.config.enable_mdns {
            let this = Arc::clone(self);
            let token = cancel.clone();
            tokio::spawn(async move {
                if let Err(e) = this.run_mdns(token).await {
                    warn!("mDNS discovery unavailable: {e}");
                }
            });
        }

        if self.config.enable_udp_multicast || self.config.enable_udp_broadcast_fallback {
            let this = Arc::clone(self);
            let token = cancel.clone();
            tokio::spawn(async move {
                if let Err(e) = this.run_udp_discovery(token).await {
                    warn!("UDP discovery stopped: {e}");
                }
            });
        }

        let this = Arc::clone(self);
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(3));
            let ttl = chrono::Duration::seconds(this.config.peer_ttl_secs as i64);
            loop {
                tokio::select! {
                    _ = cancel.cancelled() => break,
                    _ = interval.tick() => {
                        for id in this.registry.prune_expired(Utc::now(), ttl) {
                            let _ = this.events.send(DiscoveryEvent::PeerLost { device_id: id });
                        }
                    }
                }
            }
        });
    }

    fn build_mdns_service_info(
        &self,
        instance_name: &str,
        host_name: &str,
    ) -> Result<ServiceInfo, DiscoveryError> {
        let local = self.local_device();
        let mut props = HashMap::new();
        props.insert("id".to_string(), local.device_id.to_string());
        props.insert("name".to_string(), local.name);
        props.insert("fp".to_string(), local.fingerprint);
        props.insert(
            "plat".to_string(),
            format!("{:?}", local.platform).to_lowercase(),
        );
        props.insert("ver".to_string(), local.protocol_version.to_string());

        ServiceInfo::new(
            MDNS_SERVICE_TYPE,
            instance_name,
            host_name,
            "",
            self.transfer_port,
            props,
        )
        .map_err(|e| DiscoveryError::Backend(e.to_string()))
        .map(|s| s.enable_addr_auto())
    }

    async fn run_mdns(&self, cancel: CancellationToken) -> Result<(), DiscoveryError> {
        let mdns = ServiceDaemon::new().map_err(|e| DiscoveryError::Backend(e.to_string()))?;
        let local = self.local_device();
        let instance_name = format!("hs-{}", local.device_id);
        let host_name = format!("{instance_name}.local.");
        let service_info = self.build_mdns_service_info(&instance_name, &host_name)?;

        mdns.register(service_info)
            .map_err(|e| DiscoveryError::Backend(e.to_string()))?;

        let receiver = mdns
            .browse(MDNS_SERVICE_TYPE)
            .map_err(|e| DiscoveryError::Backend(e.to_string()))?;
        let mut name_rx = self.name_tx.subscribe();

        loop {
            tokio::select! {
                _ = cancel.cancelled() => {
                    let _ = mdns.shutdown();
                    break;
                }
                changed = name_rx.changed() => {
                    if changed.is_ok()
                        && let Ok(updated) = self.build_mdns_service_info(&instance_name, &host_name)
                    {
                        let _ = mdns.register(updated);
                    }
                }
                event = receiver.recv_async() => {
                    let local_now = self.local_device();
                    match event {
                        Ok(ServiceEvent::ServiceResolved(info)) => {
                            let id_str = info.get_property_val_str("id").unwrap_or_default();
                            let Ok(device_id) = Uuid::parse_str(id_str) else {
                                continue;
                            };
                            if device_id == local_now.device_id {
                                continue;
                            }
                            let name = info
                                .get_property_val_str("name")
                                .unwrap_or("HollowSend Peer")
                                .to_string();
                            let fp = info
                                .get_property_val_str("fp")
                                .unwrap_or_default()
                                .to_string();
                            if !fp.is_empty() && fp == local_now.fingerprint {
                                continue;
                            }
                            let plat = match info.get_property_val_str("plat").unwrap_or_default() {
                                "android" => hs_protocol::DevicePlatform::Android,
                                "linux" => hs_protocol::DevicePlatform::Linux,
                                "windows" => hs_protocol::DevicePlatform::Windows,
                                "macos" => hs_protocol::DevicePlatform::MacOs,
                                "ios" => hs_protocol::DevicePlatform::Ios,
                                _ => hs_protocol::DevicePlatform::Unknown,
                            };
                            let ver = info
                                .get_property_val_str("ver")
                                .and_then(|v| v.parse::<u16>().ok())
                                .unwrap_or(1);

                            let peer_device = DeviceInfo {
                                device_id,
                                name,
                                platform: plat,
                                protocol_version: ver,
                                fingerprint: fp,
                            };

                            for ip in info.get_addresses() {
                                if ip.is_loopback() {
                                    continue;
                                }
                                if let IpAddr::V6(v6) = ip
                                    && (v6.is_unicast_link_local() || v6.is_unspecified())
                                {
                                    continue;
                                }
                                let addr = SocketAddr::new(*ip, info.get_port());
                                let peer = self.registry.upsert(
                                    peer_device.clone(),
                                    addr,
                                    DiscoverySource::Mdns,
                                    false,
                                    Utc::now(),
                                );
                                let _ = self.events.send(DiscoveryEvent::PeerUpdated(peer));
                            }
                        }
                        Ok(_) => {}
                        Err(_) => break,
                    }
                }
            }
        }
        Ok(())
    }

    async fn run_udp_discovery(&self, cancel: CancellationToken) -> Result<(), DiscoveryError> {
        let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
        socket.set_reuse_address(true)?;
        socket.set_broadcast(true)?;
        socket.set_nonblocking(true)?;
        let bind_addr = SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, self.config.discovery_port);
        socket.bind(&bind_addr.into())?;

        let multicast_ip: Ipv4Addr = self
            .config
            .multicast_addr
            .parse()
            .unwrap_or(Ipv4Addr::new(239, 255, 72, 83));
        if self.config.enable_udp_multicast {
            let mut joined_any = false;
            for ip in all_lan_ipv4s() {
                if let Err(e) = socket.join_multicast_v4(&multicast_ip, &ip) {
                    debug!("UDP multicast join failed on {ip}: {e}");
                } else {
                    joined_any = true;
                }
            }
            if !joined_any
                && let Err(e) = socket.join_multicast_v4(&multicast_ip, &Ipv4Addr::UNSPECIFIED)
            {
                debug!("UDP multicast join fallback failed (broadcast active): {e}");
            }
        }

        let std_sock: StdUdpSocket = socket.into();
        let udp = UdpSocket::from_std(std_sock)?;

        let mut buf = [0u8; 4096];
        let mut tick =
            tokio::time::interval(Duration::from_secs(self.config.announce_interval_secs));

        loop {
            tokio::select! {
                _ = cancel.cancelled() => break,
                _ = tick.tick() => {
                    let beacon = DiscoveryBeacon {
                        device: self.local_device(),
                        transfer_port: self.transfer_port,
                    };
                    if let Ok(beacon_bytes) = serde_json::to_vec(&beacon) {
                        if self.config.enable_udp_multicast {
                            let mcast_target = SocketAddrV4::new(multicast_ip, self.config.discovery_port);
                            let _ = udp.send_to(&beacon_bytes, mcast_target).await;
                        }
                        if self.config.enable_udp_broadcast_fallback {
                            for target in broadcast_targets(self.config.discovery_port) {
                                let _ = udp.send_to(&beacon_bytes, target).await;
                            }
                        }
                    }
                }
                recv = udp.recv_from(&mut buf) => {
                    if let Ok((len, src_addr)) = recv
                        && let Ok(parsed) = serde_json::from_slice::<DiscoveryBeacon>(&buf[..len])
                    {
                        let local_now = self.local_device();
                        if src_addr.ip().is_loopback()
                            || parsed.device.device_id == local_now.device_id
                            || (!parsed.device.fingerprint.is_empty()
                                && parsed.device.fingerprint == local_now.fingerprint)
                        {
                            continue;
                        }
                        let peer_addr = SocketAddr::new(src_addr.ip(), parsed.transfer_port);
                        let source = if self.config.enable_udp_multicast {
                            DiscoverySource::UdpMulticast
                        } else {
                            DiscoverySource::UdpBroadcast
                        };
                        let peer = self.registry.upsert(
                            parsed.device,
                            peer_addr,
                            source,
                            false,
                            Utc::now(),
                        );
                        let _ = self.events.send(DiscoveryEvent::PeerUpdated(peer));
                    }
                }
            }
        }
        Ok(())
    }
}

fn broadcast_targets(port: u16) -> Vec<SocketAddr> {
    let mut targets = vec![SocketAddr::new(IpAddr::V4(Ipv4Addr::BROADCAST), port)];
    if let Ok(ifaces) = if_addrs::get_if_addrs() {
        for iface in ifaces {
            if let if_addrs::IfAddr::V4(v4) = iface.addr
                && !v4.ip.is_loopback()
                && let Some(bcast) = v4.broadcast
            {
                let addr = SocketAddr::new(IpAddr::V4(bcast), port);
                if !targets.contains(&addr) {
                    targets.push(addr);
                }
            }
        }
    }
    targets
}

#[cfg(test)]
mod tests {
    use super::*;
    use hs_protocol::{DevicePlatform, PROTOCOL_VERSION};

    #[test]
    fn peer_registry_deduplicates_and_prunes_stale_lan_peers() {
        let registry = PeerRegistry::default();
        let id = Uuid::new_v4();
        let device = DeviceInfo {
            device_id: id,
            name: "Pixel".to_string(),
            platform: DevicePlatform::Android,
            protocol_version: PROTOCOL_VERSION,
            fingerprint: "fp1".to_string(),
        };
        let t0 = Utc::now();
        let addr1: SocketAddr = "192.168.1.20:48722".parse().unwrap();
        let addr2: SocketAddr = "192.168.1.21:48722".parse().unwrap();

        registry.upsert(
            device.clone(),
            addr1,
            DiscoverySource::UdpBroadcast,
            false,
            t0,
        );
        let merged = registry.upsert(device, addr2, DiscoverySource::Mdns, true, t0);
        assert_eq!(merged.addresses, vec![addr1, addr2]);
        assert_eq!(merged.source, DiscoverySource::Mdns);
        assert!(merged.is_trusted);

        let expired = registry.prune_expired(
            t0 + chrono::Duration::seconds(20),
            chrono::Duration::seconds(15),
        );
        assert_eq!(expired, vec![id]);
        assert!(registry.list().is_empty());
    }
}
