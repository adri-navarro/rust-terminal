//! Zero-dependency LAN mDNS / Bonjour advertisement (`_itsadri-panel._tcp`).
//!
//! Uses macOS's built-in `dns-sd` or Linux's `avahi-publish-service` so Android's
//! `NsdManager` can discover the panel server automatically even when the host IP changes.

use std::process::{Child, Command, Stdio};

pub const MDNS_SERVICE_TYPE: &str = "_itsadri-panel._tcp";

pub struct MdnsAdvertiser {
    child: Option<Child>,
}

impl MdnsAdvertiser {
    /// Starts advertising `_itsadri-panel._tcp` on `port`. Returns `None` silently if
    /// the platform mDNS CLI tool is unavailable.
    pub fn start(host: &str, port: u16) -> Option<Self> {
        let name = if host.trim().is_empty() {
            "itsadri-terminal"
        } else {
            host.trim()
        };
        let port_str = port.to_string();
        let host_txt = format!("host={name}");

        #[cfg(target_os = "macos")]
        let child = Command::new("dns-sd")
            .args([
                "-R",
                name,
                MDNS_SERVICE_TYPE,
                "local",
                &port_str,
                "v=1",
                &host_txt,
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .ok();

        #[cfg(not(target_os = "macos"))]
        let child = Command::new("avahi-publish-service")
            .args([name, MDNS_SERVICE_TYPE, &port_str, "v=1", &host_txt])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .ok();

        child.map(|c| {
            tracing::info!(
                service = MDNS_SERVICE_TYPE,
                port,
                "mDNS panel service advertised"
            );
            Self { child: Some(c) }
        })
    }

    pub fn stop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for MdnsAdvertiser {
    fn drop(&mut self) {
        self.stop();
    }
}
