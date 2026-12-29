mod firewall;

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use hs_core::{CoreEvent, HollowSendConfig, HollowSendNode, RemoteInvite, RemoteTarget};
use hs_discovery::DiscoveredPeer;
use hs_protocol::{DeviceInfo, DevicePlatform};
use hs_security::TrustedPeer;
use hs_signaling::{SignalRequest, SignalResponse, send_signal_request};
use hs_transfer::OutgoingFile;
use serde::Serialize;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{DragDropEvent, Emitter, Manager, State, WindowEvent};
use tauri_plugin_notification::NotificationExt;
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};
use uuid::Uuid;

struct AppState {
    node: Arc<HollowSendNode>,
    listen_port: Mutex<Option<u16>>,
    peers: Mutex<HashMap<Uuid, DiscoveredPeer>>,
    active_cancellations: Mutex<HashMap<Uuid, CancellationToken>>,
}

#[derive(Serialize)]
struct LocalStatus {
    device: DeviceInfo,
    listen_port: Option<u16>,
    lan_ip: Option<String>,
    download_dir: String,
}

#[tauri::command]
fn get_local_status(state: State<'_, AppState>) -> LocalStatus {
    let listen_port = state.listen_port.lock().ok().and_then(|g| *g);
    LocalStatus {
        device: state.node.local_device_info(),
        listen_port,
        lan_ip: hs_discovery::primary_lan_ipv4().map(|ip| ip.to_string()),
        download_dir: state.node.config().download_dir.display().to_string(),
    }
}

#[tauri::command]
fn list_peers(state: State<'_, AppState>) -> Vec<DiscoveredPeer> {
    state
        .peers
        .lock()
        .map(|g| g.values().cloned().collect())
        .unwrap_or_default()
}

#[tauri::command]
async fn add_manual_peer(
    state: State<'_, AppState>,
    address: String,
    _name: Option<String>,
) -> Result<DiscoveredPeer, String> {
    let addrs = match HollowSendNode::parse_remote_target(&address).map_err(|e| e.to_string())? {
        RemoteTarget::Direct(addr) => vec![addr],
        RemoteTarget::DirectCandidates(addrs) => addrs,
        RemoteTarget::InviteCode(_) => {
            return Err(
                "Enter a valid IP or IP:port (e.g. 192.168.1.10 or 192.168.1.10:48722)".to_string(),
            );
        }
    };
    let node = Arc::clone(&state.node);
    let peer = node
        .request_pair_candidates(&addrs)
        .await
        .map_err(|e| e.to_string())?;
    if let Ok(mut guard) = state.peers.lock() {
        guard.insert(peer.device.device_id, peer.clone());
    }
    Ok(peer)
}

#[tauri::command]
fn remove_peer(state: State<'_, AppState>, device_id: String) -> Result<bool, String> {
    let id = Uuid::parse_str(&device_id).map_err(|e| e.to_string())?;
    let removed = state
        .peers
        .lock()
        .map(|mut g| g.remove(&id).is_some())
        .unwrap_or(false);
    Ok(removed)
}

#[tauri::command]
fn respond_to_pair(
    state: State<'_, AppState>,
    request_id: String,
    accept: bool,
) -> Result<bool, String> {
    let id = Uuid::parse_str(&request_id).map_err(|e| e.to_string())?;
    Ok(state.node.respond_to_pair(id, accept))
}

#[tauri::command]
async fn send_files(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    peer_addrs: Vec<String>,
    peer_name: String,
    file_paths: Vec<String>,
) -> Result<String, String> {
    let addrs: Vec<SocketAddr> = peer_addrs
        .iter()
        .map(|raw| {
            raw.parse::<SocketAddr>()
                .map_err(|e| format!("Invalid peer address '{raw}': {e}"))
        })
        .collect::<Result<_, _>>()?;
    if addrs.is_empty() {
        return Err("Peer has no reachable address".to_string());
    }
    if file_paths.is_empty() {
        return Err("No files selected".to_string());
    }

    let mut outgoing = Vec::new();
    for raw in file_paths {
        let path = PathBuf::from(&raw);
        collect_outgoing_paths(&path, &path, &mut outgoing)?;
    }
    if outgoing.is_empty() {
        return Err("No files found in selection".to_string());
    }

    let cancel = CancellationToken::new();
    let op_id = Uuid::new_v4();
    if let Ok(mut map) = state.active_cancellations.lock() {
        map.insert(op_id, cancel.clone());
    }

    let node = Arc::clone(&state.node);
    let result = node
        .send_files_candidates(&addrs, &peer_name, &outgoing, cancel)
        .await;

    if let Ok(mut map) = state.active_cancellations.lock() {
        map.remove(&op_id);
    }

    match result {
        Ok(tid) => Ok(tid.to_string()),
        Err(e) => {
            let _ = app.emit(
                "hollowsend://event",
                CoreEvent::TransferFailed {
                    transfer_id: None,
                    error: e.to_string(),
                },
            );
            Err(e.to_string())
        }
    }
}

