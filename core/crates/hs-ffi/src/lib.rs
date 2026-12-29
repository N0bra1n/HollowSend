//! FFI & JNI bridge exposing HollowSend Core to Android and future mobile platforms.

use std::collections::VecDeque;
use std::ffi::CString;
use std::net::SocketAddr;
use std::os::raw::c_char;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use hs_core::{CoreEvent, HollowSendConfig, HollowSendNode};
use hs_protocol::DevicePlatform;
use hs_transfer::OutgoingFile;
use jni::JNIEnv;
use jni::objects::{JClass, JString};
use jni::sys::{jboolean, jint, jstring};
use serde::Deserialize;
use tokio::runtime::Runtime;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

struct NativeRuntimeState {
    runtime: Arc<Runtime>,
    node: Arc<HollowSendNode>,
    cancel: CancellationToken,
    events: Arc<Mutex<VecDeque<CoreEvent>>>,
}

static NATIVE_STATE: OnceLock<Mutex<Option<NativeRuntimeState>>> = OnceLock::new();

fn state_lock() -> &'static Mutex<Option<NativeRuntimeState>> {
    NATIVE_STATE.get_or_init(|| Mutex::new(None))
}

/// Returns the static core version string (do not free).
#[unsafe(no_mangle)]
pub extern "C" fn hs_core_version() -> *const c_char {
    c"1.0.0".as_ptr()
}

/// Generates a fresh local DeviceInfo JSON string. Caller must free with `hs_string_free`.
#[unsafe(no_mangle)]
pub extern "C" fn hs_generate_device_info_json() -> *mut c_char {
    let node = HollowSendNode::new(HollowSendConfig {
        platform: DevicePlatform::Android,
        ..Default::default()
    });
    let json = serde_json::to_string(&node.local_device_info()).unwrap_or_default();
    CString::new(json)
        .map(CString::into_raw)
        .unwrap_or(std::ptr::null_mut())
}

