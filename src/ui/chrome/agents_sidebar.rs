//! Left collapsible Agents sidebar renderer (All | Waiting | Done | Working).

use crate::agents::{AgentEntry, AgentFilter, AgentSource, AgentStatus, shorten_cwd};
use crate::config::{Config, Theme};
use crate::ui::canvas::{Canvas, Rect};
use crate::ui::chrome::tab_bar::{STATUS_BAR_H, TabBarHitZones, top_reserved};
use crate::ui::font::{FontEngine, FontStyle};
use std::collections::{HashMap, HashSet};
use std::time::Instant;

pub const AGENT_SIDEBAR_W: usize = 264;
pub const AGENT_SIDEBAR_MIN_W: usize = 200;
pub const AGENT_SIDEBAR_MAX_W: usize = 520;
const MIN_TERMINAL_W: usize = 260;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentContextAction {
    GoToTab,
    OpenFolder,
    CopyPath,
    Stop,
}

#[derive(Debug, Clone)]
pub struct AgentContextMenu {
    pub pid: u32,
    pub x: i32,
    pub y: i32,
    pub hovered_item: Option<usize>,
}

pub struct AgentsSidebarState {
    pub entries: Vec<AgentEntry>,
    pub filter: AgentFilter,
    pub scroll: usize,
    pub scanning: bool,
    pub last_scan: Option<Instant>,
    pub stopping_pids: HashSet<u32>,
    pub context_menu: Option<AgentContextMenu>,
    pub prev_statuses: HashMap<u32, AgentStatus>,
    /// PIDs that transitioned `Working -> Done` while their tab wasn't focused.
    pub unread_done_pids: HashSet<u32>,
}

impl AgentsSidebarState {
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
            filter: AgentFilter::All,
            scroll: 0,
            scanning: false,
            last_scan: None,
            stopping_pids: HashSet::new(),
            context_menu: None,
            prev_statuses: HashMap::new(),
            unread_done_pids: HashSet::new(),
        }
    }

    /// Applies a fresh scan result, tracking `Working -> Done` transitions for unfocused tabs.
    pub fn apply_scan(&mut self, entries: Vec<AgentEntry>, active_visible_tab: Option<usize>) {
        self.scanning = false;
        self.last_scan = Some(Instant::now());
        self.stopping_pids
            .retain(|pid| entries.iter().any(|e| e.pid == *pid));
        if let Some(ref menu) = self.context_menu {
            if !entries.iter().any(|e| e.pid == menu.pid) {
                self.context_menu = None;
            }
        }

        let mut next_prev = HashMap::with_capacity(entries.len());
        for entry in &entries {
            let is_focused_tab = active_visible_tab.is_some_and(|active_idx| {
                matches!(
                    entry.source,
                    AgentSource::Tab { tab_index, .. } if tab_index == active_idx
                )
            });
            match entry.status {
                AgentStatus::Done => {
                    if !is_focused_tab
                        && self.prev_statuses.get(&entry.pid) == Some(&AgentStatus::Working)
                    {
                        self.unread_done_pids.insert(entry.pid);
                    } else if is_focused_tab {
                        self.unread_done_pids.remove(&entry.pid);
                    }
                }
                AgentStatus::Working | AgentStatus::Waiting => {
                    self.unread_done_pids.remove(&entry.pid);
                }
            }
            next_prev.insert(entry.pid, entry.status);
        }
        self.unread_done_pids
            .retain(|pid| next_prev.contains_key(pid));
        self.prev_statuses = next_prev;
        self.entries = entries;
        self.clamp_scroll();
    }

    /// Clears unread "just finished" markers for any agent running in `tab_index`.
    pub fn mark_tab_seen(&mut self, tab_index: usize) {
        for entry in &self.entries {
            if matches!(
                entry.source,
                AgentSource::Tab { tab_index: idx, .. } if idx == tab_index
            ) {
                self.unread_done_pids.remove(&entry.pid);
            }
        }
    }

    pub fn filtered_len(&self) -> usize {
        self.entries
            .iter()
            .filter(|e| self.filter.matches(e.status))
            .count()
    }

    pub fn waiting_count(&self) -> usize {
        self.entries
            .iter()
            .filter(|e| e.status == AgentStatus::Waiting)
            .count()
    }

    pub fn clamp_scroll(&mut self) {
        let max_scroll = self.filtered_len().saturating_sub(1);
        if self.scroll > max_scroll {
            self.scroll = max_scroll;
        }
    }
}

