import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { open } from "@tauri-apps/plugin-dialog";

interface DeviceInfo {
  device_id: string;
  name: string;
  platform: string;
  protocol_version: number;
  fingerprint: string;
}

interface RemoteRoute {
  signaling_addr: string;
  outbound_session_id: string;
  inbound_session_id: string;
}

interface LocalStatus {
  device: DeviceInfo;
  listen_port: number | null;
  lan_ip: string | null;
  download_dir: string;
  signaling_addr?: string | null;
}

interface DiscoveredPeer {
  device: DeviceInfo;
  addresses: string[];
  source: string;
  last_seen: string;
  is_trusted: boolean;
  remote_route?: RemoteRoute | null;
}

interface TrustedPeer {
  device_id: string;
  name: string;
  fingerprint: string;
  paired_at: string;
}

interface FileEntry {
  file_id: number;
  relative_path: string;
  size_bytes: number;
}

interface TransferProgress {
  transfer_id: string;
  direction: "send" | "receive";
  peer_name: string;
  bytes_transferred: number;
  total_bytes: number;
  files_completed: number;
  total_files: number;
  bytes_per_sec: number;
  state: string;
}

type CoreEvent =
  | ({ type: "peer_discovered" } & DiscoveredPeer)
  | { type: "peer_removed"; device_id: string }
  | {
      type: "incoming_pair_request";
      request_id: string;
      peer: DeviceInfo;
      peer_addr: string;
    }
  | {
      type: "incoming_transfer_request";
      transfer_id: string;
      peer: DeviceInfo;
      files: FileEntry[];
      total_bytes: number;
    }
  | ({ type: "transfer_progress" } & TransferProgress)
  | { type: "transfer_completed"; transfer_id: string; saved_paths: string[] }
  | { type: "transfer_failed"; transfer_id: string | null; error: string };

type Tab = "transfer" | "settings";

const MATUGEN_TOKEN_MAP: Record<string, string> = {
  surface: "--md-surface",
  surface_container: "--md-surface-container",
  surface_container_high: "--md-surface-container-high",
  primary: "--md-primary",
  on_primary: "--md-on-primary",
  primary_container: "--md-primary-container",
  on_primary_container: "--md-on-primary-container",
  secondary_container: "--md-secondary-container",
  on_secondary_container: "--md-on-secondary-container",
  on_surface: "--md-on-surface",
  on_surface_variant: "--md-on-surface-variant",
  outline_variant: "--md-outline-variant",
  error_container: "--md-error-container",
  on_error_container: "--md-on-error-container",
};

function applyMatugenPalette(tokens: Record<string, string> | null) {
  if (!tokens) return;
  const rootStyle = document.documentElement.style;
  for (const [key, cssVar] of Object.entries(MATUGEN_TOKEN_MAP)) {
    if (tokens[key]) {
      rootStyle.setProperty(cssVar, tokens[key]);
    }
  }
}

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
}

