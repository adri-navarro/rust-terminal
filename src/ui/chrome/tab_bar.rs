//! Top tab bar, utility buttons, macOS title-bar chrome, and hit zones.

use crate::agents::AgentFilter;
use crate::config::{Config, Theme};
use crate::git::{GitFilter, GitSort};
use crate::monitor::ProcessSort;
use crate::ui::canvas::{Canvas, Rect};
use crate::ui::chrome::agents_sidebar::AgentContextAction;
use crate::ui::font::{FontEngine, FontStyle, icon};
use crate::ui::renderer::{SettingsFontTarget, SettingsShortcutTarget, TabSummary};
use crate::usage::TimeRange;

pub const TAB_BAR_H: usize = 44;
pub const STATUS_BAR_H: usize = 26;

// macOS unified title bar: physical-pixel left inset for the native traffic lights and the height
// of the strip reserved at the top when the tab bar is hidden. Both stay 0 on other platforms.
static TAB_BAR_LEFT_INSET: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static TITLEBAR_STRIP_H: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

#[cfg(target_os = "macos")]
pub fn set_mac_chrome(left_inset: usize, strip_h: usize) {
    use std::sync::atomic::Ordering::Relaxed;
    TAB_BAR_LEFT_INSET.store(left_inset, Relaxed);
    TITLEBAR_STRIP_H.store(strip_h, Relaxed);
}

#[cfg(target_os = "macos")]
pub fn mac_titlebar_strip() -> usize {
    TITLEBAR_STRIP_H.load(std::sync::atomic::Ordering::Relaxed)
}

pub fn tab_bar_left_inset() -> usize {
    TAB_BAR_LEFT_INSET.load(std::sync::atomic::Ordering::Relaxed)
}

/// Tab bar height when shown: at least the macOS title bar zone (strip is 0 elsewhere)
pub(crate) fn top_reserved_shown() -> usize {
    TAB_BAR_H.max(TITLEBAR_STRIP_H.load(std::sync::atomic::Ordering::Relaxed))
}

/// Height of the top area that content must start below: the tab bar, or the macOS title bar strip
/// when the tab bar is hidden (0 on other platforms).
pub fn top_reserved(cfg: &Config) -> usize {
    if cfg.show_tab_bar {
        top_reserved_shown()
    } else {
        TITLEBAR_STRIP_H.load(std::sync::atomic::Ordering::Relaxed)
    }
}


#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UtilButton {
    AgentsSidebar,
    Git,
    Commands,
    Docker,
    Monitor,
    Usage,
    Settings,
}

impl UtilButton {
    fn icon(self) -> Option<char> {
        match self {
            UtilButton::AgentsSidebar => None,
            UtilButton::Git => None,
            UtilButton::Commands => Some(icon::COMMANDS),
            UtilButton::Docker => Some(icon::DOCKER),
            UtilButton::Monitor => Some(icon::MONITOR),
            UtilButton::Usage => Some(icon::USAGE),
            UtilButton::Settings => Some(icon::SETTINGS),
        }
    }

    fn name(self) -> &'static str {
        match self {
            UtilButton::AgentsSidebar => "Agents Sidebar",
            UtilButton::Git => "Git Projects",
            UtilButton::Commands => "Commands",
            UtilButton::Docker => "Docker",
            UtilButton::Monitor => "Monitor",
            UtilButton::Usage => "Usage",
            UtilButton::Settings => "Settings",
        }
    }
}

const UTIL_BTN_W: i32 = 36;
const UTIL_ICON_PX: f32 = 18.0;

/// Text of the count badge on a utility button: the number, or "9+" above nine.
pub fn badge_label(n: usize) -> String {
    if n > 9 { "9+".to_string() } else { n.to_string() }
}

fn draw_count_badge(canvas: &mut Canvas<'_>, font: &mut FontEngine, theme: &Theme, btn: &Rect, n: usize) {
    let label = badge_label(n);
    let sz = 11.0f32;
    let tw = font.measure_text(&label, sz);
    let bh = 15;
    let bw = (tw + 8).max(bh);
    let bx = btn.x + btn.w - bw + 4;
    let by = btn.y - 3;
    canvas.fill_rounded_rect(bx, by, bw, bh, bh / 2, theme.success, 255);
    canvas.draw_text_clipped(
        font,
        &label,
        FontStyle::Bold,
        sz,
        bx + (bw - tw) / 2,
        by + bh - 4,
        bx + bw,
        theme.bg,
    );
}

