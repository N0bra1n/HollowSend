#[cfg(target_os = "linux")]
use std::process::Command;

#[cfg(target_os = "linux")]
use tracing::{info, warn};

/// Adds HollowSend's LAN rules to `firewalld` once, if it is active and the rules are missing.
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

            let udp_open = firewalld_rule_exists("--query-port=48721/udp");
            let tcp_open = firewalld_rule_exists("--query-port=48722/tcp");
            let mdns_open = firewalld_rule_exists("--query-service=mdns");
            if udp_open && tcp_open && mdns_open {
                return;
            }

            let mut commands = Vec::new();
            if !udp_open {
                commands.push("firewall-cmd --permanent --add-port=48721/udp");
            }
            if !tcp_open {
                commands.push("firewall-cmd --permanent --add-port=48722/tcp");
            }
            if !mdns_open {
                commands.push("firewall-cmd --permanent --add-service=mdns");
            }
            commands.push("firewall-cmd --reload");
            let script = commands.join(" && ");

            match Command::new("pkexec").args(["sh", "-c", &script]).status() {
                Ok(status) if status.success() => {
                    info!("Added permanent firewalld rules for HollowSend");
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

#[cfg(target_os = "linux")]
fn firewalld_rule_exists(query: &str) -> bool {
    Command::new("firewall-cmd")
        .args(["--permanent", query])
        .output()
        .map(|output| output.status.success())
        .unwrap_or(false)
}
