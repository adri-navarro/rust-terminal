//! Host system controls (Stream Deck style) and live audio/battery/now-playing state.

use super::domain::{NowPlayingDto, PanelError, SystemOp, SystemStateDto};
use std::process::{Command, Stdio};

/// Probes current volume, mute, battery, and now-playing media state.
///
/// Missing tools or unsupported platforms degrade gracefully to `None` fields.
pub fn probe_system_state() -> SystemStateDto {
    let (volume_pct, muted) = probe_audio();
    let (battery_pct, battery_charging) = probe_battery();
    let now_playing = probe_now_playing();
    SystemStateDto {
        volume_pct,
        muted,
        battery_pct,
        battery_charging,
        now_playing,
    }
}

/// Executes a typed host system operation.
pub fn execute_system_op(
    op: &SystemOp,
    value: Option<i32>,
    text: Option<&str>,
) -> Result<String, PanelError> {
    match op {
        SystemOp::VolumeUp => adjust_volume(value.unwrap_or(10).clamp(1, 50)),
        SystemOp::VolumeDown => adjust_volume(-value.unwrap_or(10).clamp(1, 50)),
        SystemOp::VolumeMute => toggle_mute(),
        SystemOp::VolumeSet => {
            let pct = value
                .ok_or_else(|| PanelError::BadRequest("volume_set requires 'value' (0..=100)".into()))?
                .clamp(0, 100) as u8;
            set_volume(pct)
        }
        SystemOp::BrightnessUp => adjust_brightness(true),
        SystemOp::BrightnessDown => adjust_brightness(false),
        SystemOp::MediaPlayPause => media_command("playpause"),
        SystemOp::MediaNext => media_command("next"),
        SystemOp::MediaPrev => media_command("previous"),
        SystemOp::LockScreen => lock_screen(),
        SystemOp::SleepDisplay => sleep_display(),
        SystemOp::ToggleDnd => toggle_dnd(),
        SystemOp::PasteText => {
            let content = text
                .filter(|s| !s.is_empty())
                .ok_or_else(|| PanelError::BadRequest("paste_text requires non-empty 'text'".into()))?;
            paste_text(content)
        }
        SystemOp::Keystroke => {
            let combo = text
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| PanelError::BadRequest("keystroke requires non-empty 'text'".into()))?;
            send_keystroke(combo)
        }
    }
}

/// Parses a keystroke string like `"cmd+shift+4"` or `"ctrl+alt+t"` into `(modifiers, key)`.
pub fn parse_keystroke(combo: &str) -> Result<(Vec<String>, String), PanelError> {
    let parts: Vec<&str> = combo
        .split('+')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if parts.is_empty() {
        return Err(PanelError::BadRequest("Keystroke cannot be empty".into()));
    }
    let key = parts
        .last()
        .copied()
        .unwrap_or("")
        .to_ascii_lowercase();
    if key.is_empty()
        || !key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ',' | '/' | '[' | ']'))
    {
        return Err(PanelError::BadRequest(format!(
            "Unsupported key '{key}' in keystroke"
        )));
    }
    let mut mods = Vec::new();
    for raw_mod in &parts[..parts.len() - 1] {
        let m = match raw_mod.to_ascii_lowercase().as_str() {
            "cmd" | "command" | "super" | "meta" => "cmd",
            "ctrl" | "control" => "ctrl",
            "alt" | "opt" | "option" => "alt",
            "shift" => "shift",
            other => {
                return Err(PanelError::BadRequest(format!(
                    "Unsupported modifier '{other}'; expected cmd|ctrl|alt|shift"
                )));
            }
        };
        if !mods.iter().any(|existing| existing == m) {
            mods.push(m.to_string());
        }
    }
    Ok((mods, key))
}

/// Parses macOS `osascript` volume output `"65,false"` -> `(Some(65), Some(false))`.
pub fn parse_macos_volume_output(raw: &str) -> (Option<u8>, Option<bool>) {
    let trimmed = raw.trim();
    let Some((vol_str, muted_str)) = trimmed.split_once(',') else {
        return (None, None);
    };
    let vol = vol_str.trim().parse::<u8>().ok().map(|v| v.min(100));
    let muted = match muted_str.trim().to_ascii_lowercase().as_str() {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    };
    (vol, muted)
}

/// Parses Linux `wpctl get-volume` output `"Volume: 0.65 [MUTED]"` -> `(Some(65), Some(true))`.
pub fn parse_wpctl_volume_output(raw: &str) -> (Option<u8>, Option<bool>) {
    let trimmed = raw.trim();
    let muted = trimmed.contains("[MUTED]");
    let vol = trimmed
        .split_whitespace()
        .nth(1)
        .and_then(|v| v.parse::<f32>().ok())
        .map(|f| (f * 100.0).round().clamp(0.0, 100.0) as u8);
    (vol, vol.map(|_| muted))
}