/// Clamps a desired Agents sidebar width to valid min/max bounds for the given window width.
pub fn clamp_sidebar_width(desired: usize, window_width: usize) -> usize {
    let max_for_win = window_width.saturating_sub(MIN_TERMINAL_W);
    let max_w = AGENT_SIDEBAR_MAX_W.min(max_for_win).max(AGENT_SIDEBAR_MIN_W);
    desired.clamp(AGENT_SIDEBAR_MIN_W, max_w)
}

/// Width reserved on the left for the Agents sidebar (0 when hidden or window is narrow).
pub fn sidebar_reserved(width: usize, cfg: &Config) -> usize {
    if cfg.show_agents_sidebar && width >= 540 {
        clamp_sidebar_width(cfg.agents_sidebar_width, width)
    } else {
        0
    }
}

pub struct AgentsSidebarView<'a> {
    pub entries: &'a [AgentEntry],
    pub filter: AgentFilter,
    pub scroll: usize,
    pub active_tab: usize,
    pub scanning: bool,
    pub stopping_pids: &'a HashSet<u32>,
    pub unread_done_pids: &'a HashSet<u32>,
    pub resize_highlight: bool,
    pub context_menu: Option<&'a AgentContextMenu>,
}

fn truncate_left_to_width(font: &mut FontEngine, text: &str, px_size: f32, max_w: i32) -> String {
    if max_w <= 12 || font.measure_text(text, px_size) <= max_w {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let ellipsis_w = font.measure_text("…", px_size);
    let budget = (max_w - ellipsis_w).max(0);
    let mut start = chars.len();
    let mut acc = 0i32;
    while start > 0 {
        let ch_str = chars[start - 1].to_string();
        let cw = font.measure_text(&ch_str, px_size);
        if acc + cw > budget {
            break;
        }
        acc += cw;
        start -= 1;
    }
    let tail: String = chars[start..].iter().collect();
    format!("…{tail}")
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn render_agents_sidebar(
    canvas: &mut Canvas<'_>,
    width: usize,
    height: usize,
    cfg: &Config,
    theme: &Theme,
    font: &mut FontEngine,
    view: &AgentsSidebarView<'_>,
    hit_zones: &mut TabBarHitZones,
) {
    let sb_w = sidebar_reserved(width, cfg) as i32;
    if sb_w <= 0 {
        return;
    }

    let top = top_reserved(cfg) as i32;
    let bottom = if cfg.show_status_bar { STATUS_BAR_H as i32 } else { 0 };
    let sb_h = (height as i32 - top - bottom).max(0);
    if sb_h <= 0 {
        return;
    }

    let area = Rect {
        x: 0,
        y: top,
        w: sb_w,
        h: sb_h,
    };
    hit_zones.agents_sidebar_area = Some(area);
    hit_zones.agents_sidebar_resize_handle = Some(Rect {
        x: sb_w - 4,
        y: top,
        w: 8,
        h: sb_h,
    });

    // Sidebar backdrop & right divider (highlights when hovered/dragged to resize)
    canvas.fill_rect(0, top, sb_w, sb_h, theme.surface);
    if view.resize_highlight {
        canvas.fill_rect(sb_w - 2, top, 2, sb_h, theme.accent);
    } else {
        canvas.fill_rect(sb_w - 1, top, 1, sb_h, theme.border);
    }

    let pad = 10i32;
    let inner_w = sb_w - pad * 2 - 1;

    // ── Header ───────────────────────────────────────────────────────────────
    let header_y = top + 8;
    let header_h = 26i32;
    let total_count = view.entries.len();
    let waiting_count = view
        .entries
        .iter()
        .filter(|e| e.status == AgentStatus::Waiting)
        .count();
    let done_count = view
        .entries
        .iter()
        .filter(|e| e.status == AgentStatus::Done)
        .count();
    let working_count = view
        .entries
        .iter()
        .filter(|e| e.status == AgentStatus::Working)
        .count();

    let title_x = canvas.draw_text_clipped(
        font,
        "Agents",
        FontStyle::Bold,
        14.0,
        pad,
        header_y + 18,
        sb_w - 64,
        theme.fg,
    );

    // Total count pill next to title
    let cnt_str = total_count.to_string();
    let cnt_w = (font.measure_text(&cnt_str, 11.5) + 12).max(20);
    let cnt_x = title_x + 8;
    canvas.fill_rounded_rect(cnt_x, header_y + 5, cnt_w, 17, 8, theme.surface_alt, 255);
    let cnt_tw = font.measure_text(&cnt_str, 11.5);
    canvas.draw_text_clipped(
        font,
        &cnt_str,
        FontStyle::Bold,
        11.5,
        cnt_x + (cnt_w - cnt_tw) / 2,
        header_y + 17,
        cnt_x + cnt_w,
        theme.fg_muted,
    );

    // Collapse button ("‹") on top-right of sidebar
    let close_rect = Rect {
        x: sb_w - pad - 24,
        y: header_y + 1,
        w: 24,
        h: 24,
    };
    canvas.fill_rounded_rect(
        close_rect.x,
        close_rect.y,
        close_rect.w,
        close_rect.h,
        6,
        theme.surface_alt,
        180,
    );
    let chev_tw = font.measure_text("‹", 17.0);
    canvas.draw_text_clipped(
        font,
        "‹",
        FontStyle::Bold,
        17.0,
        close_rect.x + (close_rect.w - chev_tw) / 2,
        close_rect.y + 18,
        close_rect.x + close_rect.w,
        theme.fg_muted,
    );
    hit_zones.agents_sidebar_close_btn = Some(close_rect);

    // ── Segmented Filter Tabs: All | Waiting | Done | Working ────────────────
    let tabs_y = header_y + header_h + 8;
    let tabs_h = 28i32;
    canvas.fill_rounded_rect(pad, tabs_y, inner_w, tabs_h, 7, theme.bg, 255);
    canvas.stroke_rounded_rect(pad, tabs_y, inner_w, tabs_h, 7, theme.border, 150);

    let seg_pad = 3i32;
    let seg_gap = 2i32;
    let seg_count = AgentFilter::ALL.len() as i32;
    let seg_w = (inner_w - seg_pad * 2 - seg_gap * (seg_count - 1)) / seg_count;
    let seg_h = tabs_h - seg_pad * 2;

    for (i, filter) in AgentFilter::ALL.iter().enumerate() {
        let sx = pad + seg_pad + (i as i32) * (seg_w + seg_gap);
        let sw = if i + 1 == AgentFilter::ALL.len() {
            (pad + inner_w - seg_pad) - sx
        } else {
            seg_w
        };
        let rect = Rect {
            x: sx,
            y: tabs_y + seg_pad,
            w: sw,
            h: seg_h,
        };
        let active = view.filter == *filter;
        let count = match filter {
            AgentFilter::All => total_count,
            AgentFilter::Waiting => waiting_count,
            AgentFilter::Done => done_count,
            AgentFilter::Working => working_count,
        };

        if active {
            let pill_bg = match filter {
                AgentFilter::All => theme.surface_alt,
                AgentFilter::Waiting => theme.warning.dim(theme.bg),
                AgentFilter::Done => theme.info.dim(theme.bg),
                AgentFilter::Working => theme.success.dim(theme.bg),
            };
            canvas.fill_rounded_rect(rect.x, rect.y, rect.w, rect.h, 5, pill_bg, 235);
        }

        let label = if count > 0 {
            format!("{} {}", filter.label(), count)
        } else {
            filter.label().to_string()
        };
        let text_color = if active {
            match filter {
                AgentFilter::All => theme.fg,
                AgentFilter::Waiting => theme.warning,
                AgentFilter::Done => theme.info,
                AgentFilter::Working => theme.success,
            }
        } else if *filter == AgentFilter::Waiting && waiting_count > 0 {
            theme.warning
        } else if *filter == AgentFilter::Done && !view.unread_done_pids.is_empty() {
            theme.info
        } else {
            theme.fg_muted
        };

        let sz = 10.5f32;
        let tw = font.measure_text(&label, sz);
        let tx = rect.x + ((rect.w - tw) / 2).max(2);
        canvas.draw_text_clipped(
            font,
            &label,
            if active { FontStyle::Bold } else { FontStyle::Regular },
            sz,
            tx,
            rect.y + 15,
            rect.x + rect.w - 2,
            text_color,
        );
        hit_zones.agents_filter_btns.push((*filter, rect));
    }

    let list_top = tabs_y + tabs_h + 10;

    // Divider below filter bar
    canvas.fill_rect(pad, list_top - 4, inner_w, 1, theme.border);

    // ── Filtered Agent Cards ─────────────────────────────────────────────────
    let filtered: Vec<(usize, &AgentEntry)> = view
        .entries
        .iter()
        .enumerate()
        .filter(|(_, e)| view.filter.matches(e.status))
        .collect();

    let list_bottom = top + sb_h - 8;
    if filtered.is_empty() {
        let empty_msg = match view.filter {
            AgentFilter::All => {
                if view.scanning {
                    "Scanning agents…"
                } else {
                    "No active agents"
                }
            }
            AgentFilter::Waiting => "No agents waiting",
            AgentFilter::Done => "No agents done",
            AgentFilter::Working => "No agents working",
        };
        let em_w = font.measure_text(empty_msg, 12.5);
        let ey = list_top + 36;
        canvas.draw_text_clipped(
            font,
            empty_msg,
            FontStyle::Bold,
            12.5,
            pad + ((inner_w - em_w) / 2).max(0),
            ey,
            pad + inner_w,
            theme.fg_muted,
        );
        let sub = "claude · codex · gemini · opencode";
        let sub_w = font.measure_text(sub, 10.5);
        canvas.draw_text_clipped(
            font,
            sub,
            FontStyle::Regular,
            10.5,
            pad + ((inner_w - sub_w) / 2).max(0),
            ey + 20,
            pad + inner_w,
            theme.fg_muted,
        );
        return;
    }

    let home = dirs::home_dir();
    let card_h = 62i32;
    let card_gap = 7i32;
    let row_step = card_h + card_gap;
    let start_idx = view.scroll.min(filtered.len().saturating_sub(1));

    let mut y = list_top + 4;
    for &(entry_idx, entry) in filtered.iter().skip(start_idx) {
        if y + card_h > list_bottom {
            break;
        }
        let card = Rect {
            x: pad,
            y,
            w: inner_w,
            h: card_h,
        };

        let is_active_tab = matches!(
            entry.source,
            AgentSource::Tab { tab_index, .. } if tab_index == view.active_tab
        );
        let is_menu_target = view
            .context_menu
            .is_some_and(|m| m.pid == entry.pid);
        let is_stopping = view.stopping_pids.contains(&entry.pid);
        let is_unread_done =
            entry.status == AgentStatus::Done && view.unread_done_pids.contains(&entry.pid);
        let status_color = if is_stopping {
            theme.fg_muted
        } else {
            match entry.status {
                AgentStatus::Waiting => theme.warning,
                AgentStatus::Done => theme.info,
                AgentStatus::Working => theme.success,
            }
        };

        let card_bg = if is_active_tab {
            theme.accent_soft
        } else {
            theme.surface_alt
        };
        let card_border = if is_active_tab || is_menu_target {
            theme.accent
        } else if is_unread_done {
            theme.info
        } else {
            theme.border
        };

        canvas.fill_rounded_rect(card.x, card.y, card.w, card.h, 8, card_bg, 230);
        canvas.stroke_rounded_rect(card.x, card.y, card.w, card.h, 8, card_border, 175);

        // Row 1: Agent icon + Agent name + right-aligned Status pill
        let icon_cx = card.x + 17;
        let icon_cy = card.y + 16;
        canvas.draw_agent_icon(entry.kind, icon_cx, icon_cy, theme);

        let status_label = if is_stopping {
            "Stopping…"
        } else if is_unread_done {
            "• Done"
        } else {
            entry.status.label()
        };
        let pill_sz = 10.5f32;
        let pill_tw = font.measure_text(status_label, pill_sz);
        let pill_w = pill_tw + 12;
        let pill_h = 17i32;
        let pill_x = card.x + card.w - pill_w - 8;
        let pill_y = card.y + 8;
        let pill_bg = if is_stopping {
            theme.surface
        } else {
            status_color.dim(theme.bg)
        };
        canvas.fill_rounded_rect(pill_x, pill_y, pill_w, pill_h, 8, pill_bg, 230);
        canvas.draw_text_clipped(
            font,
            status_label,
            FontStyle::Bold,
            pill_sz,
            pill_x + 6,
            pill_y + 12,
            pill_x + pill_w - 4,
            status_color,
        );

        canvas.draw_text_clipped(
            font,
            &entry.name,
            FontStyle::Bold,
            13.0,
            card.x + 29,
            card.y + 21,
            pill_x - 6,
            theme.fg,
        );

        // Row 2: Current working directory (left-truncated so project folder stays visible)
        let short_dir = shorten_cwd(&entry.cwd, home.as_deref());
        let dir_avail_w = card.w - 20;
        let dir_display = truncate_left_to_width(font, &short_dir, 11.5, dir_avail_w);
        canvas.draw_text_clipped(
            font,
            &dir_display,
            FontStyle::Regular,
            11.5,
            card.x + 10,
            card.y + 39,
            card.x + card.w - 8,
            theme.info,
        );

        // Row 3: Source metadata (Tab # or External PID)
        let meta = match &entry.source {
            AgentSource::Tab { tab_index, .. } => format!("Tab {}", tab_index + 1),
            AgentSource::External => format!("External · PID {}", entry.pid),
        };
        canvas.draw_text_clipped(
            font,
            &meta,
            FontStyle::Regular,
            10.5,
            card.x + 10,
            card.y + 54,
            card.x + card.w - 8,
            theme.fg_muted,
        );

        hit_zones.agents_rows.push((entry_idx, card));
        y += row_step;
    }

    // Subtle scrollbar if there are more agents than fit
    let visible_slots = ((list_bottom - list_top) / row_step).max(1) as usize;
    if filtered.len() > visible_slots {
        let track_h = (list_bottom - list_top).max(20);
        let thumb_h = ((visible_slots as f32 / filtered.len() as f32) * track_h as f32)
            .round()
            .max(20.0) as i32;
        let max_scroll = filtered.len().saturating_sub(visible_slots).max(1);
        let frac = (start_idx as f32 / max_scroll as f32).clamp(0.0, 1.0);
        let thumb_y = list_top + ((track_h - thumb_h) as f32 * frac).round() as i32;
        canvas.fill_rounded_rect(sb_w - 5, thumb_y, 3, thumb_h, 2, theme.border, 200);
    }
}

/// Renders the floating right-click context menu for an agent card above all chrome.
pub(crate) fn render_agent_context_menu(
    canvas: &mut Canvas<'_>,
    width: usize,
    height: usize,
    theme: &Theme,
    font: &mut FontEngine,
    view: &AgentsSidebarView<'_>,
    hit_zones: &mut TabBarHitZones,
) {
    let Some(menu) = view.context_menu else {
        return;
    };
    let Some(entry) = view.entries.iter().find(|e| e.pid == menu.pid) else {
        return;
    };

    enum MenuRow<'a> {
        Item {
            label: &'a str,
            action: AgentContextAction,
            enabled: bool,
            danger: bool,
        },
        Separator,
    }

    let mut rows: Vec<MenuRow<'_>> = Vec::new();
    if matches!(entry.source, AgentSource::Tab { .. }) {
        rows.push(MenuRow::Item {
            label: "Go to tab",
            action: AgentContextAction::GoToTab,
            enabled: true,
            danger: false,
        });
    }
    if !entry.cwd.is_empty() {
        rows.push(MenuRow::Item {
            label: "Open folder",
            action: AgentContextAction::OpenFolder,
            enabled: true,
            danger: false,
        });
        rows.push(MenuRow::Item {
            label: "Copy path",
            action: AgentContextAction::CopyPath,
            enabled: true,
            danger: false,
        });
    }
    if !rows.is_empty() {
        rows.push(MenuRow::Separator);
    }
    let is_stopping = view.stopping_pids.contains(&entry.pid);
    rows.push(MenuRow::Item {
        label: if is_stopping { "Stopping…" } else { "Stop agent" },
        action: AgentContextAction::Stop,
        enabled: !is_stopping,
        danger: !is_stopping,
    });

    let pad_x = 5i32;
    let pad_y = 5i32;
    let item_h = 28i32;
    let sep_h = 9i32;
    let menu_w = 172i32;
    let content_h: i32 = rows
        .iter()
        .map(|r| match r {
            MenuRow::Item { .. } => item_h,
            MenuRow::Separator => sep_h,
        })
        .sum();
    let menu_h = pad_y * 2 + content_h;

    let max_x = (width as i32 - menu_w - 6).max(6);
    let max_y = (height as i32 - menu_h - 6).max(6);
    let mx = menu.x.clamp(6, max_x);
    let my = menu.y.clamp(6, max_y);

    let menu_rect = Rect {
        x: mx,
        y: my,
        w: menu_w,
        h: menu_h,
    };

    // Subtle elevation shadow + surface card
    canvas.fill_rounded_rect(mx + 2, my + 4, menu_w, menu_h, 8, theme.bg, 150);
    canvas.fill_rounded_rect(mx, my, menu_w, menu_h, 8, theme.surface, 250);
    canvas.stroke_rounded_rect(mx, my, menu_w, menu_h, 8, theme.border, 220);

    hit_zones.agents_context_menu_rect = Some(menu_rect);

    let mut cy = my + pad_y;
    let mut item_idx = 0usize;
    for row in rows {
        match row {
            MenuRow::Separator => {
                canvas.fill_rect(mx + pad_x + 4, cy + sep_h / 2, menu_w - (pad_x + 4) * 2, 1, theme.border);
                cy += sep_h;
            }
            MenuRow::Item {
                label,
                action,
                enabled,
                danger,
            } => {
                let item_rect = Rect {
                    x: mx + pad_x,
                    y: cy,
                    w: menu_w - pad_x * 2,
                    h: item_h,
                };
                let hovered = enabled && menu.hovered_item == Some(item_idx);
                if hovered {
                    let hover_bg = if danger {
                        theme.danger.dim(theme.bg)
                    } else {
                        theme.surface_alt
                    };
                    canvas.fill_rounded_rect(
                        item_rect.x,
                        item_rect.y,
                        item_rect.w,
                        item_rect.h,
                        5,
                        hover_bg,
                        235,
                    );
                }
                let text_col = if !enabled {
                    theme.fg_muted
                } else if danger {
                    theme.danger
                } else {
                    theme.fg
                };
                canvas.draw_text_clipped(
                    font,
                    label,
                    FontStyle::Regular,
                    12.5,
                    item_rect.x + 10,
                    item_rect.y + 18,
                    item_rect.x + item_rect.w - 8,
                    text_col,
                );
                hit_zones
                    .agents_context_menu_items
                    .push((action, enabled, item_rect));
                item_idx += 1;
                cy += item_h;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::renderer::viewport_bounds;

    #[test]
    fn sidebar_reserved_respects_config_and_narrow_windows() {
        let mut cfg = Config::default();
        assert!(cfg.show_agents_sidebar);
        assert_eq!(sidebar_reserved(1120, &cfg), AGENT_SIDEBAR_W);
        assert_eq!(sidebar_reserved(400, &cfg), 0);

        cfg.show_agents_sidebar = false;
        assert_eq!(sidebar_reserved(1120, &cfg), 0);
    }

    #[test]
    fn viewport_bounds_shifts_right_when_sidebar_visible() {
        let mut cfg = Config::default();
        cfg.show_agents_sidebar = true;
        let (x_open, _, w_open, _) = viewport_bounds(1120, 700, &cfg);

        cfg.show_agents_sidebar = false;
        let (x_closed, _, w_closed, _) = viewport_bounds(1120, 700, &cfg);

        assert_eq!(x_open, x_closed + AGENT_SIDEBAR_W);
        assert_eq!(w_open + AGENT_SIDEBAR_W, w_closed);
    }

    #[test]
    fn clamp_sidebar_width_enforces_min_max_and_terminal_room() {
        assert_eq!(clamp_sidebar_width(100, 1120), AGENT_SIDEBAR_MIN_W);
        assert_eq!(clamp_sidebar_width(340, 1120), 340);
        assert_eq!(clamp_sidebar_width(900, 1120), AGENT_SIDEBAR_MAX_W);
        // On a 600px window, reserve at least MIN_TERMINAL_W (260px) -> max 340px
        assert_eq!(clamp_sidebar_width(500, 600), 340);

        let mut cfg = Config::default();
        cfg.agents_sidebar_width = 360;
        assert_eq!(sidebar_reserved(1120, &cfg), 360);
    }

    #[test]
    fn sidebar_state_counts_filters_and_unread_done_transitions() {
        let mut st = AgentsSidebarState::new();
        let entry_tab_working = AgentEntry {
            pid: 2,
            kind: "Codex",
            name: "Codex".into(),
            status: AgentStatus::Working,
            cwd: "/tmp/b".into(),
            source: AgentSource::Tab {
                tab_index: 1,
                tab_title: "tab".into(),
            },
        };
        let entry_waiting = AgentEntry {
            pid: 1,
            kind: "Claude",
            name: "Claude".into(),
            status: AgentStatus::Waiting,
            cwd: "/tmp/a".into(),
            source: AgentSource::External,
        };
        st.apply_scan(vec![entry_waiting.clone(), entry_tab_working.clone()], Some(0));
        assert_eq!(st.waiting_count(), 1);
        assert!(st.unread_done_pids.is_empty());

        // Tab 1 finishes while tab 0 is focused -> marked unread Done.
        let mut entry_tab_done = entry_tab_working.clone();
        entry_tab_done.status = AgentStatus::Done;
        st.apply_scan(vec![entry_waiting, entry_tab_done], Some(0));
        assert!(st.unread_done_pids.contains(&2));
        st.filter = AgentFilter::All;
        assert_eq!(st.filtered_len(), 2);
        st.filter = AgentFilter::Waiting;
        assert_eq!(st.filtered_len(), 1);
        st.filter = AgentFilter::Done;
        assert_eq!(st.filtered_len(), 1);
        st.filter = AgentFilter::Working;
        assert_eq!(st.filtered_len(), 0);

        // Switching to tab 1 clears its unread Done marker.
        st.mark_tab_seen(1);
        assert!(!st.unread_done_pids.contains(&2));
    }

    #[test]
    fn context_menu_renders_actions_and_clamps_to_window() {
        let Ok(mut font) = FontEngine::new(None, 16.0, 1.25) else {
            return;
        };
        let cfg = Config::default();
        let theme = Theme::by_name(&cfg.theme);
        let entries = vec![
            AgentEntry {
                pid: 101,
                kind: "Claude",
                name: "Claude".into(),
                status: AgentStatus::Waiting,
                cwd: "/tmp/a".into(),
                source: AgentSource::External,
            },
            AgentEntry {
                pid: 102,
                kind: "Codex",
                name: "Codex".into(),
                status: AgentStatus::Working,
                cwd: "/tmp/b".into(),
                source: AgentSource::Tab {
                    tab_index: 0,
                    tab_title: "tab".into(),
                },
            },
        ];
        let stopping = HashSet::new();
        let unread_done = HashSet::new();
        let menu_tab = AgentContextMenu {
            pid: 102,
            x: 1100,
            y: 690,
            hovered_item: Some(0),
        };
        let view = AgentsSidebarView {
            entries: &entries,
            filter: AgentFilter::All,
            scroll: 0,
            active_tab: 0,
            scanning: false,
            stopping_pids: &stopping,
            unread_done_pids: &unread_done,
            resize_highlight: false,
            context_menu: Some(&menu_tab),
        };
        let mut buf = vec![0u32; 1120 * 700];
        let mut canvas = Canvas::new(&mut buf, 1120, 700);
        let mut hit_zones = TabBarHitZones::empty();
        render_agent_context_menu(&mut canvas, 1120, 700, &theme, &mut font, &view, &mut hit_zones);

        let rect = hit_zones.agents_context_menu_rect.expect("menu rect");
        assert!(rect.x + rect.w <= 1120);
        assert!(rect.y + rect.h <= 700);
        let actions: Vec<(AgentContextAction, bool)> = hit_zones
            .agents_context_menu_items
            .iter()
            .map(|(a, en, _)| (*a, *en))
            .collect();
        assert_eq!(
            actions,
            vec![
                (AgentContextAction::GoToTab, true),
                (AgentContextAction::OpenFolder, true),
                (AgentContextAction::CopyPath, true),
                (AgentContextAction::Stop, true),
            ]
        );

        // External agent has no GoToTab, and stopping agent disables Stop.
        let mut stopping_ext = HashSet::new();
        stopping_ext.insert(101);
        let menu_ext = AgentContextMenu {
            pid: 101,
            x: 40,
            y: 120,
            hovered_item: None,
        };
        let ext_view = AgentsSidebarView {
            stopping_pids: &stopping_ext,
            context_menu: Some(&menu_ext),
            ..view
        };
        let mut hit_zones_ext = TabBarHitZones::empty();
        render_agent_context_menu(&mut canvas, 1120, 700, &theme, &mut font, &ext_view, &mut hit_zones_ext);
        let ext_actions: Vec<(AgentContextAction, bool)> = hit_zones_ext
            .agents_context_menu_items
            .iter()
            .map(|(a, en, _)| (*a, *en))
            .collect();
        assert_eq!(
            ext_actions,
            vec![
                (AgentContextAction::OpenFolder, true),
                (AgentContextAction::CopyPath, true),
                (AgentContextAction::Stop, false),
            ]
        );
    }

    #[test]
    fn draw_agent_icon_renders_pixels_for_all_known_kinds() {
        let theme = Theme::catppuccin_mocha();
        let kinds = [
            "Claude",
            "Codex",
            "Gemini",
            "OpenCode",
            "Antigravity",
            "Aider",
            "Amp",
            "Goose",
            "Cline",
            "Kiro",
            "UnknownAgent",
        ];
        for kind in kinds {
            let mut buf = vec![0u32; 32 * 32];
            let mut canvas = Canvas::new(&mut buf, 32, 32);
            canvas.draw_agent_icon(kind, 16, 16, &theme);
            let lit = buf.iter().filter(|&&px| px != 0).count();
            assert!(lit > 10, "expected icon for {kind} to draw pixels, got {lit}");
        }
    }
}