/// Frees a C string allocated by `hs-ffi`.
///
/// # Safety
/// `ptr` must be null or a pointer previously returned by `hs-ffi`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hs_string_free(ptr: *mut c_char) {
    if !ptr.is_null() {
        unsafe {
            let _ = CString::from_raw(ptr);
        }
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_nobrain_hollowsend_core_HollowSendBridge_nativeCoreVersion(
    env: JNIEnv,
    _class: JClass,
) -> jstring {
    env.new_string("1.0.0")
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_nobrain_hollowsend_core_HollowSendBridge_nativeStartNode(
    mut env: JNIEnv,
    _class: JClass,
    device_name: JString,
    download_dir: JString,
    listen_port: jint,
) -> jint {
    let Ok(name) = env
        .get_string(&device_name)
        .map(|s| s.to_string_lossy().into_owned())
    else {
        return -1;
    };
    let Ok(dir) = env
        .get_string(&download_dir)
        .map(|s| s.to_string_lossy().into_owned())
    else {
        return -1;
    };

    if let Ok(mut guard) = state_lock().lock()
        && let Some(prev) = guard.take()
    {
        prev.cancel.cancel();
    }

    let Ok(runtime) = Runtime::new() else {
        return -1;
    };
    let dl_path = PathBuf::from(&dir);
    let state_dir = dl_path.parent().unwrap_or(&dl_path);
    let node = HollowSendNode::new(HollowSendConfig {
        device_name: name,
        platform: DevicePlatform::Android,
        listen_port: listen_port.max(0) as u16,
        download_dir: dl_path.clone(),
        identity_path: Some(state_dir.join(".hollowsend_identity.json")),
        trust_store_path: Some(state_dir.join(".hollowsend_trusted_peers.json")),
        ..Default::default()
    });

    let cancel = CancellationToken::new();
    let events = Arc::new(Mutex::new(VecDeque::with_capacity(64)));

    let bound_port = runtime.block_on(async {
        let mut rx = node.subscribe();
        let ev_queue = Arc::clone(&events);
        let ev_cancel = cancel.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = ev_cancel.cancelled() => break,
                    res = rx.recv() => {
                        match res {
                            Ok(evt) => {
                                if let Ok(mut q) = ev_queue.lock() {
                                    if q.len() >= 256 {
                                        q.pop_front();
                                    }
                                    q.push_back(evt);
                                }
                            }
                            Err(_) => break,
                        }
                    }
                }
            }
        });

        node.start(cancel.clone())
            .await
            .map(|addr| addr.port() as jint)
    });

    match bound_port {
        Ok(port) => {
            if let Ok(mut guard) = state_lock().lock() {
                *guard = Some(NativeRuntimeState {
                    runtime: Arc::new(runtime),
                    node,
                    cancel,
                    events,
                });
            }
            port
        }
        Err(_) => -1,
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_nobrain_hollowsend_core_HollowSendBridge_nativePollEventsJson(
    env: JNIEnv,
    _class: JClass,
) -> jstring {
    let drained: Vec<CoreEvent> = state_lock()
        .lock()
        .ok()
        .and_then(|guard| {
            guard.as_ref().and_then(|st| {
                st.events
                    .lock()
                    .ok()
                    .map(|mut q| q.drain(..).collect::<Vec<_>>())
            })
        })
        .unwrap_or_default();

    let json = serde_json::to_string(&drained).unwrap_or_else(|_| "[]".to_string());
    env.new_string(json)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_nobrain_hollowsend_core_HollowSendBridge_nativeRespondToTransfer(
    mut env: JNIEnv,
    _class: JClass,
    transfer_id: JString,
    accept: jboolean,
) -> jboolean {
    let Ok(tid_str) = env
        .get_string(&transfer_id)
        .map(|s| s.to_string_lossy().into_owned())
    else {
        return 0;
    };
    let Ok(tid) = Uuid::parse_str(&tid_str) else {
        return 0;
    };
    let accepted = state_lock()
        .lock()
        .ok()
        .and_then(|guard| {
            guard
                .as_ref()
                .map(|st| st.node.respond_to_transfer(tid, accept != 0))
        })
        .unwrap_or(false);
    u8::from(accepted)
}

#[derive(Deserialize)]
struct FfiOutgoingFile {
    relative_path: String,
    source_path: String,
}

fn parse_outgoing_files(files_json: &str) -> Option<Vec<OutgoingFile>> {
    let parsed = serde_json::from_str::<Vec<FfiOutgoingFile>>(files_json).ok()?;
    Some(
        parsed
            .into_iter()
            .map(|f| OutgoingFile {
                relative_path: f.relative_path,
                source_path: PathBuf::from(f.source_path),
            })
            .collect(),
    )
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_nobrain_hollowsend_core_HollowSendBridge_nativeSendFilesJson(
    mut env: JNIEnv,
    _class: JClass,
    peer_addr: JString,
    peer_name: JString,
    files_json: JString,
) -> jstring {
    let Ok(addr_str) = env
        .get_string(&peer_addr)
        .map(|s| s.to_string_lossy().into_owned())
    else {
        return std::ptr::null_mut();
    };
    let Ok(name_str) = env
        .get_string(&peer_name)
        .map(|s| s.to_string_lossy().into_owned())
    else {
        return std::ptr::null_mut();
    };
    let Ok(files_str) = env
        .get_string(&files_json)
        .map(|s| s.to_string_lossy().into_owned())
    else {
        return std::ptr::null_mut();
    };

    let Ok(addr) = addr_str.parse::<SocketAddr>() else {
        return std::ptr::null_mut();
    };
    let Some(outgoing) = parse_outgoing_files(&files_str) else {
        return std::ptr::null_mut();
    };

    let handle = state_lock().lock().ok().and_then(|guard| {
        guard.as_ref().map(|st| {
            (
                Arc::clone(&st.runtime),
                Arc::clone(&st.node),
                st.cancel.child_token(),
            )
        })
    });

    let result = handle.map(|(runtime, node, cancel)| {
        runtime.block_on(node.send_files(addr, &name_str, &outgoing, cancel))
    });

    match result {
        Some(Ok(tid)) => env
            .new_string(tid.to_string())
            .map(|s| s.into_raw())
            .unwrap_or(std::ptr::null_mut()),
        _ => std::ptr::null_mut(),
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_nobrain_hollowsend_core_HollowSendBridge_nativeSendFilesCandidatesJson(
    mut env: JNIEnv,
    _class: JClass,
    peer_addrs_json: JString,
    peer_name: JString,
    files_json: JString,
) -> jstring {
    let Ok(addrs_raw) = env
        .get_string(&peer_addrs_json)
        .map(|s| s.to_string_lossy().into_owned())
    else {
        return std::ptr::null_mut();
    };
    let Ok(name_str) = env
        .get_string(&peer_name)
        .map(|s| s.to_string_lossy().into_owned())
    else {
        return std::ptr::null_mut();
    };
    let Ok(files_str) = env
        .get_string(&files_json)
        .map(|s| s.to_string_lossy().into_owned())
    else {
        return std::ptr::null_mut();
    };

    let Ok(addrs) = serde_json::from_str::<Vec<SocketAddr>>(&addrs_raw) else {
        return std::ptr::null_mut();
    };
    let Some(outgoing) = parse_outgoing_files(&files_str) else {
        return std::ptr::null_mut();
    };

    let handle = state_lock().lock().ok().and_then(|guard| {
        guard.as_ref().map(|st| {
            (
                Arc::clone(&st.runtime),
                Arc::clone(&st.node),
                st.cancel.child_token(),
            )
        })
    });

    let result = handle.map(|(runtime, node, cancel)| {
        runtime.block_on(node.send_files_candidates(&addrs, &name_str, &outgoing, cancel))
    });

    match result {
        Some(Ok(tid)) => env
            .new_string(tid.to_string())
            .map(|s| s.into_raw())
            .unwrap_or(std::ptr::null_mut()),
        _ => std::ptr::null_mut(),
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_nobrain_hollowsend_core_HollowSendBridge_nativeStopNode(
    _env: JNIEnv,
    _class: JClass,
) {
    if let Ok(mut guard) = state_lock().lock()
        && let Some(st) = guard.take()
    {
        st.cancel.cancel();
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_nobrain_hollowsend_core_HollowSendBridge_nativeGenerateRemoteInviteJson(
    env: JNIEnv,
    _class: JClass,
) -> jstring {
    let json = state_lock()
        .lock()
        .ok()
        .and_then(|guard| {
            guard.as_ref().map(|st| {
                let reachable: Vec<SocketAddr> = hs_discovery::all_lan_ipv4s()
                    .into_iter()
                    .map(|ip| {
                        SocketAddr::new(std::net::IpAddr::V4(ip), st.node.actual_listen_port())
                    })
                    .collect();
                let invite = st.node.generate_remote_invite(&reachable);
                serde_json::to_string(&invite).unwrap_or_default()
            })
        })
        .unwrap_or_default();

    env.new_string(json)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_nobrain_hollowsend_core_HollowSendBridge_nativeListTrustedPeersJson(
    env: JNIEnv,
    _class: JClass,
) -> jstring {
    let json = state_lock()
        .lock()
        .ok()
        .and_then(|guard| {
            guard
                .as_ref()
                .map(|st| serde_json::to_string(&st.node.list_trusted_peers()).unwrap_or_default())
        })
        .unwrap_or_else(|| "[]".to_string());

    env.new_string(json)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_nobrain_hollowsend_core_HollowSendBridge_nativeRevokeTrustedPeer(
    mut env: JNIEnv,
    _class: JClass,
    fingerprint: JString,
) -> jboolean {
    let Ok(fp) = env
        .get_string(&fingerprint)
        .map(|s| s.to_string_lossy().into_owned())
    else {
        return 0;
    };
    let revoked = state_lock()
        .lock()
        .ok()
        .and_then(|guard| guard.as_ref().map(|st| st.node.revoke_trusted_peer(&fp)))
        .unwrap_or(false);
    u8::from(revoked)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_nobrain_hollowsend_core_HollowSendBridge_nativeTrustPeerJson(
    mut env: JNIEnv,
    _class: JClass,
    device_json: JString,
) -> jboolean {
    let Ok(raw) = env
        .get_string(&device_json)
        .map(|s| s.to_string_lossy().into_owned())
    else {
        return 0;
    };
    let Ok(device) = serde_json::from_str::<hs_protocol::DeviceInfo>(&raw) else {
        return 0;
    };
    let ok = state_lock()
        .lock()
        .ok()
        .and_then(|guard| {
            guard.as_ref().map(|st| {
                st.node.trust_peer(&device);
                true
            })
        })
        .unwrap_or(false);
    u8::from(ok)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_nobrain_hollowsend_core_HollowSendBridge_nativeParseRemoteTargetJson(
    mut env: JNIEnv,
    _class: JClass,
    input: JString,
) -> jstring {
    let Ok(raw) = env
        .get_string(&input)
        .map(|s| s.to_string_lossy().into_owned())
    else {
        return std::ptr::null_mut();
    };
    let json = match HollowSendNode::parse_remote_target(&raw) {
        Ok(hs_core::RemoteTarget::Direct(addr)) => {
            serde_json::json!({ "type": "direct", "address": addr.to_string() }).to_string()
        }
        Ok(hs_core::RemoteTarget::DirectCandidates(addrs)) => serde_json::json!({
            "type": "direct_candidates",
            "addresses": addrs.iter().map(ToString::to_string).collect::<Vec<_>>()
        })
        .to_string(),
        Ok(hs_core::RemoteTarget::DirectHost(host)) => {
            serde_json::json!({ "type": "direct_host", "host": host }).to_string()
        }
        Ok(hs_core::RemoteTarget::Invite {
            code,
            signaling_addr,
            addresses,
        }) => serde_json::json!({
            "type": "invite",
            "code": code,
            "signaling_addr": signaling_addr,
            "addresses": addrs_to_strings(&addresses),
        })
        .to_string(),
        Err(e) => serde_json::json!({ "type": "error", "message": e.to_string() }).to_string(),
    };
    env.new_string(json)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

fn addrs_to_strings(addrs: &[SocketAddr]) -> Vec<String> {
    addrs.iter().map(ToString::to_string).collect()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_nobrain_hollowsend_core_HollowSendBridge_nativeGetLocalDeviceInfoJson(
    env: JNIEnv,
    _class: JClass,
) -> jstring {
    let json = state_lock()
        .lock()
        .ok()
        .and_then(|guard| {
            guard
                .as_ref()
                .and_then(|st| serde_json::to_string(&st.node.local_device_info()).ok())
        })
        .unwrap_or_default();
    env.new_string(json)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_nobrain_hollowsend_core_HollowSendBridge_nativeSetDeviceName(
    mut env: JNIEnv,
    _class: JClass,
    device_name: JString,
) -> jboolean {
    let Ok(name) = env
        .get_string(&device_name)
        .map(|s| s.to_string_lossy().into_owned())
    else {
        return 0;
    };
    if name.trim().is_empty() {
        return 0;
    }
    let ok = state_lock()
        .lock()
        .ok()
        .and_then(|guard| {
            guard.as_ref().map(|st| {
                st.node.set_device_name(&name);
                true
            })
        })
        .unwrap_or(false);
    u8::from(ok)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_nobrain_hollowsend_core_HollowSendBridge_nativeListRememberedRemotePeersJson(
    env: JNIEnv,
    _class: JClass,
) -> jstring {
    let json = state_lock()
        .lock()
        .ok()
        .and_then(|guard| {
            guard
                .as_ref()
                .and_then(|st| serde_json::to_string(&st.node.remembered_remote_peers()).ok())
        })
        .unwrap_or_else(|| "[]".to_string());
    env.new_string(json)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_nobrain_hollowsend_core_HollowSendBridge_nativeGenerateRemoteInviteWithSignalingJson(
    mut env: JNIEnv,
    _class: JClass,
    signaling_addr: JString,
) -> jstring {
    let sig_raw = env
        .get_string(&signaling_addr)
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();

    let handle = state_lock().lock().ok().and_then(|guard| {
        guard
            .as_ref()
            .map(|st| (Arc::clone(&st.runtime), Arc::clone(&st.node)))
    });

    let json = match handle {
        Some((runtime, node)) => {
            let reachable: Vec<SocketAddr> = hs_discovery::all_lan_ipv4s()
                .into_iter()
                .map(|ip| SocketAddr::new(std::net::IpAddr::V4(ip), node.actual_listen_port()))
                .collect();
            let sig_trimmed = sig_raw.trim();
            if sig_trimmed.is_empty() {
                let invite = node.generate_remote_invite(&reachable);
                serde_json::json!({ "ok": true, "invite": invite }).to_string()
            } else {
                match runtime
                    .block_on(node.generate_remote_invite_with_signaling(&reachable, sig_trimmed))
                {
                    Ok(invite) => serde_json::json!({ "ok": true, "invite": invite }).to_string(),
                    Err(e) => {
                        serde_json::json!({ "ok": false, "error": e.to_string() }).to_string()
                    }
                }
            }
        }
        None => serde_json::json!({ "ok": false, "error": "Core is not started" }).to_string(),
    };

    env.new_string(json)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_nobrain_hollowsend_core_HollowSendBridge_nativeConnectRemoteTargetJson(
    mut env: JNIEnv,
    _class: JClass,
    input: JString,
    signaling_addr: JString,
) -> jstring {
    let Ok(raw_input) = env
        .get_string(&input)
        .map(|s| s.to_string_lossy().into_owned())
    else {
        return std::ptr::null_mut();
    };
    let sig_raw = env
        .get_string(&signaling_addr)
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();

    let handle = state_lock().lock().ok().and_then(|guard| {
        guard
            .as_ref()
            .map(|st| (Arc::clone(&st.runtime), Arc::clone(&st.node)))
    });

    let json = match handle {
        Some((runtime, node)) => {
            let sig_opt = (!sig_raw.trim().is_empty()).then_some(sig_raw.trim());
            match runtime.block_on(node.connect_remote_target(&raw_input, sig_opt)) {
                Ok(peer) => serde_json::json!({ "ok": true, "peer": peer }).to_string(),
                Err(e) => serde_json::json!({ "ok": false, "error": e.to_string() }).to_string(),
            }
        }
        None => serde_json::json!({ "ok": false, "error": "Core is not started" }).to_string(),
    };

    env.new_string(json)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_nobrain_hollowsend_core_HollowSendBridge_nativeSendFilesWithRouteJson(
    mut env: JNIEnv,
    _class: JClass,
    peer_addrs_json: JString,
    remote_route_json: JString,
    peer_name: JString,
    files_json: JString,
) -> jstring {
    let Ok(addrs_raw) = env
        .get_string(&peer_addrs_json)
        .map(|s| s.to_string_lossy().into_owned())
    else {
        return std::ptr::null_mut();
    };
    let route_raw = env
        .get_string(&remote_route_json)
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let Ok(name_str) = env
        .get_string(&peer_name)
        .map(|s| s.to_string_lossy().into_owned())
    else {
        return std::ptr::null_mut();
    };
    let Ok(files_str) = env
        .get_string(&files_json)
        .map(|s| s.to_string_lossy().into_owned())
    else {
        return std::ptr::null_mut();
    };

    let Ok(addrs) = serde_json::from_str::<Vec<SocketAddr>>(&addrs_raw) else {
        let err =
            serde_json::json!({ "ok": false, "error": "Invalid peer address list" }).to_string();
        return env
            .new_string(err)
            .map(|s| s.into_raw())
            .unwrap_or(std::ptr::null_mut());
    };
    let route: Option<hs_protocol::RemoteRoute> = {
        let trimmed = route_raw.trim();
        if trimmed.is_empty() || trimmed == "null" {
            None
        } else {
            serde_json::from_str(trimmed).ok()
        }
    };
    let Some(outgoing) = parse_outgoing_files(&files_str) else {
        let err = serde_json::json!({ "ok": false, "error": "Invalid file list" }).to_string();
        return env
            .new_string(err)
            .map(|s| s.into_raw())
            .unwrap_or(std::ptr::null_mut());
    };

    let handle = state_lock().lock().ok().and_then(|guard| {
        guard.as_ref().map(|st| {
            (
                Arc::clone(&st.runtime),
                Arc::clone(&st.node),
                st.cancel.child_token(),
            )
        })
    });

    let json = match handle {
        Some((runtime, node, cancel)) => match runtime.block_on(node.send_files_with_route(
            &addrs,
            route.as_ref(),
            &name_str,
            &outgoing,
            cancel,
        )) {
            Ok(tid) => {
                serde_json::json!({ "ok": true, "transfer_id": tid.to_string() }).to_string()
            }
            Err(e) => serde_json::json!({ "ok": false, "error": e.to_string() }).to_string(),
        },
        None => serde_json::json!({ "ok": false, "error": "Core is not started" }).to_string(),
    };

    env.new_string(json)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_nobrain_hollowsend_core_HollowSendBridge_nativeRequestPairJson(
    mut env: JNIEnv,
    _class: JClass,
    peer_addr: JString,
) -> jstring {
    let Ok(addr_str) = env
        .get_string(&peer_addr)
        .map(|s| s.to_string_lossy().into_owned())
    else {
        return std::ptr::null_mut();
    };
    let Ok(addr) = addr_str.parse::<SocketAddr>() else {
        let err =
            serde_json::json!({ "ok": false, "error": format!("Invalid IP:port '{addr_str}'") })
                .to_string();
        return env
            .new_string(err)
            .map(|s| s.into_raw())
            .unwrap_or(std::ptr::null_mut());
    };

    let handle = state_lock().lock().ok().and_then(|guard| {
        guard
            .as_ref()
            .map(|st| (Arc::clone(&st.runtime), Arc::clone(&st.node)))
    });

    let json = match handle {
        Some((runtime, node)) => match runtime.block_on(node.request_pair(addr)) {
            Ok(peer) => serde_json::json!({ "ok": true, "peer": peer }).to_string(),
            Err(e) => serde_json::json!({ "ok": false, "error": e.to_string() }).to_string(),
        },
        None => serde_json::json!({ "ok": false, "error": "Core is not started" }).to_string(),
    };

    env.new_string(json)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_nobrain_hollowsend_core_HollowSendBridge_nativeRequestPairCandidatesJson(
    mut env: JNIEnv,
    _class: JClass,
    peer_addrs_json: JString,
) -> jstring {
    let Ok(raw) = env
        .get_string(&peer_addrs_json)
        .map(|s| s.to_string_lossy().into_owned())
    else {
        return std::ptr::null_mut();
    };
    let Ok(addrs) = serde_json::from_str::<Vec<SocketAddr>>(&raw) else {
        let err = serde_json::json!({ "ok": false, "error": "Invalid connection address list" })
            .to_string();
        return env
            .new_string(err)
            .map(|s| s.into_raw())
            .unwrap_or(std::ptr::null_mut());
    };

    let handle = state_lock().lock().ok().and_then(|guard| {
        guard
            .as_ref()
            .map(|st| (Arc::clone(&st.runtime), Arc::clone(&st.node)))
    });

    let json = match handle {
        Some((runtime, node)) => match runtime.block_on(node.request_pair_candidates(&addrs)) {
            Ok(peer) => serde_json::json!({ "ok": true, "peer": peer }).to_string(),
            Err(e) => serde_json::json!({ "ok": false, "error": e.to_string() }).to_string(),
        },
        None => serde_json::json!({ "ok": false, "error": "Core is not started" }).to_string(),
    };

    env.new_string(json)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_nobrain_hollowsend_core_HollowSendBridge_nativeRespondToPair(
    mut env: JNIEnv,
    _class: JClass,
    request_id: JString,
    accept: jboolean,
) -> jboolean {
    let Ok(id_str) = env
        .get_string(&request_id)
        .map(|s| s.to_string_lossy().into_owned())
    else {
        return 0;
    };
    let Ok(id) = Uuid::parse_str(&id_str) else {
        return 0;
    };
    let ok = state_lock()
        .lock()
        .ok()
        .and_then(|guard| {
            guard
                .as_ref()
                .map(|st| st.node.respond_to_pair(id, accept != 0))
        })
        .unwrap_or(false);
    u8::from(ok)
}
