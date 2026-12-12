//! Frame rendering orchestrator & view-model projections.

use crate::commands::ManagedCommand;
use crate::config::{Config, Theme};
use crate::env_editor::EnvFileEntry;
use crate::git::{GitFilter, GitSnapshot, GitSort};
use crate::history::FuzzyMatch;
use crate::monitor::{ProcessSort, SystemSnapshot};
use crate::servers::Server;
use crate::terminal::grid::{SearchMatch, TerminalGrid};
use crate::ui::chrome::agents_sidebar::{
    AgentsSidebarView, render_agent_context_menu, render_agents_sidebar, sidebar_reserved,
};
use crate::ui::chrome::status_bar::render_status_bar;
use crate::ui::chrome::tab_bar::{render_tab_bar, render_util_tooltip};
use crate::ui::docker_view::{DockerViewState, render_docker_view};
use crate::ui::font::{FontEngine, FontPreset};
use crate::ui::views::commands_render::render_commands_view;
use crate::ui::views::env_render::render_env_view;
use crate::ui::views::git_render::render_git_view;
use crate::ui::views::history_render::render_history_palette;
use crate::ui::views::monitor_render::render_monitor_view;
use crate::ui::views::servers_render::render_servers_view;
use crate::ui::views::settings_render::render_settings_view;
use crate::ui::views::terminal_render::{
    render_completion_popup, render_search_bar, render_terminal_grid,
};
use crate::ui::views::usage_render::render_usage_view;
use crate::ui::widgets::toast::render_toast;
use crate::usage::{TimeRange, UsageReport};

pub use crate::ui::canvas::{Canvas, Rect};
pub use crate::ui::chrome::agents_sidebar::{AGENT_SIDEBAR_W, AgentsSidebarView as AgentsSidebarViewModel};
pub use crate::ui::chrome::tab_bar::{
    CommandRowHitZone, DockerContainerRowHitZone, DockerRowHitZone, EnvFileRowHitZone,
    EnvVarRowHitZone, STATUS_BAR_H, ServerCommandRowHitZone, ServerRowHitZone, TAB_BAR_H,
    TabBarHitZones, UtilButton, badge_label, tab_bar_left_inset, top_reserved,
};
#[cfg(target_os = "macos")]
pub use crate::ui::chrome::tab_bar::{mac_titlebar_strip, set_mac_chrome};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsFontTarget {
    Terminal,
    Commands,
    Docker,
    Monitor,
    Usage,
    Servers,
    Env,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsShortcutTarget {
    Commands,
    Docker,
    Monitor,
    Usage,
    History,
    Servers,
    Env,
}

pub struct SettingsViewState<'a> {
    pub selected: usize,
    pub recording_shortcut: Option<SettingsShortcutTarget>,
    pub error: Option<&'a str>,
    pub scroll: usize,
    pub font_presets: &'a [FontPreset],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandFormField {
    Name,
    Command,
    Directory,
}

pub struct CommandFormView<'a> {
    pub is_edit: bool,
    pub name_input: &'a str,
    pub name_cursor: usize,
    pub command_input: &'a str,
    pub command_cursor: usize,
    pub directory_input: &'a str,
    pub directory_cursor: usize,
    pub active_field: CommandFormField,
    pub error: Option<&'a str>,
}

pub struct CommandsViewState<'a> {
    pub entries: &'a [ManagedCommand],
    pub selected: usize,
    pub scroll: usize,
    pub log_scroll: usize,
    pub form: Option<CommandFormView<'a>>,
    pub cursor_blink_on: bool,
}

/// What a pending in-app delete confirmation (press again within 4s) refers to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerDeleteTarget {
    Server(u64),
    Command(u64),
}

pub struct ServerFormFieldView<'a> {
    pub label: &'static str,
    pub placeholder: &'static str,
    pub text: &'a str,
    pub cursor: usize,
    /// Visual row inside the form card; fields with the same row share its width by `weight`.
    pub row: usize,
    pub weight: i32,
}

pub struct ServerFormView<'a> {
    pub title: &'static str,
    pub submit_label: &'static str,
    pub fields: Vec<ServerFormFieldView<'a>>,
    pub active: usize,
    pub error: Option<&'a str>,
}

pub struct ServersViewState<'a> {
    pub entries: &'a [Server],
    pub selected: usize,
    pub scroll: usize,
    pub cmd_scroll: usize,
    /// Ids of servers that have a live (non-exited) session tab.
    pub connected: &'a [u64],
    pub form: Option<ServerFormView<'a>>,
    pub confirm_delete: Option<ServerDeleteTarget>,
    /// Why `servers.toml` could not be loaded, if it could not.
    pub load_error: Option<&'a str>,
    pub cursor_blink_on: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnvVarField {
    Key,
    Value,
}