#[derive(Debug, Clone)]
pub struct TabBarHitZones {
    pub tabs: Vec<(usize, Rect, Rect)>, // (tab_idx, tab_rect, close_rect)
    pub new_tab_btn: Option<Rect>,
    pub usage_btn: Option<Rect>,
    pub usage_range_btns: Vec<(TimeRange, Rect)>,
    pub usage_refresh_btn: Option<Rect>,
    pub monitor_btn: Option<Rect>,
    pub monitor_sort_btns: Vec<(ProcessSort, Rect)>,
    pub monitor_refresh_btn: Option<Rect>,
    pub monitor_proc_rows: Vec<(usize, Rect)>,
    pub commands_btn: Option<Rect>,
    pub cmd_add_btn: Option<Rect>,
    pub cmd_stop_all_btn: Option<Rect>,
    pub cmd_rows: Vec<CommandRowHitZone>,
    pub cmd_form_name_field: Option<Rect>,
    pub cmd_form_cmd_field: Option<Rect>,
    pub cmd_form_dir_field: Option<Rect>,
    pub cmd_form_primary_btn: Option<Rect>,
    pub cmd_form_secondary_btn: Option<Rect>,
    pub cmd_form_cancel_btn: Option<Rect>,
    pub cmd_log_area: Option<Rect>,
    pub settings_btn: Option<Rect>,
    pub settings_reset_all_btn: Option<Rect>,
    pub settings_font_btns: Vec<(SettingsFontTarget, Rect, Rect, Rect)>, // (target, row, minus, plus)
    pub settings_font_family_btns: Vec<(String, Rect)>,
    pub settings_theme_btns: Vec<(&'static str, Rect)>,
    pub settings_shortcut_btns: Vec<(SettingsShortcutTarget, Rect, Rect, Rect)>, // (target, row, change, reset)
    /// Per-row (top, bottom) spans in scroll-independent content coordinates (relative to body top at scroll 0).
    pub settings_row_spans: Vec<(i32, i32)>,
    pub settings_viewport_h: i32,
    pub settings_content_h: i32,
    pub docker_btn: Option<Rect>,
    pub docker_add_btn: Option<Rect>,
    pub docker_down_all_btn: Option<Rect>,
    pub docker_rows: Vec<DockerRowHitZone>,
    pub docker_form_field: Option<Rect>,
    pub docker_form_submit_btn: Option<Rect>,
    pub docker_form_cancel_btn: Option<Rect>,
    pub docker_log_area: Option<Rect>,
    pub docker_page_rows: usize,
    pub docker_container_rows: Vec<DockerContainerRowHitZone>,
    pub docker_containers_area: Option<Rect>,
    pub docker_dirs_area: Option<Rect>,
    pub docker_container_page_rows: usize,
    pub search_bar: Option<Rect>,
    pub search_prev_btn: Option<Rect>,
    pub search_next_btn: Option<Rect>,
    pub search_case_btn: Option<Rect>,
    pub search_close_btn: Option<Rect>,
    pub git_btn: Option<Rect>,
    pub git_dirs_btn: Option<Rect>,
    pub git_refresh_btn: Option<Rect>,
    pub git_fetch_all_btn: Option<Rect>,
    pub git_dir_form_field: Option<Rect>,
    pub git_dir_form_add_btn: Option<Rect>,
    pub git_dir_form_close_btn: Option<Rect>,
    pub git_dir_remove_btns: Vec<(usize, Rect)>,
    pub git_empty_add_dir_btn: Option<Rect>,
    pub git_filter_btns: Vec<(GitFilter, Rect)>,
    pub git_sort_btns: Vec<(GitSort, Rect)>,
    pub git_rows: Vec<(usize, Rect)>,
    pub git_list_area: Option<Rect>,
    pub git_open_tab_btn: Option<Rect>,
    pub git_init_btn: Option<Rect>,
    pub git_fetch_btn: Option<Rect>,
    pub git_pull_btn: Option<Rect>,
    pub git_open_gh_btn: Option<Rect>,
    pub git_ci_btn: Option<Rect>,
    pub git_pr_rows: Vec<(String, Rect)>,
    pub git_page_rows: usize,
    pub status_cwd_segments: Vec<(std::path::PathBuf, Rect)>,
    pub agents_sidebar_btn: Option<Rect>,
    pub agents_sidebar_area: Option<Rect>,
    pub agents_sidebar_resize_handle: Option<Rect>,
    pub agents_sidebar_close_btn: Option<Rect>,
    pub agents_filter_btns: Vec<(AgentFilter, Rect)>,
    pub agents_rows: Vec<(usize, Rect)>,
    pub agents_context_menu_rect: Option<Rect>,
    pub agents_context_menu_items: Vec<(AgentContextAction, bool, Rect)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]

pub struct CommandRowHitZone {
    pub index: usize,
    pub id: u64,
    pub row_rect: Rect,
    pub toggle_btn: Rect,
    pub edit_btn: Rect,
    pub delete_btn: Rect,
}

#[derive(Debug, Clone, Copy)]
pub struct DockerRowHitZone {
    pub index: usize,
    pub id: u64,
    pub row_rect: Rect,
    pub up_btn: Rect,
    pub rebuild_btn: Rect,
    pub down_btn: Rect,
    pub edit_btn: Rect,
    pub delete_btn: Rect,
}

#[derive(Debug, Clone, Copy)]
pub struct DockerContainerRowHitZone {
    pub index: usize,
    pub row_rect: Rect,
    /// None on containers that were not started by compose.
    pub rebuild_btn: Option<Rect>,
    pub stop_btn: Rect,
}

impl TabBarHitZones {
    pub fn empty() -> Self {
        Self {
            tabs: Vec::new(),
            new_tab_btn: None,
            usage_btn: None,
            usage_range_btns: Vec::new(),
            usage_refresh_btn: None,
            monitor_btn: None,
            monitor_sort_btns: Vec::new(),
            monitor_refresh_btn: None,
            monitor_proc_rows: Vec::new(),
            commands_btn: None,
            cmd_add_btn: None,
            cmd_stop_all_btn: None,
            cmd_rows: Vec::new(),
            cmd_form_cmd_field: None,
            cmd_form_name_field: None,
            cmd_form_dir_field: None,
            cmd_form_primary_btn: None,
            cmd_form_secondary_btn: None,
            cmd_form_cancel_btn: None,
            cmd_log_area: None,
            settings_btn: None,
            settings_reset_all_btn: None,
            settings_font_btns: Vec::new(),
            settings_font_family_btns: Vec::new(),
            settings_theme_btns: Vec::new(),
            settings_shortcut_btns: Vec::new(),
            settings_row_spans: Vec::new(),
            settings_viewport_h: 0,
            settings_content_h: 0,
            docker_btn: None,
            docker_add_btn: None,
            docker_down_all_btn: None,
            docker_rows: Vec::new(),
            docker_form_field: None,
            docker_form_submit_btn: None,
            docker_form_cancel_btn: None,
            docker_log_area: None,
            docker_page_rows: 8,
            docker_container_rows: Vec::new(),
            docker_containers_area: None,
            docker_dirs_area: None,
            docker_container_page_rows: 8,
            search_bar: None,
            search_prev_btn: None,
            search_next_btn: None,
            search_case_btn: None,
            search_close_btn: None,
            git_btn: None,
            git_dirs_btn: None,
            git_refresh_btn: None,
            git_fetch_all_btn: None,
            git_dir_form_field: None,
            git_dir_form_add_btn: None,
            git_dir_form_close_btn: None,
            git_dir_remove_btns: Vec::new(),
            git_empty_add_dir_btn: None,
            git_filter_btns: Vec::new(),
            git_sort_btns: Vec::new(),
            git_rows: Vec::new(),
            git_list_area: None,
            git_open_tab_btn: None,
            git_init_btn: None,
            git_fetch_btn: None,
            git_pull_btn: None,
            git_open_gh_btn: None,
            git_ci_btn: None,
            git_pr_rows: Vec::new(),
            git_page_rows: 8,
            status_cwd_segments: Vec::new(),
            agents_sidebar_btn: None,
            agents_sidebar_area: None,
            agents_sidebar_resize_handle: None,
            agents_sidebar_close_btn: None,
            agents_filter_btns: Vec::new(),
            agents_rows: Vec::new(),
            agents_context_menu_rect: None,
            agents_context_menu_items: Vec::new(),
        }
    }
}

pub(crate) fn render_util_tooltip(
    canvas: &mut Canvas<'_>,
    width: usize,
    cfg: &Config,
    theme: &Theme,
    font: &mut FontEngine,
    zones: &TabBarHitZones,
    which: UtilButton,
) {
    let (rect, shortcut) = match which {
        UtilButton::AgentsSidebar => (
            zones.agents_sidebar_btn,
            format!("{}+B", if cfg!(target_os = "macos") { "Cmd" } else { "Ctrl" }),
        ),
        UtilButton::Git => (zones.git_btn, cfg.git_shortcut().display()),
        UtilButton::Commands => (zones.commands_btn, cfg.commands_shortcut().display()),
        UtilButton::Docker => (zones.docker_btn, cfg.docker_shortcut().display()),
        UtilButton::Monitor => (zones.monitor_btn, cfg.monitor_shortcut().display()),
        UtilButton::Usage => (zones.usage_btn, cfg.usage_shortcut().display()),
        // Settings is not configurable: fixed Ctrl+, (Cmd+, on macOS) or F6
        UtilButton::Settings => (
            zones.settings_btn,
            format!("{}+,", if cfg!(target_os = "macos") { "Cmd" } else { "Ctrl" }),
        ),
    };
    let Some(rect) = rect else { return };
    let text = format!("{} \u{B7} {}", which.name(), shortcut);
    let sz = 12.5f32;
    let tw = font.measure_text(&text, sz) + 24;
    let th = 28i32;
    // Left-aligned for the left sidebar button, right-aligned for right-side icons
    let raw_x = if which == UtilButton::AgentsSidebar {
        rect.x
    } else {
        rect.x + rect.w - tw
    };
    let x = raw_x.clamp(6, (width as i32 - tw - 6).max(6));
    let y = top_reserved(cfg) as i32 + 4;

    canvas.draw_shadow(x, y, tw, th, 8);
    canvas.fill_rounded_rect(x, y, tw, th, 8, theme.surface_alt, 245);
    canvas.stroke_rounded_rect(x, y, tw, th, 8, theme.border, 190);
    canvas.draw_text_clipped(font, &text, FontStyle::Bold, sz, x + 12, y + 19, x + tw - 6, theme.fg);
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn render_tab_bar(
    canvas: &mut Canvas<'_>,
    width: usize,
    theme: &Theme,
    font: &mut FontEngine,
    tabs: &[TabSummary],
    active_tab: usize,
    usage_active: bool,
    monitor_active: bool,
    commands_active: bool,
    settings_active: bool,
    docker_active: bool,
    git_active: bool,
    active_commands_count: usize,
    docker_running: Option<usize>,
    git_dirty_count: usize,
    agents_sidebar_open: bool,
    agents_waiting_count: usize,
    renaming_tab: Option<(usize, &str, usize, bool)>,
) -> TabBarHitZones {
    let mut zones = TabBarHitZones::empty();
    let h = top_reserved_shown() as i32;
    // Vertical offset that centres the fixed-height content in a taller (macOS) bar
    let dy = (h - TAB_BAR_H as i32) / 2;
    canvas.fill_rect(0, 0, width as i32, h, theme.surface);
    canvas.fill_rect(0, h - 1, width as i32, 1, theme.border);

    let ui_size = 16.5f32;
    let baseline = 28 + dy;

    // Icon-only utility buttons, laid out right to left from the top-right corner:
    // Settings, Usage, Monitor, Docker, Commands.
    let right_margin = 10;
    let mut next_right = (width as i32) - right_margin;
    let mut cmd_x = next_right;
    let buttons = [
        (UtilButton::Settings, settings_active, theme.warning, theme.surface_alt, theme.fg_muted, 0),
        (UtilButton::Usage, usage_active, theme.accent, theme.accent_soft, theme.accent, 0),
        (UtilButton::Monitor, monitor_active, theme.info, theme.surface_alt, theme.info, 0),
        (
            UtilButton::Docker,
            docker_active,
            theme.info,
            theme.surface_alt,
            if docker_running.is_some_and(|n| n > 0) { theme.info } else { theme.fg_muted },
            docker_running.unwrap_or(0),
        ),
        (
            UtilButton::Commands,
            commands_active,
            theme.success,
            theme.surface_alt,
            if active_commands_count > 0 { theme.success } else { theme.fg_muted },
            active_commands_count,
        ),
        (
            UtilButton::Git,
            git_active,
            theme.accent,
            theme.surface_alt,
            if git_dirty_count > 0 { theme.warning } else { theme.fg_muted },
            git_dirty_count,
        ),
    ];
    for (which, active, accent, fill, tint, count) in buttons {
        let x = next_right - UTIL_BTN_W;
        let rect = Rect {
            x,
            y: if active { 5 + dy } else { 6 + dy },
            w: UTIL_BTN_W,
            h: if active { 34 } else { 32 },
        };
        if active {
            canvas.fill_rounded_rect(rect.x, rect.y, rect.w, rect.h, 7, theme.bg, 255);
            canvas.stroke_rounded_rect(rect.x, rect.y, rect.w, rect.h, 7, theme.border, 190);
            canvas.fill_rounded_rect(rect.x + 8, rect.y + rect.h - 2, rect.w - 16, 2, 1, accent, 255);
        } else {
            canvas.fill_rounded_rect(rect.x, rect.y, rect.w, rect.h, 6, fill, 255);
        }
        let icon_color = if active { theme.fg } else { tint };
        if let Some(ch) = which.icon() {
            canvas.draw_icon(
                font,
                ch,
                UTIL_ICON_PX,
                rect.x + rect.w / 2,
                rect.y + rect.h / 2,
                icon_color,
            );
        } else {
            canvas.draw_git_branch_icon(rect.x + rect.w / 2, rect.y + rect.h / 2, icon_color);
        }
        if count > 0 {
            draw_count_badge(canvas, font, theme, &rect, count);
        }
        match which {
            UtilButton::AgentsSidebar => {}
            UtilButton::Settings => zones.settings_btn = Some(rect),
            UtilButton::Usage => zones.usage_btn = Some(rect),
            UtilButton::Monitor => zones.monitor_btn = Some(rect),
            UtilButton::Docker => zones.docker_btn = Some(rect),
            UtilButton::Commands => zones.commands_btn = Some(rect),
            UtilButton::Git => zones.git_btn = Some(rect),
        }
        cmd_x = x;
        next_right = x - 6;
    }

    let max_tabs_right = cmd_x - 46;

    let mut x = 10i32 + tab_bar_left_inset() as i32;

    // Left sidebar toggle button (Agents menu)
    let sb_rect = Rect {
        x,
        y: 6 + dy,
        w: 32,
        h: 32,
    };
    if agents_sidebar_open {
        canvas.fill_rounded_rect(sb_rect.x, sb_rect.y, sb_rect.w, sb_rect.h, 6, theme.accent_soft, 255);
        canvas.stroke_rounded_rect(sb_rect.x, sb_rect.y, sb_rect.w, sb_rect.h, 6, theme.accent, 170);
    } else {
        canvas.fill_rounded_rect(sb_rect.x, sb_rect.y, sb_rect.w, sb_rect.h, 6, theme.surface_alt, 220);
    }
    let sb_icon_color = if agents_sidebar_open {
        theme.accent
    } else if agents_waiting_count > 0 {
        theme.warning
    } else {
        theme.fg_muted
    };
    canvas.draw_sidebar_icon(
        sb_rect.x + sb_rect.w / 2,
        sb_rect.y + sb_rect.h / 2,
        sb_icon_color,
        agents_sidebar_open,
    );
    if !agents_sidebar_open && agents_waiting_count > 0 {
        let label = badge_label(agents_waiting_count);
        let sz = 10.5f32;
        let tw = font.measure_text(&label, sz);
        let bh = 14;
        let bw = (tw + 7).max(bh);
        let bx = sb_rect.x + sb_rect.w - bw + 4;
        let by = sb_rect.y - 3;
        canvas.fill_rounded_rect(bx, by, bw, bh, bh / 2, theme.warning, 255);
        canvas.draw_text_clipped(
            font,
            &label,
            FontStyle::Bold,
            sz,
            bx + (bw - tw) / 2,
            by + bh - 3,
            bx + bw,
            theme.bg,
        );
    }
    zones.agents_sidebar_btn = Some(sb_rect);
    x += sb_rect.w + 8;
    let tab_count = tabs.len().max(1) as i32;
    let avail = (max_tabs_right - x).max(120);
    let tab_w = (avail / tab_count).clamp(130, 250);

    for (idx, tab) in tabs.iter().enumerate() {
        if x + 60 > max_tabs_right {
            break;
        }
        let w = tab_w.min(max_tabs_right - x);
        let is_active = !usage_active
            && !monitor_active
            && !commands_active
            && !settings_active
            && !docker_active
            && !git_active
            && idx == active_tab;
        let rect = Rect {
            x,
            y: 5 + dy,
            w,
            h: 34,
        };

        let is_renaming = renaming_tab.is_some_and(|(ridx, _, _, _)| ridx == idx);
        if is_renaming {
            canvas.fill_rounded_rect(rect.x, rect.y, rect.w, rect.h, 7, theme.bg, 255);
            canvas.stroke_rounded_rect(rect.x, rect.y, rect.w, rect.h, 7, theme.accent, 255);
        } else if is_active {
            canvas.fill_rounded_rect(rect.x, rect.y, rect.w, rect.h, 7, theme.bg, 255);
            canvas.stroke_rounded_rect(rect.x, rect.y, rect.w, rect.h, 7, theme.border, 190);
            // Sleek bottom accent indicator inside active tab
            canvas.fill_rounded_rect(rect.x + 10, rect.y + rect.h - 2, rect.w - 20, 2, 1, theme.accent, 255);
        } else {
            canvas.fill_rounded_rect(rect.x, rect.y, rect.w, rect.h, 7, theme.surface_alt, 110);
        }

        // Index pill (or bell activity dot on background tabs)
        let num = format!("{}", idx + 1);
        let num_color = if is_active { theme.accent } else { theme.fg_muted };
        canvas.draw_text_clipped(
            font,
            &num,
            FontStyle::Bold,
            15.0,
            rect.x + 10,
            baseline,
            rect.x + 26,
            num_color,
        );

        let close_rect = Rect {
            x: rect.x + rect.w - 26,
            y: rect.y + 6,
            w: 22,
            h: 22,
        };

        if let Some((_, edit_text, edit_cursor, blink_on)) =
            renaming_tab.filter(|(ridx, _, _, _)| *ridx == idx)
        {
            let tx = rect.x + 28;
            let max_x = close_rect.x - 4;
            canvas.draw_text_clipped(
                font,
                edit_text,
                FontStyle::Regular,
                ui_size,
                tx,
                baseline,
                max_x,
                theme.fg,
            );
            if blink_on {
                let prefix = &edit_text[..edit_cursor.min(edit_text.len())];
                let cx = (tx + font.measure_text(prefix, ui_size)).min(max_x - 2);
                canvas.fill_rect(cx, rect.y + 7, 2, 20, theme.cursor);
            }
        } else {
            let mut title_x = rect.x + 28;
            if !is_active && tab.has_bell {
                canvas.fill_rounded_rect(title_x, rect.y + 13, 7, 7, 3, theme.warning, 255);
                title_x += 12;
            }
            let title_color = if tab.exited {
                theme.danger
            } else if is_active {
                theme.fg
            } else {
                theme.fg_muted
            };
            let label = if tab.title.is_empty() {
                "itsadri"
            } else {
                &tab.title
            };
            canvas.draw_text_clipped(
                font,
                label,
                if is_active { FontStyle::Bold } else { FontStyle::Regular },
                ui_size,
                title_x,
                baseline,
                close_rect.x - 4,
                title_color,
            );
        }

        // Subtle close button (×), highlighted in danger color when awaiting close confirmation
        if tabs.len() > 1 || is_active {
            if tab.confirm_close {
                canvas.fill_rounded_rect(
                    close_rect.x,
                    close_rect.y,
                    close_rect.w,
                    close_rect.h,
                    5,
                    theme.danger,
                    220,
                );
            }
            canvas.draw_text_clipped(
                font,
                "×",
                FontStyle::Regular,
                18.0,
                close_rect.x + 4,
                baseline,
                close_rect.x + close_rect.w,
                if tab.confirm_close { theme.bg } else { theme.fg_muted },
            );
        }

        zones.tabs.push((idx, rect, close_rect));
        x += w + 6;
    }

    // New tab "+" button
    let plus_rect = Rect {
        x,
        y: 6 + dy,
        w: 32,
        h: 32,
    };
    if plus_rect.x + plus_rect.w < max_tabs_right + 38 {
        canvas.fill_rounded_rect(plus_rect.x, plus_rect.y, plus_rect.w, plus_rect.h, 6, theme.surface_alt, 200);
        let plus_tw = font.measure_text("+", 19.0);
        canvas.draw_text_clipped(
            font,
            "+",
            FontStyle::Bold,
            19.0,
            plus_rect.x + (plus_rect.w - plus_tw) / 2,
            baseline + 1,
            plus_rect.x + plus_rect.w,
            theme.fg,
        );
        zones.new_tab_btn = Some(plus_rect);
    }

    zones
}