#[tauri::command]
fn respond_to_transfer(
    state: State<'_, AppState>,
    transfer_id: String,
    accept: bool,
) -> Result<bool, String> {
    let tid = Uuid::parse_str(&transfer_id).map_err(|e| e.to_string())?;
    Ok(state.node.respond_to_transfer(tid, accept))
}

#[tauri::command]
fn cancel_all_outgoing(state: State<'_, AppState>) {
    if let Ok(mut map) = state.active_cancellations.lock() {
        for (_, token) in map.drain() {
            token.cancel();
        }
    }
}

#[tauri::command]
fn list_trusted_peers(state: State<'_, AppState>) -> Vec<TrustedPeer> {
    state.node.list_trusted_peers()
}

#[tauri::command]
fn trust_peer(state: State<'_, AppState>, device: DeviceInfo) -> Vec<TrustedPeer> {
    state.node.trust_peer(&device);
    state.node.list_trusted_peers()
}

#[tauri::command]
fn revoke_trusted_peer(state: State<'_, AppState>, fingerprint: String) -> Vec<TrustedPeer> {
    state.node.revoke_trusted_peer(&fingerprint);
    state.node.list_trusted_peers()
}

#[tauri::command]
fn get_matugen_colors() -> Option<HashMap<String, String>> {
    let home = std::env::var_os("HOME").map(PathBuf::from)?;
    let candidates = [
        home.join(".local/state/quickshell/user/generated/colors.json"),
        home.join(".cache/matugen/colors.json"),
        home.join(".config/matugen/colors.json"),
    ];
    for path in candidates {
        if let Ok(raw) = std::fs::read_to_string(&path)
            && let Ok(map) = serde_json::from_str::<HashMap<String, String>>(&raw)
            && map.contains_key("surface")
            && map.contains_key("primary")
        {
            return Some(map);
        }
    }
    None
}

#[tauri::command]
async fn generate_remote_invite(
    state: State<'_, AppState>,
    signaling_addr: Option<String>,
) -> Result<RemoteInvite, String> {
    let port = state
        .listen_port
        .lock()
        .ok()
        .and_then(|g| *g)
        .unwrap_or(48722);
    let local_addrs: Vec<SocketAddr> = hs_discovery::all_lan_ipv4s()
        .into_iter()
        .map(|ip| SocketAddr::new(std::net::IpAddr::V4(ip), port))
        .collect();
    let invite = state.node.generate_remote_invite(&local_addrs);

    if let Some(sig_raw) = signaling_addr
        && !sig_raw.trim().is_empty()
    {
        let sig_addr: SocketAddr = sig_raw
            .trim()
            .parse()
            .map_err(|e| format!("Invalid signaling address: {e}"))?;
        let resp = send_signal_request(
            sig_addr,
            &SignalRequest::RegisterInvite {
                code: invite.code.clone(),
                device: state.node.local_device_info(),
                reachable_addrs: local_addrs,
                ttl_secs: 600,
            },
        )
        .await
        .map_err(|e| format!("Signaling server unreachable: {e}"))?;
        if resp != SignalResponse::Registered {
            return Err("Failed to register invite with signaling server".to_string());
        }
    }
    Ok(invite)
}