/// Parses macOS `pmset -g batt` output -> `(Some(87), Some(true))`.
pub fn parse_pmset_battery(raw: &str) -> (Option<u8>, Option<bool>) {
    for line in raw.lines() {
        if let Some(pct_pos) = line.find('%') {
            let prefix = &line[..pct_pos];
            let digits: String = prefix
                .chars()
                .rev()
                .take_while(|c| c.is_ascii_digit())
                .collect::<String>()
                .chars()
                .rev()
                .collect();
            if let Ok(pct) = digits.parse::<u8>() {
                let lower = line.to_ascii_lowercase();
                let charging = lower.contains("charging") && !lower.contains("discharging");
                return (Some(pct.min(100)), Some(charging));
            }
        }
    }
    (None, None)
}

/// Parses pipe-separated now-playing line `"Spotify|playing|Artist|Track"`.
pub fn parse_now_playing_line(raw: &str) -> Option<NowPlayingDto> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut parts = trimmed.splitn(4, '|');
    let app = parts.next()?.trim().to_string();
    let state = parts.next()?.trim().to_ascii_lowercase();
    let artist = parts.next().unwrap_or("").trim().to_string();
    let title = parts.next().unwrap_or("").trim().to_string();
    if title.is_empty() && artist.is_empty() {
        return None;
    }
    Some(NowPlayingDto {
        app,
        title,
        artist,
        playing: state == "playing",
    })
}

