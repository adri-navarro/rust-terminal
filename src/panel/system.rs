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
fn probe_osascript_audio() -> (Option<u8>, Option<bool>) {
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
fn probe_audio() -> (Option<u8>, Option<bool>) {
    let (vol, muted) = probe_osascript_audio();
    if vol.is_some() {
        return (vol, muted);
    }
    if let Some((pct, _max)) = ddc_read_volume() {
        return (Some(pct), Some(pct == 0));
    }
    (None, None)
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
const NX_KEYTYPE_SOUND_UP: i32 = 0;
#[cfg(target_os = "macos")]
const NX_KEYTYPE_SOUND_DOWN: i32 = 1;
#[cfg(target_os = "macos")]
const NX_KEYTYPE_MUTE: i32 = 7;
#[cfg(target_os = "macos")]
const NX_KEYTYPE_PLAY: i32 = 16;
#[cfg(target_os = "macos")]
const NX_KEYTYPE_NEXT: i32 = 17;
#[cfg(target_os = "macos")]
const NX_KEYTYPE_PREVIOUS: i32 = 18;

#[cfg(target_os = "macos")]
fn post_macos_media_key(key_type: i32) -> Result<(), PanelError> {
    use std::ffi::{CStr, c_char, c_void};
    use std::ptr::null_mut;

    #[repr(C)]
    #[derive(Copy, Clone)]
    struct NSPoint {
        x: f64,
        y: f64,
    }

    #[link(name = "objc")]
    unsafe extern "C" {
        fn objc_getClass(name: *const c_char) -> *mut c_void;
        fn sel_registerName(name: *const c_char) -> *mut c_void;
        fn objc_msgSend();
        fn objc_autoreleasePoolPush() -> *mut c_void;
        fn objc_autoreleasePoolPop(pool: *mut c_void);
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGEventPost(tap: u32, event: *mut c_void);
    }

    #[link(name = "AppKit", kind = "framework")]
    unsafe extern "C" {}

    type OtherEventFn = unsafe extern "C" fn(
        *mut c_void, // Class (NSEvent)
        *mut c_void, // SEL
        usize,       // NSEventType (NSEventTypeSystemDefined = 14)
        NSPoint,     // location
        usize,       // NSEventModifierFlags
        f64,         // timestamp
        isize,       // windowNumber
        *mut c_void, // context (nil)
        i16,         // subtype (NX_SUBTYPE_AUX_CONTROL_BUTTONS = 8)
        isize,       // data1
        isize,       // data2
    ) -> *mut c_void;

    type CgEventFn = unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void;

    const K_CG_HID_EVENT_TAP: u32 = 0;
    const NS_EVENT_TYPE_SYSTEM_DEFINED: usize = 14;
    const NX_SUBTYPE_AUX_CONTROL_BUTTONS: i16 = 8;

    unsafe {
        let pool = objc_autoreleasePoolPush();
        let cls = objc_getClass(c"NSEvent".as_ptr());
        if cls.is_null() {
            objc_autoreleasePoolPop(pool);
            return Err(PanelError::Internal("AppKit NSEvent class unavailable".into()));
        }

        let sel_other = sel_registerName(
            CStr::from_bytes_with_nul_unchecked(
                b"otherEventWithType:location:modifierFlags:timestamp:windowNumber:context:subtype:data1:data2:\0",
            )
            .as_ptr(),
        );
        let sel_cg = sel_registerName(c"CGEvent".as_ptr());

        let msg_other: OtherEventFn = std::mem::transmute(objc_msgSend as *const ());
        let msg_cg: CgEventFn = std::mem::transmute(objc_msgSend as *const ());

        let mut posted_any = false;
        for (state, flags) in [(0x0a_isize, 0x0a00_usize), (0x0b_isize, 0x0b00_usize)] {
            let data1 = ((key_type as isize) << 16) | (state << 8);
            let ns_event = msg_other(
                cls,
                sel_other,
                NS_EVENT_TYPE_SYSTEM_DEFINED,
                NSPoint { x: 0.0, y: 0.0 },
                flags,
                0.0,
                0,
                null_mut(),
                NX_SUBTYPE_AUX_CONTROL_BUTTONS,
                data1,
                -1,
            );
            if !ns_event.is_null() {
                let cg_event = msg_cg(ns_event, sel_cg);
                if !cg_event.is_null() {
                    CGEventPost(K_CG_HID_EVENT_TAP, cg_event);
                    posted_any = true;
                }
            }
            if state == 0x0a {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }

        objc_autoreleasePoolPop(pool);

        if posted_any {
            Ok(())
        } else {
            Err(PanelError::Internal(
                "Failed to construct macOS media key CGEvent".into(),
            ))
        }
    }
}

#[cfg(target_os = "macos")]
static DDC_PRE_MUTE_VOLUME: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(30);

#[cfg(target_os = "macos")]
mod macos_ddc {
    use std::ffi::c_void;
    use std::ptr::null_mut;
    use std::sync::OnceLock;
    use std::time::Duration;

    const DDC_I2C_ADDR: u32 = 0x37;
    const DDC_DATA_ADDR: u32 = 0x51;
    const VCP_AUDIO_VOLUME: u8 = 0x62;

    type CreateFn = unsafe extern "C" fn(*const c_void) -> *mut c_void;
    type WriteI2cFn = unsafe extern "C" fn(*mut c_void, u32, u32, *const u8, u32) -> i32;
    type ReadI2cFn = unsafe extern "C" fn(*mut c_void, u32, u32, *mut u8, u32) -> i32;

    struct AvFns {
        create: CreateFn,
        write_i2c: WriteI2cFn,
        read_i2c: ReadI2cFn,
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRelease(cf: *mut c_void);
    }

    fn load_av_fns() -> Option<&'static AvFns> {
        static FNS: OnceLock<Option<AvFns>> = OnceLock::new();
        FNS.get_or_init(|| unsafe {
            let handle = libc::dlopen(
                c"/System/Library/Frameworks/IOKit.framework/IOKit".as_ptr(),
                libc::RTLD_LAZY,
            );
            if handle.is_null() {
                return None;
            }
            let create = libc::dlsym(handle, c"IOAVServiceCreate".as_ptr());
            let write_i2c = libc::dlsym(handle, c"IOAVServiceWriteI2C".as_ptr());
            let read_i2c = libc::dlsym(handle, c"IOAVServiceReadI2C".as_ptr());
            if create.is_null() || write_i2c.is_null() || read_i2c.is_null() {
                return None;
            }
            Some(AvFns {
                create: std::mem::transmute(create),
                write_i2c: std::mem::transmute(write_i2c),
                read_i2c: std::mem::transmute(read_i2c),
            })
        })
        .as_ref()
    }

    /// Reads DDC/CI VCP 0x62 (Audio Speaker Volume) from the external display.
    /// Returns `(percent 0..=100, raw_max)`.
    pub fn read_volume() -> Option<(u8, u16)> {
        let fns = load_av_fns()?;
        unsafe {
            let av = (fns.create)(null_mut());
            if av.is_null() {
                return None;
            }
            let checksum = 0x6Eu8 ^ 0x51 ^ 0x82 ^ 0x01 ^ VCP_AUDIO_VOLUME;
            let pkt = [0x82u8, 0x01, VCP_AUDIO_VOLUME, checksum];
            let mut result = None;
            if (fns.write_i2c)(av, DDC_I2C_ADDR, DDC_DATA_ADDR, pkt.as_ptr(), pkt.len() as u32) == 0
            {
                std::thread::sleep(Duration::from_millis(40));
                let mut buf = [0u8; 12];
                if (fns.read_i2c)(av, DDC_I2C_ADDR, 0x00, buf.as_mut_ptr(), buf.len() as u32) == 0
                    && buf[0] == 0x6E
                    && buf[2] == 0x02
                    && buf[3] == 0x00
                    && buf[4] == VCP_AUDIO_VOLUME
                {
                    let max = ((buf[6] as u16) << 8) | (buf[7] as u16);
                    let cur = ((buf[8] as u16) << 8) | (buf[9] as u16);
                    if max > 0 {
                        let pct = (((cur as u32) * 100 + (max as u32) / 2) / (max as u32))
                            .min(100) as u8;
                        result = Some((pct, max));
                    }
                }
            }
            CFRelease(av);
            result
        }
    }

    /// Sets DDC/CI VCP 0x62 (Audio Speaker Volume) on the external display.
    pub fn set_volume(pct: u8, max: u16) -> bool {
        let Some(fns) = load_av_fns() else {
            return false;
        };
        let raw_val = (((pct.min(100) as u32) * (max.max(1) as u32) + 50) / 100) as u16;
        let hi = (raw_val >> 8) as u8;
        let lo = (raw_val & 0xFF) as u8;
        let checksum = 0x6Eu8 ^ 0x51 ^ 0x84 ^ 0x03 ^ VCP_AUDIO_VOLUME ^ hi ^ lo;
        let pkt = [0x84u8, 0x03, VCP_AUDIO_VOLUME, hi, lo, checksum];

        unsafe {
            let av = (fns.create)(null_mut());
            if av.is_null() {
                return false;
            }
            let mut ok = false;
            for attempt in 0..2 {
                if (fns.write_i2c)(av, DDC_I2C_ADDR, DDC_DATA_ADDR, pkt.as_ptr(), pkt.len() as u32)
                    == 0
                {
                    ok = true;
                }
                if attempt == 0 {
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
            CFRelease(av);
            ok
        }
    }
}

#[cfg(target_os = "macos")]
fn ddc_read_volume() -> Option<(u8, u16)> {
    macos_ddc::read_volume()
}

#[cfg(target_os = "macos")]
fn send_mediaremote_command(cmd: u32) -> bool {
    use std::ffi::c_void;
    use std::ptr::null;
    use std::sync::OnceLock;

    type SendCmdFn = unsafe extern "C" fn(u32, *const c_void) -> u8;

    static SEND_FN: OnceLock<Option<SendCmdFn>> = OnceLock::new();
    let Some(send_fn) = SEND_FN
        .get_or_init(|| unsafe {
            let handle = libc::dlopen(
                c"/System/Library/PrivateFrameworks/MediaRemote.framework/MediaRemote".as_ptr(),
                libc::RTLD_LAZY,
            );
            if handle.is_null() {
                return None;
            }
            let sym = libc::dlsym(handle, c"MRMediaRemoteSendCommand".as_ptr());
            if sym.is_null() {
                return None;
            }
            Some(std::mem::transmute::<*mut c_void, SendCmdFn>(sym))
        })
        .as_ref()
    else {
        return false;
    };

    unsafe { send_fn(cmd, null()) != 0 }
}

#[cfg(target_os = "macos")]
fn set_volume(pct: u8) -> Result<String, PanelError> {
    if probe_osascript_audio().0.is_some() {
        let script = format!("set volume output volume {pct}");
        run_osascript(&script)?;
        return Ok(format!("Volume set to {pct}%"));
    }
    let max = ddc_read_volume().map(|(_, m)| m).unwrap_or(100);
    if macos_ddc::set_volume(pct, max) {
        if pct > 0 {
            DDC_PRE_MUTE_VOLUME.store(pct, std::sync::atomic::Ordering::Relaxed);
        }
        return Ok(format!("Volume set to {pct}%"));
    }
    Err(PanelError::Unavailable(
        "Active audio output does not support absolute volume".to_string(),
    ))
}

#[cfg(target_os = "macos")]
fn adjust_volume(delta: i32) -> Result<String, PanelError> {
    if let Some(current) = probe_osascript_audio().0 {
        let next = (current as i32 + delta).clamp(0, 100) as u8;
        let script = format!("set volume output volume {next}");
        run_osascript(&script)?;
        return Ok(format!("Volume set to {next}%"));
    }
    if let Some((current, max)) = ddc_read_volume() {
        let next = (current as i32 + delta).clamp(0, 100) as u8;
        if macos_ddc::set_volume(next, max) {
            if next > 0 {
                DDC_PRE_MUTE_VOLUME.store(next, std::sync::atomic::Ordering::Relaxed);
            }
            return Ok(format!("Volume set to {next}%"));
        }
    }
    let key = if delta >= 0 {
        NX_KEYTYPE_SOUND_UP
    } else {
        NX_KEYTYPE_SOUND_DOWN
    };
    let steps = if delta.abs() <= 10 {
        1
    } else {
        (delta.abs() / 6).clamp(1, 8)
    };
    for i in 0..steps {
        post_macos_media_key(key)?;
        if i + 1 < steps {
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
    }
    Ok(if delta >= 0 {
        "Volume up"
    } else {
        "Volume down"
    }
    .to_string())
}

#[cfg(target_os = "macos")]
fn toggle_mute() -> Result<String, PanelError> {
    if let Some(currently_muted) = probe_osascript_audio().1 {
        let next = if currently_muted { "false" } else { "true" };
        run_osascript(&format!("set volume output muted {next}"))?;
        return Ok(if currently_muted { "Unmuted" } else { "Muted" }.to_string());
    }
    if let Some((current, max)) = ddc_read_volume() {
        if current > 0 {
            DDC_PRE_MUTE_VOLUME.store(current, std::sync::atomic::Ordering::Relaxed);
            if macos_ddc::set_volume(0, max) {
                return Ok("Muted".to_string());
            }
        } else {
            let restore = DDC_PRE_MUTE_VOLUME
                .load(std::sync::atomic::Ordering::Relaxed)
                .max(10);
            if macos_ddc::set_volume(restore, max) {
                return Ok(format!("Unmuted ({restore}%)"));
            }
        }
    }
    post_macos_media_key(NX_KEYTYPE_MUTE)?;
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
    const K_MR_TOGGLE_PLAY_PAUSE: u32 = 2;
    const K_MR_NEXT_TRACK: u32 = 4;
    const K_MR_PREVIOUS_TRACK: u32 = 5;

    let (mr_cmd, nx_key) = match action {
        "playpause" => (K_MR_TOGGLE_PLAY_PAUSE, NX_KEYTYPE_PLAY),
        "next" => (K_MR_NEXT_TRACK, NX_KEYTYPE_NEXT),
        "previous" => (K_MR_PREVIOUS_TRACK, NX_KEYTYPE_PREVIOUS),
        _ => {
            return Err(PanelError::BadRequest(format!(
                "Unknown media action '{action}'"
            )));
        }
    };
    if send_mediaremote_command(mr_cmd) {
        return Ok(format!("Media {action}"));
    }
    post_macos_media_key(nx_key)?;
    Ok(format!("Media {action}"))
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