#[tauri::command]
async fn connect_remote_target(
    state: State<'_, AppState>,
    input: String,
    signaling_addr: Option<String>,
) -> Result<DiscoveredPeer, String> {
    let target = HollowSendNode::parse_remote_target(&input).map_err(|e| e.to_string())?;
    let node = Arc::clone(&state.node);
    let peer = match target {
        RemoteTarget::Direct(addr) => node
            .request_pair_candidates(&[addr])
            .await
            .map_err(|e| e.to_string())?,
        RemoteTarget::DirectCandidates(addrs) => node
            .request_pair_candidates(&addrs)
            .await
            .map_err(|e| e.to_string())?,
        RemoteTarget::InviteCode(code) => {
            let sig_raw = signaling_addr
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| {
                    "Short codes need a relay/signaling server. Scan the QR code or paste the hollowsend:// link instead."
                        .to_string()
                })?;
            let sig_addr: SocketAddr = sig_raw
                .trim()
                .parse()
                .map_err(|e| format!("Invalid signaling address: {e}"))?;
            match send_signal_request(sig_addr, &SignalRequest::ResolveInvite { code })
                .await
                .map_err(|e| format!("Signaling server unreachable: {e}"))?
            {
                SignalResponse::Resolved {
                    reachable_addrs, ..
                } => {
                    if reachable_addrs.is_empty() {
                        return Err("Peer has no reachable address".to_string());
                    }
                    node.request_pair_candidates(&reachable_addrs)
                        .await
                        .map_err(|e| e.to_string())?
                }
                SignalResponse::NotFound => return Err("Connection code not found".to_string()),
                SignalResponse::Expired => return Err("Connection code expired".to_string()),
                SignalResponse::AlreadyUsed => {
                    return Err("Connection code was already used".to_string());
                }
                SignalResponse::Error { message } => return Err(message),
                SignalResponse::Registered
                | SignalResponse::RelayWaiting
                | SignalResponse::RelayPaired => {
                    return Err("Unexpected signaling response".to_string());
                }
            }
        }
    };

    if let Ok(mut guard) = state.peers.lock() {
        guard.insert(peer.device.device_id, peer.clone());
    }
    Ok(peer)
}

fn collect_outgoing_paths(
    root: &Path,
    current: &Path,
    out: &mut Vec<OutgoingFile>,
) -> Result<(), String> {
    let base_name = root
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| format!("Invalid path: {}", root.display()))?;

    if current.is_file() {
        let rel = if current == root {
            base_name.to_string()
        } else {
            let suffix = current
                .strip_prefix(root)
                .map_err(|e| e.to_string())?
                .to_string_lossy()
                .replace('\\', "/");
            format!("{base_name}/{suffix}")
        };
        out.push(OutgoingFile {
            relative_path: rel,
            source_path: current.to_path_buf(),
        });
        return Ok(());
    }

    if current.is_dir() {
        let entries = std::fs::read_dir(current).map_err(|e| e.to_string())?;
        for entry in entries {
            let entry = entry.map_err(|e| e.to_string())?;
            collect_outgoing_paths(root, &entry.path(), out)?;
        }
    }
    Ok(())
}

fn default_download_dir(app: &tauri::AppHandle) -> PathBuf {
    app.path()
        .download_dir()
        .unwrap_or_else(|_| Path::new(".").to_path_buf())
        .join("HollowSend")
}