pub struct EnvFileFormView<'a> {
    pub is_edit: bool,
    pub name_text: &'a str,
    pub name_cursor: usize,
    pub path_text: &'a str,
    pub path_cursor: usize,
    pub active: usize,
    pub error: Option<&'a str>,
}

pub struct EnvVarRowView<'a> {
    pub key: &'a str,
    pub key_cursor: usize,
    pub value: &'a str,
    pub value_cursor: usize,
}

pub struct EnvViewState<'a> {
    pub entries: &'a [EnvFileEntry],
    pub selected: usize,
    pub file_scroll: usize,
    pub var_scroll: usize,
    pub rows: Vec<EnvVarRowView<'a>>,
    pub duplicate_keys: std::collections::HashSet<String>,
    pub focused_var: Option<(usize, EnvVarField)>,
    pub file_form: Option<EnvFileFormView<'a>>,
    pub confirm_delete_file: Option<u64>,
    pub dirty: bool,
    pub file_existed: bool,
    pub mask_values: bool,
    pub load_error: Option<&'a str>,
    pub file_io_error: Option<&'a str>,
    pub cursor_blink_on: bool,
}

pub struct UsageViewState<'a> {
    pub report: Option<&'a UsageReport>,
    pub scanning: bool,
    pub manual_scanning: bool,
    pub range: TimeRange,
    pub scroll: usize,
}

pub struct MonitorViewState<'a> {
    pub snapshot: Option<&'a SystemSnapshot>,
    pub sort: ProcessSort,
    pub selected: usize,
    pub scroll: usize,
    pub filter: &'a str,
    pub filter_cursor: usize,
    pub visible: &'a [usize],
}

pub struct GitDirsFormView<'a> {
    pub dir_input: &'a str,
    pub dir_cursor: usize,
    pub dir_exists: bool,
    pub error: Option<&'a str>,
}

pub struct GitViewState<'a> {
    pub snapshot: Option<&'a GitSnapshot>,
    pub scanning: bool,
    pub action_running: bool,
    pub filter: GitFilter,
    pub sort: GitSort,
    pub query: &'a str,
    pub query_cursor: usize,
    pub visible: &'a [usize],
    pub selected: usize,
    pub scroll: usize,
    pub cursor_blink_on: bool,
    pub scan_roots: &'a [String],
    pub dirs_form: Option<GitDirsFormView<'a>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HoveredLinkView {
    pub row: usize,
    pub start_col: usize,
    pub end_col: usize,
    pub armed: bool,
    pub is_dir: bool,
    pub is_command: bool,
}

impl TabSummary {
    /// An SSH session tab whose ssh process has ended.
    pub fn disconnected(&self) -> bool {
        self.remote && self.exited
    }
}

pub struct TabSummary {
    pub title: String,
    pub exited: bool,
    /// SSH session tab (opened from the Servers tab).
    pub remote: bool,
    pub has_bell: bool,
    pub confirm_close: bool,
}

pub struct SearchBarView<'a> {
    pub query: &'a str,
    pub cursor: usize,
    pub case_sensitive: bool,
    pub total_matches: usize,
    pub current_match: usize,
    pub cursor_blink_on: bool,
}

pub struct HistoryPaletteView<'a> {
    pub query: &'a str,
    pub results: &'a [FuzzyMatch],
    pub selected: usize,
    pub total_entries: usize,
}


pub fn viewport_bounds(width: usize, height: usize, cfg: &Config) -> (usize, usize, usize, usize) {
    let top = top_reserved(cfg);
    let bottom = if cfg.show_status_bar { STATUS_BAR_H } else { 0 };
    let left = sidebar_reserved(width, cfg);
    let vp_x = left + cfg.padding_x;
    let vp_y = top + cfg.padding_y;
    let vp_w = width.saturating_sub(left + cfg.padding_x * 2);
    let vp_h = height.saturating_sub(top + bottom + cfg.padding_y * 2);
    (vp_x, vp_y, vp_w, vp_h)
}

