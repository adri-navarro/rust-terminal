//! User-level background service installer (`launchd` on macOS, `systemd --user` on Linux)
//! for `itsadri-terminal --panel-server`.

use std::fs;
use std::path::Path;
use std::process::Command;

pub const LAUNCHD_LABEL: &str = "dev.itsadri.terminal-panel";
pub const SYSTEMD_UNIT_NAME: &str = "itsadri-terminal-panel.service";

/// Renders a macOS LaunchAgent `.plist` running `<binary> --panel-server` at login.
pub fn render_launchd_plist(binary_path: &Path, log_dir: &Path) -> String {
    let bin = xml_escape(&binary_path.to_string_lossy());
    let stdout_log = xml_escape(&log_dir.join("panel-server.out.log").to_string_lossy());
    let stderr_log = xml_escape(&log_dir.join("panel-server.err.log").to_string_lossy());
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{LAUNCHD_LABEL}</string>
    <key>ProgramArguments</key>
    <array>
        <string>{bin}</string>
        <string>--panel-server</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <true/>
    <key>StandardOutPath</key>
    <string>{stdout_log}</string>
    <key>StandardErrorPath</key>
    <string>{stderr_log}</string>
</dict>
</plist>
"#
    )
}

/// Renders a Linux `systemd --user` service unit running `<binary> --panel-server`.
pub fn render_systemd_unit(binary_path: &Path) -> String {
    let bin = binary_path.to_string_lossy();
    format!(
        "[Unit]\n\
         Description=itsadri-terminal Second Panel LAN Server\n\
         After=network-online.target\n\
         \n\
         [Service]\n\
         Type=simple\n\
         ExecStart=\"{bin}\" --panel-server\n\
         Restart=on-failure\n\
         RestartSec=3\n\
         \n\
         [Install]\n\
         WantedBy=default.target\n"
    )
}

fn xml_escape(raw: &str) -> String {
    raw.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

pub fn install_panel_service() -> Result<String, String> {
    let binary = std::env::current_exe()
        .map_err(|e| format!("Failed to resolve current binary path: {e}"))?;
    let home = dirs::home_dir().ok_or_else(|| "Could not determine home directory".to_string())?;

    #[cfg(target_os = "macos")]
    {
        let agents_dir = home.join("Library").join("LaunchAgents");
        let log_dir = home.join("Library").join("Logs").join("itsadri-terminal");
        fs::create_dir_all(&agents_dir)
            .map_err(|e| format!("Failed to create {}: {e}", agents_dir.display()))?;
        fs::create_dir_all(&log_dir)
            .map_err(|e| format!("Failed to create {}: {e}", log_dir.display()))?;

        let plist_path = agents_dir.join(format!("{LAUNCHD_LABEL}.plist"));
        let plist = render_launchd_plist(&binary, &log_dir);
        fs::write(&plist_path, plist)
            .map_err(|e| format!("Failed to write {}: {e}", plist_path.display()))?;

        // SAFETY: `getuid` has no preconditions and cannot fail.
        let uid = unsafe { libc::getuid() };
        let domain = format!("gui/{uid}");
        let _ = Command::new("launchctl")
            .args(["bootout", &domain, &plist_path.to_string_lossy()])
            .status();

        let status = Command::new("launchctl")
            .args(["bootstrap", &domain, &plist_path.to_string_lossy()])
            .status();
        let ok = status.map(|s| s.success()).unwrap_or(false);
        if !ok {
            let fallback = Command::new("launchctl")
                .args(["load", "-w", &plist_path.to_string_lossy()])
                .status()
                .map_err(|e| format!("launchctl failed: {e}"))?;
            if !fallback.success() {
                return Err(format!(
                    "Wrote {} but launchctl failed to load it",
                    plist_path.display()
                ));
            }
        }
        Ok(format!(
            "Installed and started macOS LaunchAgent at {}",
            plist_path.display()
        ))
    }

    #[cfg(not(target_os = "macos"))]
    {
        let unit_dir = home.join(".config").join("systemd").join("user");
        fs::create_dir_all(&unit_dir)
            .map_err(|e| format!("Failed to create {}: {e}", unit_dir.display()))?;
        let unit_path = unit_dir.join(SYSTEMD_UNIT_NAME);
        let unit = render_systemd_unit(&binary);
        fs::write(&unit_path, unit)
            .map_err(|e| format!("Failed to write {}: {e}", unit_path.display()))?;

        let _ = Command::new("systemctl")
            .args(["--user", "daemon-reload"])
            .status();
        let status = Command::new("systemctl")
            .args(["--user", "enable", "--now", SYSTEMD_UNIT_NAME])
            .status()
            .map_err(|e| format!("systemctl failed: {e}"))?;
        if !status.success() {
            return Err(format!(
                "Wrote {} but `systemctl --user enable --now` failed",
                unit_path.display()
            ));
        }
        Ok(format!(
            "Installed and started systemd user service at {}",
            unit_path.display()
        ))
    }
}

pub fn uninstall_panel_service() -> Result<String, String> {
    let home = dirs::home_dir().ok_or_else(|| "Could not determine home directory".to_string())?;

    #[cfg(target_os = "macos")]
    {
        let plist_path = home
            .join("Library")
            .join("LaunchAgents")
            .join(format!("{LAUNCHD_LABEL}.plist"));
        // SAFETY: `getuid` has no preconditions and cannot fail.
        let uid = unsafe { libc::getuid() };
        let domain = format!("gui/{uid}");
        let _ = Command::new("launchctl")
            .args(["bootout", &domain, &plist_path.to_string_lossy()])
            .status();
        let _ = Command::new("launchctl")
            .args(["unload", "-w", &plist_path.to_string_lossy()])
            .status();
        if plist_path.exists() {
            fs::remove_file(&plist_path)
                .map_err(|e| format!("Failed to remove {}: {e}", plist_path.display()))?;
        }
        Ok(format!(
            "Uninstalled macOS LaunchAgent ({})",
            plist_path.display()
        ))
    }

    #[cfg(not(target_os = "macos"))]
    {
        let unit_path = home
            .join(".config")
            .join("systemd")
            .join("user")
            .join(SYSTEMD_UNIT_NAME);
        let _ = Command::new("systemctl")
            .args(["--user", "disable", "--now", SYSTEMD_UNIT_NAME])
            .status();
        if unit_path.exists() {
            fs::remove_file(&unit_path)
                .map_err(|e| format!("Failed to remove {}: {e}", unit_path.display()))?;
        }
        let _ = Command::new("systemctl")
            .args(["--user", "daemon-reload"])
            .status();
        Ok(format!(
            "Uninstalled systemd user service ({})",
            unit_path.display()
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launchd_plist_contains_label_binary_and_panel_flag() {
        let plist = render_launchd_plist(
            Path::new("/Users/adri/.local/bin/itsadri-terminal"),
            Path::new("/Users/adri/Library/Logs/itsadri-terminal"),
        );
        assert!(plist.contains(LAUNCHD_LABEL));
        assert!(plist.contains("<string>/Users/adri/.local/bin/itsadri-terminal</string>"));
        assert!(plist.contains("<string>--panel-server</string>"));
        assert!(plist.contains("<key>RunAtLoad</key>"));
    }

    #[test]
    fn systemd_unit_contains_exec_start_and_restart() {
        let unit = render_systemd_unit(Path::new("/usr/local/bin/itsadri-terminal"));
        assert!(unit.contains("ExecStart=\"/usr/local/bin/itsadri-terminal\" --panel-server"));
        assert!(unit.contains("Restart=on-failure"));
    }
}