fn paste_text(content: &str) -> Result<String, PanelError> {
    let mut clipboard = arboard::Clipboard::new()
        .map_err(|e| PanelError::Internal(format!("Clipboard unavailable: {e}")))?;
    clipboard
        .set_text(content.to_string())
        .map_err(|e| PanelError::Internal(format!("Failed to write clipboard: {e}")))?;

    #[cfg(target_os = "macos")]
    {
        let _ = Command::new("osascript")
            .args([
                "-e",
                "tell application \"System Events\" to keystroke \"v\" using command down",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = Command::new("xdotool")
            .args(["key", "ctrl+v"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    Ok(format!("Copied & pasted {} chars", content.chars().count()))
}

// ---------------------------------------------------------------------------
// macOS backend
// ---------------------------------------------------------------------------

#[cfg(target_os = "macos")]
fn probe_audio() -> (Option<u8>, Option<bool>) {
    let Ok(out) = Command::new("osascript")
        .args([
            "-e",
            "set s to get volume settings\nreturn ((output volume of s) as string) & \",\" & ((output muted of s) as string)",
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    else {
        return (None, None);
    };
    if !out.status.success() {
        return (None, None);
    }
    parse_macos_volume_output(&String::from_utf8_lossy(&out.stdout))
}

#[cfg(target_os = "macos")]
fn probe_battery() -> (Option<u8>, Option<bool>) {
    let Ok(out) = Command::new("pmset")
        .args(["-g", "batt"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    else {
        return (None, None);
    };
    if !out.status.success() {
        return (None, None);
    }
    parse_pmset_battery(&String::from_utf8_lossy(&out.stdout))
}

#[cfg(target_os = "macos")]
fn probe_now_playing() -> Option<NowPlayingDto> {
    let script = r#"
if application "Spotify" is running then
    tell application "Spotify"
        set st to player state as string
        if st is "playing" or st is "paused" then
            return "Spotify|" & st & "|" & (artist of current track as string) & "|" & (name of current track as string)
        end if
    end tell
end if
if application "Music" is running then
    tell application "Music"
        set st to player state as string
        if st is "playing" or st is "paused" then
            return "Music|" & st & "|" & (artist of current track as string) & "|" & (name of current track as string)
        end if
    end tell
end if
return ""
"#;
    let out = Command::new("osascript")
        .args(["-e", script])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    parse_now_playing_line(&String::from_utf8_lossy(&out.stdout))
}

#[cfg(target_os = "macos")]
fn set_volume(pct: u8) -> Result<String, PanelError> {
    let script = format!("set volume output volume {pct}");
    run_osascript(&script)?;
    Ok(format!("Volume set to {pct}%"))
}

#[cfg(target_os = "macos")]
fn adjust_volume(delta: i32) -> Result<String, PanelError> {
    let current = probe_audio().0.unwrap_or(50) as i32;
    let next = (current + delta).clamp(0, 100) as u8;
    set_volume(next)
}

#[cfg(target_os = "macos")]
fn toggle_mute() -> Result<String, PanelError> {
    run_osascript("set volume output muted (not (output muted of (get volume settings)))")?;
    Ok("Toggled mute".to_string())
}

#[cfg(target_os = "macos")]
fn adjust_brightness(up: bool) -> Result<String, PanelError> {
    let key_code = if up { 144 } else { 145 };
    run_osascript(&format!(
        "tell application \"System Events\" to key code {key_code}"
    ))?;
    Ok(if up { "Brightness up" } else { "Brightness down" }.to_string())
}

#[cfg(target_os = "macos")]
fn media_command(action: &str) -> Result<String, PanelError> {
    let (spotify_cmd, music_cmd) = match action {
        "playpause" => ("playpause", "playpause"),
        "next" => ("next track", "next track"),
        "previous" => ("previous track", "previous track"),
        _ => return Err(PanelError::BadRequest(format!("Unknown media action '{action}'"))),
    };
    let script = format!(
        r#"
if application "Spotify" is running then
    tell application "Spotify" to {spotify_cmd}
    return "Spotify"
else if application "Music" is running then
    tell application "Music" to {music_cmd}
    return "Music"
else
    return "none"
end if
"#
    );
    let out = run_osascript_output(&script)?;
    if out.trim() == "none" {
        Ok("No supported media player running (Spotify/Music)".to_string())
    } else {
        Ok(format!("Media {action} ({})", out.trim()))
    }
}

#[cfg(target_os = "macos")]
fn lock_screen() -> Result<String, PanelError> {
    // Ctrl+Cmd+Q locks the screen immediately on macOS.
    let status = Command::new("osascript")
        .args([
            "-e",
            "tell application \"System Events\" to keystroke \"q\" using {control down, command down}",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    if matches!(status, Ok(s) if s.success()) {
        return Ok("Screen locked".to_string());
    }
    sleep_display()
}

#[cfg(target_os = "macos")]
fn sleep_display() -> Result<String, PanelError> {
    Command::new("pmset")
        .arg("displaysleepnow")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| PanelError::Internal(format!("Failed to sleep display: {e}")))?;
    Ok("Display sleeping".to_string())
}

#[cfg(target_os = "macos")]
fn toggle_dnd() -> Result<String, PanelError> {
    let status = Command::new("shortcuts")
        .args(["run", "Toggle Focus"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    match status {
        Ok(s) if s.success() => Ok("Toggled Focus / Do Not Disturb".to_string()),
        _ => Err(PanelError::Unavailable(
            "Create a macOS Shortcut named 'Toggle Focus' to toggle Do Not Disturb".to_string(),
        )),
    }
}

#[cfg(target_os = "macos")]
fn send_keystroke(combo: &str) -> Result<String, PanelError> {
    let (mods, key) = parse_keystroke(combo)?;
    let mod_clauses: Vec<&str> = mods
        .iter()
        .map(|m| match m.as_str() {
            "cmd" => "command down",
            "ctrl" => "control down",
            "alt" => "option down",
            "shift" => "shift down",
            _ => "",
        })
        .filter(|s| !s.is_empty())
        .collect();

    let script = if let Some(code) = macos_special_key_code(&key) {
        if mod_clauses.is_empty() {
            format!("tell application \"System Events\" to key code {code}")
        } else {
            format!(
                "tell application \"System Events\" to key code {code} using {{{}}}",
                mod_clauses.join(", ")
            )
        }
    } else if key.len() == 1 {
        if mod_clauses.is_empty() {
            format!("tell application \"System Events\" to keystroke \"{key}\"")
        } else {
            format!(
                "tell application \"System Events\" to keystroke \"{key}\" using {{{}}}",
                mod_clauses.join(", ")
            )
        }
    } else {
        return Err(PanelError::BadRequest(format!(
            "Unsupported key '{key}' for keystroke"
        )));
    };
    run_osascript(&script)?;
    Ok(format!("Sent keystroke {combo}"))
}

#[cfg(target_os = "macos")]
fn macos_special_key_code(key: &str) -> Option<u16> {
    match key {
        "return" | "enter" => Some(36),
        "tab" => Some(48),
        "space" => Some(49),
        "escape" | "esc" => Some(53),
        "delete" | "backspace" => Some(51),
        "left" => Some(123),
        "right" => Some(124),
        "down" => Some(125),
        "up" => Some(126),
        "f1" => Some(122),
        "f2" => Some(120),
        "f3" => Some(99),
        "f4" => Some(118),
        "f5" => Some(96),
        "f6" => Some(97),
        "f7" => Some(98),
        "f8" => Some(100),
        "f9" => Some(101),
        "f10" => Some(109),
        "f11" => Some(103),
        "f12" => Some(111),
        _ => None,
    }
}

#[cfg(target_os = "macos")]
fn run_osascript(script: &str) -> Result<(), PanelError> {
    let _ = run_osascript_output(script)?;
    Ok(())
}

#[cfg(target_os = "macos")]
fn run_osascript_output(script: &str) -> Result<String, PanelError> {
    let out = Command::new("osascript")
        .args(["-e", script])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| PanelError::Internal(format!("osascript failed: {e}")))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(PanelError::Internal(format!("osascript error: {err}")));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

// ---------------------------------------------------------------------------
// Linux backend
// ---------------------------------------------------------------------------

#[cfg(not(target_os = "macos"))]
fn probe_audio() -> (Option<u8>, Option<bool>) {
    if let Ok(out) = Command::new("wpctl")
        .args(["get-volume", "@DEFAULT_AUDIO_SINK@"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        && out.status.success()
    {
        return parse_wpctl_volume_output(&String::from_utf8_lossy(&out.stdout));
    }
    (None, None)
}

#[cfg(not(target_os = "macos"))]
fn probe_battery() -> (Option<u8>, Option<bool>) {
    let Ok(entries) = std::fs::read_dir("/sys/class/power_supply") else {
        return (None, None);
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with("BAT") {
            continue;
        }
        let dir = entry.path();
        let cap = std::fs::read_to_string(dir.join("capacity"))
            .ok()
            .and_then(|s| s.trim().parse::<u8>().ok())
            .map(|v| v.min(100));
        let charging = std::fs::read_to_string(dir.join("status"))
            .ok()
            .map(|s| s.trim().eq_ignore_ascii_case("charging"));
        if cap.is_some() {
            return (cap, charging);
        }
    }
    (None, None)
}

#[cfg(not(target_os = "macos"))]
fn probe_now_playing() -> Option<NowPlayingDto> {
    let out = Command::new("playerctl")
        .args([
            "metadata",
            "--format",
            "{{playerName}}|{{lc(status)}}|{{artist}}|{{title}}",
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    parse_now_playing_line(&String::from_utf8_lossy(&out.stdout))
}

#[cfg(not(target_os = "macos"))]
fn set_volume(pct: u8) -> Result<String, PanelError> {
    let arg = format!("{pct}%");
    if run_ok("wpctl", &["set-volume", "@DEFAULT_AUDIO_SINK@", &arg])
        || run_ok("pactl", &["set-sink-volume", "@DEFAULT_SINK@", &arg])
    {
        return Ok(format!("Volume set to {pct}%"));
    }
    Err(PanelError::Unavailable(
        "Neither wpctl nor pactl available".to_string(),
    ))
}

#[cfg(not(target_os = "macos"))]
fn adjust_volume(delta: i32) -> Result<String, PanelError> {
    let abs = delta.unsigned_abs();
    let wp_arg = if delta >= 0 {
        format!("{abs}%+")
    } else {
        format!("{abs}%-")
    };
    let pa_arg = if delta >= 0 {
        format!("+{abs}%")
    } else {
        format!("-{abs}%")
    };
    if run_ok("wpctl", &["set-volume", "-l", "1.0", "@DEFAULT_AUDIO_SINK@", &wp_arg])
        || run_ok("pactl", &["set-sink-volume", "@DEFAULT_SINK@", &pa_arg])
    {
        return Ok(format!("Adjusted volume by {delta:+}"));
    }
    Err(PanelError::Unavailable(
        "Neither wpctl nor pactl available".to_string(),
    ))
}

#[cfg(not(target_os = "macos"))]
fn toggle_mute() -> Result<String, PanelError> {
    if run_ok("wpctl", &["set-mute", "@DEFAULT_AUDIO_SINK@", "toggle"])
        || run_ok("pactl", &["set-sink-mute", "@DEFAULT_SINK@", "toggle"])
    {
        return Ok("Toggled mute".to_string());
    }
    Err(PanelError::Unavailable(
        "Neither wpctl nor pactl available".to_string(),
    ))
}

#[cfg(not(target_os = "macos"))]
fn adjust_brightness(up: bool) -> Result<String, PanelError> {
    let arg = if up { "10%+" } else { "10%-" };
    if run_ok("brightnessctl", &["set", arg]) {
        return Ok(if up { "Brightness up" } else { "Brightness down" }.to_string());
    }
    Err(PanelError::Unavailable(
        "brightnessctl not available".to_string(),
    ))
}

#[cfg(not(target_os = "macos"))]
fn media_command(action: &str) -> Result<String, PanelError> {
    let arg = match action {
        "playpause" => "play-pause",
        "next" => "next",
        "previous" => "previous",
        _ => return Err(PanelError::BadRequest(format!("Unknown media action '{action}'"))),
    };
    if run_ok("playerctl", &[arg]) {
        return Ok(format!("Media {arg}"));
    }
    Err(PanelError::Unavailable("playerctl not available".to_string()))
}

#[cfg(not(target_os = "macos"))]
fn lock_screen() -> Result<String, PanelError> {
    if run_ok("loginctl", &["lock-session"]) {
        return Ok("Screen locked".to_string());
    }
    Err(PanelError::Unavailable("loginctl lock-session failed".to_string()))
}

#[cfg(not(target_os = "macos"))]
fn sleep_display() -> Result<String, PanelError> {
    if run_ok("hyprctl", &["dispatch", "dpms", "off"])
        || run_ok("xset", &["dpms", "force", "off"])
    {
        return Ok("Display sleeping".to_string());
    }
    Err(PanelError::Unavailable(
        "No display sleep tool available (hyprctl/xset)".to_string(),
    ))
}

#[cfg(not(target_os = "macos"))]
fn toggle_dnd() -> Result<String, PanelError> {
    if run_ok("dunstctl", &["set-paused", "toggle"])
        || run_ok("makoctl", &["mode", "-t", "do-not-disturb"])
    {
        return Ok("Toggled Do Not Disturb".to_string());
    }
    Err(PanelError::Unavailable(
        "No notification daemon control available (dunstctl/makoctl)".to_string(),
    ))
}

#[cfg(not(target_os = "macos"))]
fn send_keystroke(combo: &str) -> Result<String, PanelError> {
    let (mods, key) = parse_keystroke(combo)?;
    let mapped_mods: Vec<&str> = mods
        .iter()
        .map(|m| match m.as_str() {
            "cmd" => "super",
            other => other,
        })
        .collect();
    let mut parts = mapped_mods;
    parts.push(&key);
    let xdo_combo = parts.join("+");
    if run_ok("xdotool", &["key", &xdo_combo]) {
        return Ok(format!("Sent keystroke {combo}"));
    }
    Err(PanelError::Unavailable(
        "xdotool not available for keystroke".to_string(),
    ))
}

#[cfg(not(target_os = "macos"))]
fn run_ok(bin: &str, args: &[&str]) -> bool {
    matches!(
        Command::new(bin)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status(),
        Ok(s) if s.success()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_macos_volume_handles_valid_and_invalid() {
        assert_eq!(parse_macos_volume_output("65,false\n"), (Some(65), Some(false)));
        assert_eq!(parse_macos_volume_output("0,true"), (Some(0), Some(true)));
        assert_eq!(parse_macos_volume_output("garbage"), (None, None));
    }

    #[test]
    fn parse_wpctl_volume_handles_muted_and_unmuted() {
        assert_eq!(parse_wpctl_volume_output("Volume: 0.72\n"), (Some(72), Some(false)));
        assert_eq!(
            parse_wpctl_volume_output("Volume: 0.40 [MUTED]\n"),
            (Some(40), Some(true))
        );
    }

    #[test]
    fn parse_pmset_battery_reads_percent_and_charging() {
        let charging = "Now drawing from 'AC Power'\n -InternalBattery-0 (id=1)\t84%; charging; 0:42 remaining";
        assert_eq!(parse_pmset_battery(charging), (Some(84), Some(true)));
        let discharging = "Now drawing from 'Battery Power'\n -InternalBattery-0 (id=1)\t61%; discharging; 5:10 remaining";
        assert_eq!(parse_pmset_battery(discharging), (Some(61), Some(false)));
    }

    #[test]
    fn parse_now_playing_splits_fields() {
        let dto = parse_now_playing_line("Spotify|playing|Daft Punk|Voyager\n").unwrap();
        assert_eq!(dto.app, "Spotify");
        assert!(dto.playing);
        assert_eq!(dto.artist, "Daft Punk");
        assert_eq!(dto.title, "Voyager");
        assert!(parse_now_playing_line("").is_none());
    }

    #[test]
    fn parse_keystroke_validates_modifiers_and_key() {
        let (mods, key) = parse_keystroke("Cmd + Shift + 4").unwrap();
        assert_eq!(mods, vec!["cmd", "shift"]);
        assert_eq!(key, "4");
        assert!(parse_keystroke("bogus+k").is_err());
        assert!(parse_keystroke("cmd+;rm -rf").is_err());
    }
}