#[allow(clippy::too_many_arguments)]
pub fn render_frame(
    buf: &mut [u32],
    width: usize,
    height: usize,
    cfg: &Config,
    theme: &Theme,
    font: &mut FontEngine,
    tabs: &[TabSummary],
    active_tab: usize,
    grid: &TerminalGrid,
    selection: Option<((usize, usize), (usize, usize))>,
    search_matches: &[SearchMatch],
    active_match: Option<usize>,
    hovered_link: Option<HoveredLinkView>,
    hovered_cwd_segment: Option<usize>,
    hover_hint: Option<&str>,
    search_bar: Option<&SearchBarView<'_>>,
    renaming_tab: Option<(usize, &str, usize, bool)>,
    cursor_blink_on: bool,
    terminal_cursor_focused: bool,
    history_palette: Option<&HistoryPaletteView<'_>>,
    usage_view: Option<&UsageViewState<'_>>,
    monitor_view: Option<&MonitorViewState<'_>>,
    commands_view: Option<&CommandsViewState<'_>>,
    servers_view: Option<&ServersViewState<'_>>,
    env_view: Option<&EnvViewState<'_>>,
    settings_view: Option<&SettingsViewState<'_>>,
    docker_view: Option<&DockerViewState<'_>>,
    git_view: Option<&GitViewState<'_>>,
    active_commands_count: usize,
    docker_running: Option<usize>,
    git_dirty_count: usize,
    agents_sidebar: Option<&AgentsSidebarView<'_>>,
    agents_waiting_count: usize,
    toast: Option<&str>,
    hovered_util: Option<UtilButton>,
) -> TabBarHitZones {
    let mut canvas = Canvas::new(buf, width, height);
    canvas.clear(theme.bg);

    let mut hit_zones = if cfg.show_tab_bar {
        render_tab_bar(
            &mut canvas,
            width,
            theme,
            font,
            tabs,
            active_tab,
            usage_view.is_some(),
            monitor_view.is_some(),
            commands_view.is_some(),
            servers_view.is_some(),
            env_view.is_some(),
            settings_view.is_some(),
            docker_view.is_some(),
            git_view.is_some(),
            active_commands_count,
            docker_running,
            git_dirty_count,
            cfg.show_agents_sidebar,
            agents_waiting_count,
            renaming_tab,
        )
    } else {
        let strip = top_reserved(cfg) as i32;
        if strip > 0 {
            canvas.fill_rect(0, 0, width as i32, strip, theme.surface);
        }
        TabBarHitZones::empty()
    };

    if let Some(sv) = settings_view {
        render_settings_view(&mut canvas, width, height, cfg, theme, font, sv, &mut hit_zones);
    } else if let Some(dv) = docker_view {
        render_docker_view(&mut canvas, width, height, cfg, theme, font, dv, &mut hit_zones);
    } else if let Some(gv) = git_view {
        render_git_view(&mut canvas, width, height, cfg, theme, font, gv, &mut hit_zones);
    } else if let Some(cv) = commands_view {
        render_commands_view(&mut canvas, width, height, cfg, theme, font, cv, &mut hit_zones);
    } else if let Some(sv) = servers_view {
        render_servers_view(&mut canvas, width, height, cfg, theme, font, sv, &mut hit_zones);
    } else if let Some(ev) = env_view {
        render_env_view(&mut canvas, width, height, cfg, theme, font, ev, &mut hit_zones);
    } else if let Some(mv) = monitor_view {
        render_monitor_view(&mut canvas, width, height, cfg, theme, font, mv, &mut hit_zones);
    } else if let Some(uv) = usage_view {
        render_usage_view(&mut canvas, width, height, cfg, theme, font, uv, &mut hit_zones);
    } else {
        if let Some(av) = agents_sidebar {
            render_agents_sidebar(&mut canvas, width, height, cfg, theme, font, av, &mut hit_zones);
        }
        let (vp_x, vp_y, vp_w, vp_h) = viewport_bounds(width, height, cfg);
        render_terminal_grid(
            &mut canvas,
            vp_x,
            vp_y,
            vp_w,
            vp_h,
            cfg,
            theme,
            font,
            grid,
            selection,
            search_matches,
            active_match,
            hovered_link,
            cursor_blink_on,
            terminal_cursor_focused,
        );

        // Floating Tab Completion Popup (right below cursor)
        if history_palette.is_none() && search_bar.is_none() {
            if let Some(ref popup) = grid.completion_popup {
                render_completion_popup(
                    &mut canvas,
                    width,
                    height,
                    vp_x,
                    vp_y,
                    theme,
                    font,
                    grid,
                    popup,
                );
            }
        }

        if let Some(sb) = search_bar {
            render_search_bar(&mut canvas, width, vp_y, theme, font, sb, &mut hit_zones);
        }
    }

    if cfg.show_status_bar {
        render_status_bar(
            &mut canvas,
            width,
            height,
            cfg,
            theme,
            font,
            grid,
            &mut hit_zones,
            hovered_cwd_segment,
            hover_hint,
        );
    }

    // Floating agent card right-click context menu (above sidebar, terminal, and status bar)
    if hit_zones.agents_sidebar_area.is_some() {
        if let Some(av) = agents_sidebar {
            render_agent_context_menu(&mut canvas, width, height, theme, font, av, &mut hit_zones);
        }
    }

    // Floating fuzzy history palette
    if let Some(pal) = history_palette {
        render_history_palette(&mut canvas, width, height, theme, font, pal);
    }

    // Toast notification (bottom-right)
    if let Some(msg) = toast {
        render_toast(&mut canvas, width, height, cfg, theme, font, msg);
    }

    if cfg.show_tab_bar {
        if let Some(which) = hovered_util {
            render_util_tooltip(&mut canvas, width, cfg, theme, font, &hit_zones, which);
        }
    }

    hit_zones
}