fn current_platform() -> DevicePlatform {
    #[cfg(target_os = "linux")]
    {
        DevicePlatform::Linux
    }
    #[cfg(target_os = "windows")]
    {
        DevicePlatform::Windows
    }
    #[cfg(target_os = "macos")]
    {
        DevicePlatform::MacOs
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
    {
        DevicePlatform::Unknown
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .try_init();

    let hostname = std::env::var("HOSTNAME")
        .or_else(|_| std::env::var("COMPUTERNAME"))
        .unwrap_or_else(|_| "HollowSend Desktop".to_string());

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .on_window_event(|window, event| {
            if let WindowEvent::DragDrop(DragDropEvent::Drop { paths, .. }) = event {
                let path_strings: Vec<String> = paths
                    .iter()
                    .filter(|p| p.is_file() || p.is_dir())
                    .map(|p| p.display().to_string())
                    .collect();
                if !path_strings.is_empty() {
                    let _ = window.emit("hollowsend://dropped-files", path_strings);
                }
            }
        })
        .setup(move |app| {
            let show_item = MenuItem::with_id(app, "show", "Show HollowSend", true, None::<&str>)?;
            let quit_item = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&show_item, &quit_item])?;

            if let Some(icon) = app.default_window_icon().cloned() {
                let _ = TrayIconBuilder::new()
                    .icon(icon)
                    .menu(&menu)
                    .on_menu_event(|app, event| match event.id.as_ref() {
                        "show" => {
                            if let Some(win) = app.get_webview_window("main") {
                                let _ = win.show();
                                let _ = win.set_focus();
                            }
                        }
                        "quit" => {
                            app.exit(0);
                        }
                        _ => {}
                    })
                    .on_tray_icon_event(|tray, event| {
                        if let TrayIconEvent::Click {
                            button: MouseButton::Left,
                            button_state: MouseButtonState::Up,
                            ..
                        } = event
                            && let Some(win) = tray.app_handle().get_webview_window("main")
                        {
                            let _ = win.show();
                            let _ = win.set_focus();
                        }
                    })
                    .build(app);
            }

            let download_dir = default_download_dir(app.handle());
            let _ = std::fs::create_dir_all(&download_dir);
            let config_dir = app.path().app_config_dir().ok();
            let identity_path = config_dir
                .as_ref()
                .map(|dir| dir.join("device_identity.json"));
            let trust_store_path = config_dir.map(|dir| dir.join("trusted_peers.json"));

            let node = HollowSendNode::new(HollowSendConfig {
                device_name: hostname.clone(),
                platform: current_platform(),
                listen_port: 48722,
                download_dir,
                identity_path,
                trust_store_path,
                ..Default::default()
            });

            app.manage(AppState {
                node: Arc::clone(&node),
                listen_port: Mutex::new(None),
                peers: Mutex::new(HashMap::new()),
                active_cancellations: Mutex::new(HashMap::new()),
            });

            let app_handle = app.handle().clone();
            firewall::open_session_ports();
            let cancel = CancellationToken::new();
            tauri::async_runtime::spawn(async move {
                let mut rx = node.subscribe();
                match node.start(cancel).await {
                    Ok(addr) => {
                        info!("HollowSend node listening on {addr}");
                        if let Some(state) = app_handle.try_state::<AppState>()
                            && let Ok(mut port_guard) = state.listen_port.lock()
                        {
                            *port_guard = Some(addr.port());
                        }
                    }
                    Err(e) => {
                        warn!("Failed to bind default port 48722 ({e})");
                    }
                }

                while let Ok(evt) = rx.recv().await {
                    if let Some(state) = app_handle.try_state::<AppState>() {
                        match &evt {
                            CoreEvent::PeerDiscovered(peer) => {
                                if let Ok(mut map) = state.peers.lock() {
                                    map.insert(peer.device.device_id, peer.clone());
                                }
                            }
                            CoreEvent::PeerRemoved { device_id } => {
                                if let Ok(mut map) = state.peers.lock() {
                                    map.remove(device_id);
                                }
                            }
                            CoreEvent::IncomingPairRequest { peer, .. } => {
                                let _ = app_handle
                                    .notification()
                                    .builder()
                                    .title("Connection Request")
                                    .body(format!("{} wants to connect", peer.name))
                                    .show();
                            }
                            CoreEvent::IncomingTransferRequest { peer, files, .. } => {
                                let _ = app_handle
                                    .notification()
                                    .builder()
                                    .title("Incoming Transfer")
                                    .body(format!(
                                        "{} wants to send {} file(s)",
                                        peer.name,
                                        files.len()
                                    ))
                                    .show();
                            }
                            CoreEvent::TransferCompleted { saved_paths, .. } => {
                                let _ = app_handle
                                    .notification()
                                    .builder()
                                    .title("Transfer Complete")
                                    .body(format!("Saved {} file(s)", saved_paths.len()))
                                    .show();
                            }
                            _ => {}
                        }
                    }
                    let _ = app_handle.emit("hollowsend://event", &evt);
                }
            });

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_local_status,
            list_peers,
            add_manual_peer,
            remove_peer,
            respond_to_pair,
            send_files,
            respond_to_transfer,
            cancel_all_outgoing,
            generate_remote_invite,
            connect_remote_target,
            list_trusted_peers,
            trust_peer,
            revoke_trusted_peer,
            get_matugen_colors,
        ])
        .build(tauri::generate_context!())
        .expect("error while building HollowSend Desktop");

    app.run(|_app_handle, _event| {});
}