export default function App() {
  const [status, setStatus] = useState<LocalStatus | null>(null);
  const [peers, setPeers] = useState<DiscoveredPeer[]>([]);
  const [trustedPeers, setTrustedPeers] = useState<TrustedPeer[]>([]);
  const [transfers, setTransfers] = useState<Record<string, TransferProgress>>({});
  const [pendingPair, setPendingPair] = useState<{
    request_id: string;
    peer: DeviceInfo;
    peer_addr: string;
  } | null>(null);
  const [pendingOffer, setPendingOffer] = useState<{
    transfer_id: string;
    peer: DeviceInfo;
    files: FileEntry[];
    total_bytes: number;
  } | null>(null);
  const [manualAddr, setManualAddr] = useState("");
  const [inviteCode, setInviteCode] = useState("");
  const [signalingAddr, setSignalingAddr] = useState("");
  const [deviceNameInput, setDeviceNameInput] = useState("");
  const [settingsNotice, setSettingsNotice] = useState<string | null>(null);
  const [generatedInvite, setGeneratedInvite] = useState<{
    code: string;
    link: string;
    expires_at: string;
    signaling_addr?: string | null;
    qr_modules: boolean[][];
  } | null>(null);
  const [stagedFiles, setStagedFiles] = useState<string[]>([]);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);
  const [activeTab, setActiveTab] = useState<Tab>("transfer");

  function upsertPeer(peer: DiscoveredPeer) {
    setPeers((prev) => {
      const idx = prev.findIndex((p) => p.device.device_id === peer.device.device_id);
      if (idx >= 0) {
        const copy = [...prev];
        copy[idx] = peer;
        return copy;
      }
      return [...prev, peer];
    });
  }

  useEffect(() => {
    invoke<Record<string, string> | null>("get_matugen_colors")
      .then(applyMatugenPalette)
      .catch(() => {});
    invoke<LocalStatus>("get_local_status")
      .then((loaded) => {
        setStatus(loaded);
        setDeviceNameInput(loaded.device.name);
        if (loaded.signaling_addr) {
          setSignalingAddr(loaded.signaling_addr);
        }
      })
      .catch(() => {});
    invoke<DiscoveredPeer[]>("list_peers").then(setPeers).catch(() => {});
    invoke<TrustedPeer[]>("list_trusted_peers").then(setTrustedPeers).catch(() => {});

    const unlistenDrop = listen<string[]>("hollowsend://dropped-files", (event) => {
      setStagedFiles((prev) => Array.from(new Set([...prev, ...event.payload])));
    });

    const unlistenPromise = listen<CoreEvent>("hollowsend://event", (event) => {
      const payload = event.payload;
      if (payload.type === "peer_discovered") {
        setPeers((prev) => {
          const idx = prev.findIndex((p) => p.device.device_id === payload.device.device_id);
          if (idx >= 0) {
            const copy = [...prev];
            copy[idx] = payload;
            return copy;
          }
          return [...prev, payload];
        });
      } else if (payload.type === "peer_removed") {
        setPeers((prev) => prev.filter((p) => p.device.device_id !== payload.device_id));
      } else if (payload.type === "incoming_pair_request") {
        setPendingPair(payload);
      } else if (payload.type === "incoming_transfer_request") {
        setPendingOffer(payload);
      } else if (payload.type === "transfer_progress") {
        setTransfers((prev) => ({
          ...prev,
          [payload.transfer_id]: payload,
        }));
      } else if (payload.type === "transfer_failed") {
        setErrorMsg(payload.error);
      }
    });

    return () => {
      unlistenPromise.then((fn) => fn());
      unlistenDrop.then((fn) => fn());
    };
  }, []);

  async function handleAddManualPeer() {
    setErrorMsg(null);
    try {
      const peer = await invoke<DiscoveredPeer>("add_manual_peer", {
        address: manualAddr,
        name: null,
      });
      upsertPeer(peer);
      setManualAddr("");
      invoke<TrustedPeer[]>("list_trusted_peers").then(setTrustedPeers).catch(() => {});
    } catch (err) {
      setErrorMsg(String(err));
    }
  }

  async function handleSelectFiles() {
    const selected = await open({ multiple: true });
    if (!selected) return;
    const filePaths = Array.isArray(selected) ? selected : [selected];
    setStagedFiles((prev) => Array.from(new Set([...prev, ...filePaths])));
  }

  async function handleSendFiles(peer: DiscoveredPeer) {
    setErrorMsg(null);
    const addrs = peer.addresses.filter((addr) => addr.length > 0);
    if (addrs.length === 0 && !peer.remote_route) {
      setErrorMsg("Peer has no reachable address.");
      return;
    }
    let filePaths = stagedFiles;
    if (filePaths.length === 0) {
      const selected = await open({ multiple: true });
      if (!selected) return;
      filePaths = Array.isArray(selected) ? selected : [selected];
    }
    try {
      await invoke("send_files", {
        peerAddrs: addrs,
        remoteRoute: peer.remote_route ?? null,
        peerName: peer.device.name,
        filePaths,
      });
      setStagedFiles([]);
    } catch (err) {
      setErrorMsg(String(err));
    }
  }

  async function handlePairDecision(accept: boolean) {
    if (!pendingPair) return;
    const id = pendingPair.request_id;
    setPendingPair(null);
    await invoke("respond_to_pair", { requestId: id, accept });
    invoke<TrustedPeer[]>("list_trusted_peers").then(setTrustedPeers).catch(() => {});
  }

  async function handleOfferDecision(accept: boolean) {
    if (!pendingOffer) return;
    const id = pendingOffer.transfer_id;
    setPendingOffer(null);
    await invoke("respond_to_transfer", { transferId: id, accept });
  }

  async function handleGenerateInvite() {
    setErrorMsg(null);
    try {
      const inv = await invoke<{
        code: string;
        link: string;
        expires_at: string;
        signaling_addr?: string | null;
        qr_modules: boolean[][];
      }>("generate_remote_invite", { signalingAddr: signalingAddr.trim() || null });
      setGeneratedInvite(inv);
    } catch (err) {
      setErrorMsg(String(err));
    }
  }

  async function handleSaveDeviceName() {
    setErrorMsg(null);
    setSettingsNotice(null);
    try {
      const updated = await invoke<LocalStatus>("set_device_name", {
        name: deviceNameInput,
      });
      setStatus(updated);
      setDeviceNameInput(updated.device.name);
      setSettingsNotice("Device name updated.");
    } catch (err) {
      setErrorMsg(String(err));
    }
  }

  async function handleSaveSignalingServer(value: string | null) {
    setErrorMsg(null);
    setSettingsNotice(null);
    try {
      const updated = await invoke<LocalStatus>("set_signaling_addr", {
        signalingAddr: value,
      });
      setStatus(updated);
      setSignalingAddr(updated.signaling_addr ?? "");
      setSettingsNotice(
        updated.signaling_addr
          ? `Signaling server saved: ${updated.signaling_addr}`
          : "Signaling server cleared."
      );
    } catch (err) {
      setErrorMsg(String(err));
    }
  }

  const transferList = Object.values(transfers);
  const showBack = activeTab === "settings";

  return (
    <div className="app-shell">
      <header className="top-bar-expressive">
        {showBack && (
          <button
            className="circle-btn"
            onClick={() => setActiveTab("transfer")}
            aria-label="Back"
            title="Back"
          >
            <svg width="22" height="22" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
              <path d="M19 11H7.83l4.88-4.88c.39-.39.39-1.03 0-1.42a.996.996 0 0 0-1.41 0l-6.59 6.59a.996.996 0 0 0 0 1.41l6.59 6.59a.996.996 0 1 0 1.41-1.41L7.83 13H19c.55 0 1-.45 1-1s-.45-1-1-1z" />
            </svg>
          </button>
        )}

        <div className="top-pill">
          <h1>{showBack ? "Settings" : "HollowSend"}</h1>
          {!showBack && (
            <span className="subtitle">
              {status?.listen_port
                ? `${status.lan_ip ?? "LAN"}:${status.listen_port}`
                : "Starting..."}
            </span>
          )}
        </div>

        <button
          className="circle-btn"
          onClick={handleGenerateInvite}
          aria-label="Generate Invitation"
          title="Generate Invitation"
        >
          <svg width="22" height="22" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
            <path d="M3 11h8V3H3v8zm2-6h4v4H5V5zm-2 16h8v-8H3v8zm2-6h4v4H5v-4zm8-12v8h8V3h-8zm6 6h-4V5h4v4zm-6 4h2v2h-2v-2zm2 2h2v2h-2v-2zm-2 2h2v2h-2v-2zm4-4h2v2h-2v-2zm2 2h2v2h-2v-2zm-2 2h2v2h-2v-2zm2 2h2v2h-2v-2z" />
          </svg>
        </button>

        <button
          className={showBack ? "circle-btn active" : "circle-btn"}
          onClick={() => setActiveTab(showBack ? "transfer" : "settings")}
          aria-label="Settings"
          title="Settings"
        >
          <svg width="22" height="22" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
            <path d="M19.14 12.94c.04-.3.06-.61.06-.94 0-.32-.02-.64-.07-.94l2.03-1.58a.49.49 0 0 0 .12-.61l-1.92-3.32a.488.488 0 0 0-.59-.22l-2.39.96c-.5-.38-1.03-.7-1.62-.94l-.36-2.54a.484.484 0 0 0-.48-.41h-3.84c-.24 0-.43.17-.47.41l-.36 2.54c-.59.24-1.13.57-1.62.94l-2.39-.96c-.22-.08-.47 0-.59.22L2.74 8.87c-.12.21-.08.47.12.61l2.03 1.58c-.05.3-.07.62-.07.94s.02.64.07.94l-2.03 1.58a.49.49 0 0 0-.12.61l1.92 3.32c.12.22.37.29.59.22l2.39-.96c.5.38 1.03.7 1.62.94l.36 2.54c.05.24.24.41.48.41h3.84c.24 0 .44-.17.47-.41l.36-2.54c.59-.24 1.13-.56 1.62-.94l2.39.96c.22.08.47 0 .59-.22l1.92-3.32c.12-.22.07-.47-.12-.61l-2.01-1.58zM12 15.6c-1.98 0-3.6-1.62-3.6-3.6s1.62-3.6 3.6-3.6 3.6 1.62 3.6 3.6-1.62 3.6-3.6 3.6z" />
          </svg>
        </button>
      </header>

      {generatedInvite && (
        <div className="modal-backdrop" onClick={() => setGeneratedInvite(null)}>
          <div className="modal-card" onClick={(e) => e.stopPropagation()}>
            <h2 style={{ margin: 0 }}>Remote Invitation</h2>
            <div style={{ display: "flex", flexDirection: "column", alignItems: "center", gap: 10 }}>
              {generatedInvite.qr_modules.length > 0 && (
                <svg
                  width={168}
                  height={168}
                  viewBox={`0 0 ${generatedInvite.qr_modules.length} ${generatedInvite.qr_modules.length}`}
                  style={{ background: "#ffffff", padding: 10, borderRadius: 16 }}
                  aria-label="Invitation QR Code"
                >
                  {generatedInvite.qr_modules.map((row, y) =>
                    row.map((dark, x) =>
                      dark ? (
                        <rect key={`${x}-${y}`} x={x} y={y} width={1} height={1} fill="#111318" />
                      ) : null
                    )
                  )}
                </svg>
              )}
              <strong style={{ fontSize: "1.35rem" }}>{generatedInvite.code}</strong>
              <code className="muted" style={{ wordBreak: "break-all", textAlign: "center" }}>
                {generatedInvite.link}
              </code>
              <span className="muted" style={{ fontSize: "0.8rem", textAlign: "center" }}>
                {generatedInvite.signaling_addr
                  ? `LAN + Remote Relay (${generatedInvite.signaling_addr}) active.`
                  : "LAN only. Configure a signaling server in Settings for remote internet connections."}
              </span>
              <span className="muted" style={{ fontSize: "0.8rem", textAlign: "center" }}>
                Share this with the other device. When it connects, approve the pairing request here.
              </span>
            </div>
            <div className="row" style={{ justifyContent: "flex-end" }}>
              <button
                className="btn-text"
                onClick={() => navigator.clipboard?.writeText(generatedInvite.link)}
              >
                Copy Link
              </button>
              <button className="btn-primary" onClick={() => setGeneratedInvite(null)}>
                Done
              </button>
            </div>
          </div>
        </div>
      )}

      {!showBack ? (
        <main className="stack">
          {errorMsg && (
            <div className="banner-error" role="alert">
              <span>{errorMsg}</span>
              <button className="btn-text" onClick={() => setErrorMsg(null)}>
                Dismiss
              </button>
            </div>
          )}

          {stagedFiles.length > 0 && (
            <div className="banner-staged">
              <span>{stagedFiles.length} file(s) staged — tap Send on any device</span>
              <button className="btn-text" onClick={() => setStagedFiles([])}>
                Clear
              </button>
            </div>
          )}

          {pendingPair && (
            <section className="card offer-card">
              <h2>Connection Request from {pendingPair.peer.name}</h2>
              <p className="muted" style={{ marginBottom: 12 }}>
                {pendingPair.peer.platform} · {pendingPair.peer_addr}
              </p>
              <div className="row">
                <button className="btn-primary" onClick={() => handlePairDecision(true)}>
                  Accept
                </button>
                <button className="btn-outlined" onClick={() => handlePairDecision(false)}>
                  Decline
                </button>
              </div>
            </section>
          )}

          {pendingOffer && (
            <section className="card offer-card">
              <h2>Incoming Transfer from {pendingOffer.peer.name}</h2>
              <p className="muted">
                {pendingOffer.files.length} file(s) · Total {formatBytes(pendingOffer.total_bytes)}
              </p>
              <ul className="file-list">
                {pendingOffer.files.map((f) => (
                  <li key={f.file_id}>
                    <span>{f.relative_path}</span>
                    <span className="muted">{formatBytes(f.size_bytes)}</span>
                  </li>
                ))}
              </ul>
              <div className="row" style={{ marginTop: 10 }}>
                <button className="btn-primary" onClick={() => handleOfferDecision(true)}>
                  Accept
                </button>
                <button className="btn-outlined" onClick={() => handleOfferDecision(false)}>
                  Decline
                </button>
              </div>
            </section>
          )}

          <section className="card">
            <div className="card-header">
              <svg width="22" height="22" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
                <path d="M4 6h18V4H4c-1.1 0-2 .9-2 2v11H0v3h14v-3H4V6zm19 2h-6c-.55 0-1 .45-1 1v10c0 .55.45 1 1 1h6c.55 0 1-.45 1-1V9c0-.55-.45-1-1-1zm-1 9h-4v-7h4v7z" />
              </svg>
              <h2>Nearby Devices</h2>
            </div>

            {peers.length === 0 ? (
              <p className="muted" style={{ marginBottom: 12 }}>
                Searching local network via mDNS and UDP...
              </p>
            ) : (
              <ul className="peer-list" style={{ marginBottom: 12 }}>
                {peers.map((peer) => (
                  <li key={peer.device.device_id} className="peer-item">
                    <div>
                      <strong>{peer.device.name}</strong>
                      <div className="muted">
                        {peer.device.platform} ·{" "}
                        {peer.addresses[0] ?? (peer.remote_route ? "Remote relay" : "no address")}
                      </div>
                    </div>
                    <div className="row">
                      <button className="btn-primary" onClick={() => handleSendFiles(peer)}>
                        <svg width="16" height="16" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
                          <path d="M2.01 21L23 12 2.01 3 2 10l15 2-15 2z" />
                        </svg>
                        Send
                      </button>
                      <button
                        className="icon-btn-plain"
                        onClick={async () => {
                          await invoke("remove_peer", { deviceId: peer.device.device_id });
                          setPeers((prev) =>
                            prev.filter((p) => p.device.device_id !== peer.device.device_id)
                          );
                        }}
                        aria-label="Remove device"
                        title="Remove device"
                      >
                        <svg width="20" height="20" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
                          <path d="M19 6.41L17.59 5 12 10.59 6.41 5 5 6.41 10.59 12 5 17.59 6.41 19 12 13.41 17.59 19 19 17.59 13.41 12z" />
                        </svg>
                      </button>
                    </div>
                  </li>
                ))}
              </ul>
            )}

            <div className="row">
              <input
                type="text"
                placeholder="Manual IP:port"
                value={manualAddr}
                onChange={(e) => setManualAddr(e.target.value)}
                aria-label="Manual IP:port"
              />
              <button className="btn-outlined" onClick={handleAddManualPeer} disabled={!manualAddr.trim()}>
                Add
              </button>
            </div>
          </section>

          <section className="card">
            <h2>Remote Connection</h2>
            <div className="row">
              <input
                type="text"
                placeholder="Paste link, code, or address"
                value={inviteCode}
                onChange={(e) => setInviteCode(e.target.value)}
                aria-label="Paste link, code, or address"
              />
              <button
                className="btn-primary"
                disabled={!inviteCode.trim()}
                onClick={async () => {
                  setErrorMsg(null);
                  try {
                    const peer = await invoke<DiscoveredPeer>("connect_remote_target", {
                      input: inviteCode,
                      signalingAddr: signalingAddr.trim() || null,
                    });
                    upsertPeer(peer);
                    setInviteCode("");
                    invoke<TrustedPeer[]>("list_trusted_peers").then(setTrustedPeers).catch(() => {});
                  } catch (err) {
                    setErrorMsg(String(err));
                  }
                }}
              >
                Connect
              </button>
            </div>
            <div className="row" style={{ marginTop: 10 }}>
              <input
                type="text"
                placeholder="Optional signaling server (host:48730)"
                value={signalingAddr}
                onChange={(e) => setSignalingAddr(e.target.value)}
                aria-label="Optional signaling server"
              />
            </div>
          </section>

          <section className="card">
            <h2>Transfer Actions</h2>
            <button className="btn-primary full-width" onClick={handleSelectFiles}>
              <svg width="18" height="18" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
                <path d="M20 6h-8l-2-2H4c-1.1 0-1.99.9-1.99 2L2 18c0 1.1.9 2 2 2h16c1.1 0 2-.9 2-2V8c0-1.1-.9-2-2-2zm0 12H4V8h16v10z" />
              </svg>
              Select Files to Send
            </button>
          </section>

          {trustedPeers.length > 0 && (
            <section className="card">
              <div className="card-header">
                <svg width="20" height="20" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
                  <path d="M12 1L3 5v6c0 5.55 3.84 10.74 9 12 5.16-1.26 9-6.45 9-12V5l-9-4zm-2 16l-4-4 1.41-1.41L10 14.17l6.59-6.59L18 9l-8 8z" />
                </svg>
                <h2>Trusted Devices</h2>
              </div>
              <ul className="peer-list">
                {trustedPeers.map((tp) => (
                  <li key={tp.fingerprint} className="peer-item">
                    <div>
                      <strong>{tp.name}</strong>
                      <div className="muted">
                        <code>{tp.fingerprint.slice(0, 16)}...</code>
                      </div>
                    </div>
                    <button
                      className="btn-text"
                      onClick={async () => {
                        const updated = await invoke<TrustedPeer[]>("revoke_trusted_peer", {
                          fingerprint: tp.fingerprint,
                        });
                        setTrustedPeers(updated);
                      }}
                    >
                      Revoke
                    </button>
                  </li>
                ))}
              </ul>
            </section>
          )}

          {transferList.length > 0 && (
            <section className="stack">
              <div className="row" style={{ justifyContent: "space-between", padding: "0 4px" }}>
                <h2 style={{ margin: 0, fontSize: "1rem" }}>Transfer Activity</h2>
                {transferList.some((t) => t.state === "active") && (
                  <button className="btn-text" onClick={() => invoke("cancel_all_outgoing")}>
                    Cancel Active
                  </button>
                )}
              </div>
              {transferList.map((t) => {
                const pct =
                  t.total_bytes > 0
                    ? Math.min(100, Math.round((t.bytes_transferred / t.total_bytes) * 100))
                    : 100;
                return (
                  <div key={t.transfer_id} className="transfer-item">
                    <div className="row" style={{ justifyContent: "space-between" }}>
                      <strong>
                        {t.direction}: {t.peer_name}
                      </strong>
                      <span className="muted">
                        {t.state} · {formatBytes(t.bytes_per_sec)}/s
                      </span>
                    </div>
                    <progress value={pct} max={100} className="progress-bar" />
                  </div>
                );
              })}
            </section>
          )}
        </main>
      ) : (
        <main className="stack">
          {errorMsg && (
            <div className="banner-error" role="alert">
              <span>{errorMsg}</span>
              <button className="btn-text" onClick={() => setErrorMsg(null)}>
                Dismiss
              </button>
            </div>
          )}

          {settingsNotice && (
            <div className="banner-staged">
              <span>{settingsNotice}</span>
              <button className="btn-text" onClick={() => setSettingsNotice(null)}>
                Dismiss
              </button>
            </div>
          )}

          <section className="card">
            <h2>Device Identity</h2>
            <p className="muted" style={{ marginBottom: 10 }}>
              This name is shown to other devices during discovery, pairing, and file transfers.
            </p>
            <div className="row">
              <input
                type="text"
                placeholder="Device name"
                value={deviceNameInput}
                onChange={(e) => setDeviceNameInput(e.target.value)}
                aria-label="Device name"
              />
              <button
                className="btn-primary"
                disabled={!deviceNameInput.trim()}
                onClick={handleSaveDeviceName}
              >
                Save
              </button>
            </div>
          </section>

          <section className="card">
            <h2>Remote Signaling / Relay</h2>
            <p className="muted" style={{ marginBottom: 10 }}>
              Optional self-hosted signaling server (host:48730) for remote QR/link invitations and relay fallback across networks.
            </p>
            <div className="row">
              <input
                type="text"
                placeholder="Signaling server (host:48730)"
                value={signalingAddr}
                onChange={(e) => setSignalingAddr(e.target.value)}
                aria-label="Signaling server address"
              />
              <button
                className="btn-primary"
                onClick={() => handleSaveSignalingServer(signalingAddr.trim() || null)}
              >
                Save
              </button>
            </div>
          </section>

          <section className="card">
            <h2>Core & Security</h2>
            <p className="muted" style={{ marginBottom: 6 }}>
              Device: {status?.device.name ?? "..."} ({status?.device.platform ?? "..."})
            </p>
            <p className="muted" style={{ marginBottom: 6 }}>
              Listening port: {status?.listen_port ?? "..."}
            </p>
            <p className="muted" style={{ marginBottom: 6 }}>
              Download directory: <code>{status?.download_dir ?? "..."}</code>
            </p>
            <p className="muted" style={{ wordBreak: "break-all" }}>
              Fingerprint: <code>{status?.device.fingerprint ?? "unavailable"}</code>
            </p>
          </section>
        </main>
      )}
    </div>
  );
}
