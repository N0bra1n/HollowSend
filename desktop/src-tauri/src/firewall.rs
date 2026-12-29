use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};

#[cfg(target_os = "linux")]
use tracing::{info, warn};

static PORTS_OPENED_BY_APP: AtomicBool = AtomicBool::new(false);

/// Opens HollowSend's LAN ports (`48721/udp`, `48722/tcp`, and `mdns`) in `firewalld`
/// for the lifetime of this process if `firewalld` is active and they are not already open.
pub fn open_session_ports() {
    #[cfg(target_os = "linux")]
    {
        std::thread::spawn(|| {
            let Ok(state) = Command::new("firewall-cmd").arg("--state").output() else {
                return;
            };
            if !state.status.success() {
                return;
            }

            let udp_open = Command::new("firewall-cmd")
                .args(["--query-port=48721/udp"])
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            let tcp_open = Command::new("firewall-cmd")
                .args(["--query-port=48722/tcp"])
                .status()
                .map(|s| s.success())
                .unwrap_or(false);

            if udp_open && tcp_open {
                return;
            }

            match Command::new("pkexec")
                .args([
                    "sh",
                    "-c",
                    "firewall-cmd --add-port=48721/udp --add-port=48722/tcp && firewall-cmd --add-service=mdns",
                ])
                .status()
            {
                Ok(status) if status.success() => {
                    PORTS_OPENED_BY_APP.store(true, Ordering::SeqCst);
                    info!("Opened temporary firewalld ports for HollowSend session");
                }
                Ok(status) => {
                    warn!("firewall-cmd exited with {status}; LAN discovery may be blocked");
                }
                Err(e) => {
                    warn!("Failed to run firewall-cmd: {e}");
                }
            }
        });
    }
}

/// Closes the temporary `firewalld` ports opened by [`open_session_ports`] on app exit.
pub fn close_session_ports() {
    #[cfg(target_os = "linux")]
    {
        if !PORTS_OPENED_BY_APP.swap(false, Ordering::SeqCst) {
            return;
        }
        match Command::new("pkexec")
            .args([
                "firewall-cmd",
                "--remove-port=48721/udp",
                "--remove-port=48722/tcp",
            ])
            .status()
        {
            Ok(status) if status.success() => {
                info!("Closed temporary HollowSend firewalld ports");
            }
            Ok(status) => {
                warn!("Failed to close temporary firewalld ports (exit {status})");
            }
            Err(e) => {
                warn!("Failed to run firewall-cmd on exit: {e}");
            }
        }
    }
}
