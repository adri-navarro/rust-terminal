//! Window lifecycle, `winit` event loop, and view routing.

use crate::agents::{
    AgentEntry, AgentSource, ApprovalDecision, ApprovalEvent, ApprovalServer, PendingApproval,
    TabProbeInput, scan_agents, shorten_cwd, stop_agent_pid,
};
use crate::commands::{CommandEvent, expand_directory};
use crate::config::{Config, Theme};
use crate::docker::{CONTAINER_JOB_ID, ComposeAction, DockerEvent, RunningContainer, find_compose_file, reselect};
use crate::git::{GitActionResult, GitSnapshot, GithubRepoInfo};
use crate::history::HistoryStore;
use crate::markdown::is_markdown_path;
use crate::servers::ServerInspection;
use crate::terminal::TerminalTab;
use crate::terminal::grid::ClickTarget;
use crate::ui::chrome::agents_sidebar::{
    AgentContextAction, AgentContextMenu, AgentsSidebarState, AgentsSidebarView,
    clamp_sidebar_width,
};
use crate::ui::docker_view::{DockerFocus, DockerFormView, DockerViewState};
use crate::ui::font::{FontEngine, FontPreset, available_font_presets};
use crate::ui::key_encoding::{encode_mouse_wheel, matches_configured_shortcut};
use crate::panel::{PanelServerHandle, PanelService};
use crate::ui::panel_bridge::GuiPanelBridge;
use crate::ui::renderer::{
    CommandFormField, CommandFormView, CommandsViewState, GitDirsFormView, GitViewState,
    HistoryPaletteView, HoveredLinkView, MarkdownViewState, MonitorViewState, STATUS_BAR_H,
    SearchBarView, ServersViewState, SettingsViewState, TabBarHitZones, TabSummary, UsageViewState,
    UtilButton, render_frame, top_reserved, viewport_bounds,
};
use crate::ui::text_input::TextInput;
use crate::ui::views::commands_ctrl::{CommandFormMode, CommandsTabState};
use crate::ui::views::docker_ctrl::{DockerFormMode, DockerTabState};
use crate::ui::views::servers_ctrl::{ServersTabState, connected_server_ids};
use crate::ui::views::git_ctrl::GitTabState;
use crate::ui::views::history_ctrl::HistoryPaletteState;
use crate::ui::views::markdown_ctrl::{MarkdownViewerState, shorten_md_path};
use crate::ui::views::monitor_ctrl::MonitorTabState;
use crate::ui::views::search_ctrl::SearchState;
use crate::ui::views::settings_ctrl::{SettingsTabState, settings_max_scroll};
use crate::ui::views::usage_ctrl::UsageTabState;
use crate::ui::widgets::text_input_key::{TextInputOutcome, apply_text_input_key};
use crate::usage::UsageReport;
use arboard::Clipboard;
use softbuffer::{Context, Surface};
use std::num::NonZeroU32;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{Key, ModifiersState, NamedKey, PhysicalKey};
use winit::window::{CursorIcon, Window, WindowId};

#[derive(Debug)]
pub enum UserEvent {
    PtyWake,
    UsageUpdated(UsageReport),
    CommandEvent(CommandEvent),
    Docker(DockerEvent),
    DockerContainers(Result<Vec<RunningContainer>, String>),
    DockerContainerStopped {
        id: String,
        name: String,
        result: Result<(), String>,
    },
    GitUpdated(GitSnapshot),
    GitGithubUpdated {
        gh_available: bool,
        gh_authenticated: bool,
        info: std::collections::HashMap<String, GithubRepoInfo>,
    },
    GitActionFinished(GitActionResult),
    AgentsUpdated(Vec<AgentEntry>),
    AgentStopped {
        pid: u32,
        name: String,
        result: Result<(), String>,
    },
    ApprovalRequested(PendingApproval),
    ApprovalDismissed(String),
    ServerInspected {
        server_id: u64,
        result: Result<ServerInspection, String>,
    },
    ServerEnvLoaded {
        server_id: u64,
        path: String,
        result: Result<String, String>,
    },
    ServerEnvSaved {
        server_id: u64,
        path: String,
        result: Result<(), String>,
    },
    PanelResolveApproval {
        id: String,
        decision: ApprovalDecision,
    },
    PanelRunInTerminal {
        command: String,
        directory: Option<String>,
    },
    PanelFocusTab {
        index: usize,
    },
    PanelSendTabInput {
        index: usize,
        bytes: Vec<u8>,
    },
}


pub struct AppOptions {
    pub shell_override: Option<String>,
    pub theme_override: Option<String>,
}

/// How long a first press stays armed waiting for the confirming second press
/// (tab close with a running process, Servers delete).
pub(crate) const CONFIRM_WINDOW: Duration = Duration::from_secs(4);

pub(crate) struct TerminalApp {
    pub(crate) proxy: EventLoopProxy<UserEvent>,
    pub(crate) cfg: Config,
    pub(crate) theme: Theme,
    pub(crate) font: FontEngine,
    pub(crate) font_presets: Vec<FontPreset>,
    pub(crate) history: HistoryStore,
    pub(crate) clipboard: Option<Clipboard>,

    pub(crate) window: Option<Rc<Window>>,
    pub(crate) surface: Option<Surface<Rc<Window>, Rc<Window>>>,
    /// Current display HiDPI scale factor (e.g. `2.0` on macOS Retina).
    pub(crate) scale_factor: f64,
    /// Physical framebuffer dimensions passed to `softbuffer`.
    pub(crate) phys_w: usize,
    pub(crate) phys_h: usize,
    /// Logical window dimensions used by layout, hit-testing, and terminal grid sizing.
    pub(crate) win_w: usize,
    pub(crate) win_h: usize,

    pub(crate) tabs: Vec<TerminalTab>,
    pub(crate) active_tab: usize,
    pub(crate) hit_zones: TabBarHitZones,
    pub(crate) hovered_util: Option<UtilButton>,

    pub(crate) modifiers: ModifiersState,
    pub(crate) cursor_pos: (f64, f64),
    pub(crate) selecting: bool,
    pub(crate) selection_pending_copy: bool,
    pub(crate) last_click: Instant,
    #[cfg(target_os = "macos")]
    pub(crate) titlebar_last_click: Option<(Instant, f64, f64)>,
    pub(crate) click_count: u8,

    pub(crate) palette: HistoryPaletteState,
    pub(crate) search: SearchState,
    pub(crate) usage: UsageTabState,
    pub(crate) monitor: MonitorTabState,
    pub(crate) commands: CommandsTabState,
    pub(crate) servers: ServersTabState,
    pub(crate) settings: SettingsTabState,
    pub(crate) docker: DockerTabState,
    pub(crate) git: GitTabState,
    pub(crate) markdown: MarkdownViewerState,
    pub(crate) agents_sidebar: AgentsSidebarState,
    pub(crate) approval_server: Option<ApprovalServer>,
    pub(crate) panel_bridge: Arc<GuiPanelBridge>,
    pub(crate) panel_service: Option<Arc<PanelService>>,
    pub(crate) panel_server: Option<PanelServerHandle>,
    pub(crate) panel_error: Option<String>,
    pub(crate) resizing_agents_sidebar: bool,
    pub(crate) hovered_agents_resize: bool,
    pub(crate) toast: Option<(String, Instant)>,

    pub(crate) hovered_link: Option<(usize, usize, usize, ClickTarget)>,
    pub(crate) hovered_cell: Option<(usize, usize)>,
    pub(crate) hovered_cwd_segment: Option<usize>,
    pub(crate) hovered_armed: bool,
    pub(crate) scroll_pixel_accum: f64,
    pub(crate) tab_rename: Option<(usize, TextInput)>,
    pub(crate) tab_last_click: Option<(usize, Instant)>,
    pub(crate) dragging_tab: Option<(usize, f64, bool)>,
    pub(crate) pending_close_tab: Option<(usize, Instant)>,

    pub(crate) window_focused: bool,
    pub(crate) cursor_blink_on: bool,
    pub(crate) last_blink: Instant,
    pub(crate) last_input: Instant,
    pub(crate) last_window_title: String,
    pub(crate) pty_wake_pending: Arc<AtomicBool>,
}


impl TerminalApp {
    pub(crate) fn new(proxy: EventLoopProxy<UserEvent>, opts: AppOptions) -> Result<Self, String> {
        let mut cfg = Config::load();
        if let Some(sh) = opts.shell_override {
            cfg.shell = Some(sh);
        }
        if let Some(th) = opts.theme_override {
            cfg.theme = th;
        }
        let theme = Theme::by_name(&cfg.theme);
        let font = FontEngine::new(cfg.font_path.as_deref(), cfg.font_size, cfg.line_height)?;
        let font_presets = available_font_presets();
        let history = HistoryStore::load();
        let clipboard = Clipboard::new().ok();

        // Pre-warm the Usage cache in the background shortly after startup so opening the
        // Usage tab is instantaneous even on the first visit.
        let prewarm_proxy = proxy.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(250));
            let report = crate::usage::scan_local_usage();
            let _ = prewarm_proxy.send_event(UserEvent::UsageUpdated(report));
        });

        let approval_proxy = proxy.clone();
        let approval_server = ApprovalServer::start(move |ev| match ev {
            ApprovalEvent::Requested(req) => {
                let _ = approval_proxy.send_event(UserEvent::ApprovalRequested(req));
            }
            ApprovalEvent::Dismissed(id) => {
                let _ = approval_proxy.send_event(UserEvent::ApprovalDismissed(id));
            }
        });

        let panel_bridge = GuiPanelBridge::new(proxy.clone());

        let mut app = Self {
            proxy,
            cfg,
            theme,
            font,
            font_presets,
            history,
            clipboard,
            window: None,
            surface: None,
            scale_factor: 1.0,
            phys_w: 1120,
            phys_h: 700,
            win_w: 1120,
            win_h: 700,
            tabs: Vec::new(),
            active_tab: 0,
            hit_zones: TabBarHitZones::empty(),
            hovered_util: None,
            modifiers: ModifiersState::empty(),
            cursor_pos: (0.0, 0.0),
            selecting: false,
            selection_pending_copy: false,
            last_click: Instant::now(),
            #[cfg(target_os = "macos")]
            titlebar_last_click: None,
            click_count: 0,
            palette: HistoryPaletteState::new(),
            search: SearchState::new(),
            usage: UsageTabState::new(),
            monitor: MonitorTabState::new(),
            commands: CommandsTabState::new(),
            servers: ServersTabState::new(),
            settings: SettingsTabState::new(),
            docker: DockerTabState::new(),
            git: GitTabState::new(),
            markdown: MarkdownViewerState::new(),
            agents_sidebar: AgentsSidebarState::new(),
            approval_server,
            panel_bridge,
            panel_service: None,
            panel_server: None,
            panel_error: None,
            resizing_agents_sidebar: false,
            hovered_agents_resize: false,
            toast: None,
            hovered_link: None,
            hovered_cell: None,
            hovered_cwd_segment: None,
            hovered_armed: false,
            scroll_pixel_accum: 0.0,
            tab_rename: None,
            tab_last_click: None,
            dragging_tab: None,
            pending_close_tab: None,
            window_focused: true,
            cursor_blink_on: true,
            last_blink: Instant::now(),
            last_input: Instant::now(),
            last_window_title: "itsadri-terminal".to_string(),
            pty_wake_pending: Arc::new(AtomicBool::new(false)),
        };
        app.sync_panel_server();
        Ok(app)
    }

    pub(crate) fn grid_dims(&self) -> (usize, usize) {
        let (_, _, vp_w, vp_h) = viewport_bounds(self.win_w, self.win_h, &self.cfg);
        let cols = (vp_w / self.font.cell_w.max(1)).max(10);
        let rows = (vp_h / self.font.cell_h.max(1)).max(4);
        (cols, rows)
    }

    /// Callback a PTY reader thread calls to ask the event loop for a redraw (coalesced).
    pub(crate) fn pty_wake_fn(&self) -> impl Fn() + Send + 'static {
        let proxy = self.proxy.clone();
        let wake_pending = Arc::clone(&self.pty_wake_pending);
        move || {
            if !wake_pending.swap(true, Ordering::AcqRel) {
                let _ = proxy.send_event(UserEvent::PtyWake);
            }
        }
    }

    pub(crate) fn spawn_tab(&mut self, cwd: Option<PathBuf>) -> bool {
        let (cols, rows) = self.grid_dims();
        let approval_sock = self
            .approval_server
            .as_ref()
            .map(|s| s.socket_path().to_path_buf());
        match TerminalTab::spawn(
            cols,
            rows,
            self.cfg.scrollback_lines,
            self.cfg.shell.as_deref(),
            cwd.as_deref(),
            approval_sock.as_deref(),
            self.pty_wake_fn(),
        ) {
            Ok(tab) => {
                self.tabs.push(tab);
                self.active_tab = self.tabs.len() - 1;
                self.request_redraw();
                true
            }
            Err(e) => {
                self.show_toast(format!("Tab error: {e}"));
                false
            }
        }
    }

    pub(crate) fn select_tab(&mut self, idx: usize) {
        if idx >= self.tabs.len() {
            return;
        }
        self.active_tab = idx;
        self.agents_sidebar.mark_tab_seen(idx);
        if let Some(tab) = self.tabs.get_mut(idx) {
            tab.has_bell = false;
            if let Ok(mut g) = tab.grid.lock() {
                g.bell_rung = false;
            }
        }
        self.pending_close_tab = None;
        self.hovered_link = None;
        self.hovered_cell = None;
        self.hovered_cwd_segment = None;
        self.hovered_armed = false;
        if self.search.open {
            self.refresh_search(true);
        }
        self.request_redraw();
    }

    pub(crate) fn start_tab_rename(&mut self, idx: usize) {
        let Some(tab) = self.tabs.get(idx) else {
            return;
        };
        let initial = tab.custom_title.clone().unwrap_or_else(|| {
            tab.grid
                .lock()
                .map(|g| g.title.clone())
                .unwrap_or_default()
        });
        let mut input = TextInput::new();
        input.set(initial);
        self.tab_rename = Some((idx, input));
        self.last_input = Instant::now();
        self.cursor_blink_on = true;
        self.request_redraw();
    }

    pub(crate) fn commit_tab_rename(&mut self) {
        if let Some((idx, input)) = self.tab_rename.take() {
            if let Some(tab) = self.tabs.get_mut(idx) {
                let trimmed = input.as_str().trim();
                tab.custom_title = if trimmed.is_empty() {
                    None
                } else {
                    Some(trimmed.to_string())
                };
            }
            self.request_redraw();
        }
    }

    pub(crate) fn handle_tab_rename_key(&mut self, key: &Key, text: Option<&str>) {
        let ctrl = self.modifiers.control_key();
        let cmd = self.cmd_or_ctrl();
        let shift = self.modifiers.shift_key();
        let alt = self.modifiers.alt_key();

        match key {
            Key::Named(NamedKey::Enter) => {
                self.commit_tab_rename();
                return;
            }
            Key::Named(NamedKey::Escape) => {
                self.tab_rename = None;
                self.request_redraw();
                return;
            }
            Key::Character(c) if cmd && !alt && !shift && c.eq_ignore_ascii_case("v") => {
                self.paste_clipboard();
                return;
            }
            _ => {}
        }

        let super_held = self.super_held();
        if let Some((_, ref mut input)) = self.tab_rename {
            let outcome = apply_text_input_key(input, key, text, ctrl, alt, super_held);
            if outcome != TextInputOutcome::Unhandled {
                self.last_input = Instant::now();
                self.cursor_blink_on = true;
                self.request_redraw();
            }
        }
    }

    pub(crate) fn is_terminal_visible(&self) -> bool {
        !self.palette.open
            && !self.usage.open
            && !self.monitor.open
            && !self.commands.open
            && !self.servers.open
            && !self.settings.open
            && !self.docker.open
            && !self.git.open
            && !self.markdown.open
    }

    pub(crate) fn terminal_cursor_focused(&self) -> bool {
        self.window_focused
            && self.is_terminal_visible()
            && self.tab_rename.is_none()
            && !self.search.open
            && self.agents_sidebar.context_menu.is_none()
            && self.tabs.get(self.active_tab).is_some_and(|t| !t.is_exited())
    }

    pub(crate) fn is_target_armed(&self, target: &ClickTarget) -> bool {
        match target {
            ClickTarget::Directory(_) => self.cmd_or_ctrl() || self.modifiers.alt_key(),
            ClickTarget::File(p) if is_markdown_path(p) => {
                self.cmd_or_ctrl() || self.modifiers.alt_key()
            }
            ClickTarget::Url(_) | ClickTarget::File(_) => self.cmd_or_ctrl(),
            ClickTarget::Command(_) => true,
        }
    }

    pub(crate) fn update_hovered_link(&mut self) {
        let (px, py) = self.cursor_pos;

        // Check status bar CWD breadcrumb hover first.
        let new_cwd_seg = if self.cfg.show_status_bar
            && !self.palette.open
            && (py as usize) >= self.win_h.saturating_sub(STATUS_BAR_H)
        {
            self.hit_zones
                .status_cwd_segments
                .iter()
                .position(|(_, r)| r.contains(px, py))
        } else {
            None
        };

        let new_link = if new_cwd_seg.is_none() && self.is_terminal_visible() {
            let cell = self.pixel_to_cell(px, py);
            if cell != self.hovered_cell {
                self.hovered_cell = cell;
                cell.and_then(|(row, col)| {
                    let tab = self.tabs.get(self.active_tab)?;
                    let cwd = tab.cwd_path();
                    let g = tab.grid.lock().ok()?;
                    let (s, e, target) = g.link_or_path_at(row, col, cwd.as_deref())?;
                    Some((row, s, e, target))
                })
            } else {
                self.hovered_link.clone()
            }
        } else {
            self.hovered_cell = None;
            None
        };

        let new_armed = new_cwd_seg.is_some()
            || new_link
                .as_ref()
                .is_some_and(|(_, _, _, target)| self.is_target_armed(target));

        let changed = new_link != self.hovered_link
            || new_cwd_seg != self.hovered_cwd_segment
            || new_armed != self.hovered_armed;

        if changed {
            if new_armed != self.hovered_armed
                && !self.resizing_agents_sidebar
                && !self.hovered_agents_resize
            {
                if let Some(ref win) = self.window {
                    win.set_cursor(if new_armed {
                        CursorIcon::Pointer
                    } else {
                        CursorIcon::Default
                    });
                }
            }
            self.hovered_link = new_link;
            self.hovered_cwd_segment = new_cwd_seg;
            self.hovered_armed = new_armed;
            self.request_redraw();
        }
    }

    pub(crate) fn open_path(&mut self, path: &std::path::Path) {
        #[cfg(target_os = "macos")]
        let prog = "open";
        #[cfg(not(target_os = "macos"))]
        let prog = "xdg-open";

        match Command::new(prog)
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(_) => {
                let short = truncate_tail(&path.to_string_lossy(), 48);
                self.show_toast(format!("Opened {short}"));
            }
            Err(e) => {
                self.show_toast(format!("Failed to open path: {e}"));
            }
        }
    }

    pub(crate) fn cd_to_path(&mut self, path: &std::path::Path) {
        if self.tabs.get(self.active_tab).is_some_and(|t| t.is_disconnected_remote()) {
            return;
        }
        let cmd = format!("cd {}\r", shell_escape_path(path));
        if let Some(tab) = self.tabs.get_mut(self.active_tab) {
            if let Ok(mut g) = tab.grid.lock() {
                g.reset_scroll();
            }
            tab.write_bytes(cmd.as_bytes());
        }
        self.hovered_cell = None;
        self.last_input = Instant::now();
        self.cursor_blink_on = true;
        let short = truncate_tail(&path.to_string_lossy(), 48);
        self.show_toast(format!("cd {short}"));
        self.request_redraw();
    }

    pub(crate) fn open_command_in_new_tab(&mut self, cmd: &str) {
        let cwd = self.tabs.get(self.active_tab).and_then(|t| t.cwd_path());
        if !self.spawn_tab(cwd) {
            return;
        }
        if let Some(tab) = self.tabs.get_mut(self.active_tab) {
            tab.write_bytes(cmd.as_bytes());
        }
        self.hovered_link = None;
        self.hovered_cell = None;
        self.hovered_armed = false;
        self.last_input = Instant::now();
        self.cursor_blink_on = true;
        let short = truncate_tail(cmd, 48);
        self.show_toast(format!("New tab: {short}"));
        self.request_redraw();
    }

    pub(crate) fn copy_command(&mut self, cmd: &str) {
        if self.set_clipboard_text(cmd) {
            let short = truncate_tail(cmd, 48);
            self.show_toast(format!("Copied: {short}"));
        }
    }
}

fn hover_action_hint(
    hovered_cwd_segment: Option<usize>,
    hovered_target: Option<&ClickTarget>,
    is_alt_screen: bool,
) -> Option<&'static str> {
    #[cfg(target_os = "macos")]
    const DIR_HINT: &str = "⌘+click to cd  ·  ⌥+click to reveal";
    #[cfg(not(target_os = "macos"))]
    const DIR_HINT: &str = "Ctrl+click to cd  ·  Alt+click to reveal";

    #[cfg(target_os = "macos")]
    const DIR_ALT_HINT: &str = "⌘+click to reveal";
    #[cfg(not(target_os = "macos"))]
    const DIR_ALT_HINT: &str = "Ctrl+click to reveal";

    #[cfg(target_os = "macos")]
    const OPEN_HINT: &str = "⌘+click to open";
    #[cfg(not(target_os = "macos"))]
    const OPEN_HINT: &str = "Ctrl+click to open";

    #[cfg(target_os = "macos")]
    const MD_HINT: &str = "⌘+click to view  ·  ⌥+click to open";
    #[cfg(not(target_os = "macos"))]
    const MD_HINT: &str = "Ctrl+click to view  ·  Alt+click to open";

    #[cfg(target_os = "macos")]
    const CMD_HINT: &str = "Click to copy  ·  ⌘+click to open in new tab";
    #[cfg(not(target_os = "macos"))]
    const CMD_HINT: &str = "Click to copy  ·  Ctrl+click to open in new tab";

    #[cfg(target_os = "macos")]
    const CWD_HINT: &str = "Click to cd  ·  ⌥+click to reveal";
    #[cfg(not(target_os = "macos"))]
    const CWD_HINT: &str = "Click to cd  ·  Alt+click to reveal";

    if hovered_cwd_segment.is_some() {
        return Some(if is_alt_screen { DIR_ALT_HINT } else { CWD_HINT });
    }
    match hovered_target {
        Some(ClickTarget::Directory(_)) => {
            Some(if is_alt_screen { DIR_ALT_HINT } else { DIR_HINT })
        }
        Some(ClickTarget::File(p)) if is_markdown_path(p) => Some(MD_HINT),
        Some(ClickTarget::Url(_) | ClickTarget::File(_)) => Some(OPEN_HINT),
        Some(ClickTarget::Command(_)) => Some(CMD_HINT),
        None => None,
    }
}

impl TerminalApp {

    pub(crate) fn open_url(&mut self, url: &str) {
        #[cfg(target_os = "macos")]
        let prog = "open";
        #[cfg(not(target_os = "macos"))]
        let prog = "xdg-open";

        match Command::new(prog)
            .arg(url)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(_) => {
                let short = if url.len() > 48 {
                    format!("{}…", &url[..47])
                } else {
                    url.to_string()
                };
                self.show_toast(format!("Opened {short}"));
            }
            Err(e) => {
                self.show_toast(format!("Failed to open link: {e}"));
            }
        }
    }

    pub(crate) fn accumulate_scroll_lines(
        &mut self,
        delta: MouseScrollDelta,
        px_per_line: f64,
        line_mult: f32,
    ) -> isize {
        match delta {
            MouseScrollDelta::LineDelta(_, y) => {
                self.scroll_pixel_accum = 0.0;
                (y * line_mult).round() as isize
            }
            MouseScrollDelta::PixelDelta(p) => {
                // Reset accumulator on direction reversal so scroll feels immediate.
                if (p.y > 0.0 && self.scroll_pixel_accum < 0.0)
                    || (p.y < 0.0 && self.scroll_pixel_accum > 0.0)
                {
                    self.scroll_pixel_accum = 0.0;
                }
                self.scroll_pixel_accum += p.y;
                let whole = (self.scroll_pixel_accum / px_per_line).trunc() as isize;
                if whole != 0 {
                    self.scroll_pixel_accum -= (whole as f64) * px_per_line;
                }
                whole
            }
        }
    }

    pub(crate) fn close_tab(&mut self, idx: usize, event_loop: &ActiveEventLoop) {
        if idx >= self.tabs.len() {
            return;
        }
        // Guard against accidentally closing a tab with a running foreground process.
        let confirmed = self
            .pending_close_tab
            .is_some_and(|(pidx, t)| pidx == idx && t.elapsed() < CONFIRM_WINDOW);
        // A live SSH session always asks first, even when the remote side is idle.
        let live_remote = self.tabs[idx].is_live_remote();
        if !confirmed && (live_remote || self.tabs[idx].has_foreground_child()) {
            self.pending_close_tab = Some((idx, Instant::now()));
            self.show_toast(if live_remote {
                "SSH session open — close again to confirm"
            } else {
                "Process running — close again to confirm"
            });
            return;
        }
        self.pending_close_tab = None;
        if self.tab_rename.as_ref().is_some_and(|(ridx, _)| *ridx == idx) {
            self.tab_rename = None;
        }
        self.tabs.remove(idx);
        if self.tabs.is_empty() {
            event_loop.exit();
            return;
        }
        if self.active_tab >= self.tabs.len() {
            self.active_tab = self.tabs.len() - 1;
        }
        if self.search.open {
            self.refresh_search(true);
        }
        self.request_redraw();
    }

    pub(crate) fn resize_all_tabs(&mut self) {
        let (cols, rows) = self.grid_dims();
        for tab in &self.tabs {
            tab.resize(cols, rows);
        }
    }

    pub(crate) fn show_toast(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), Instant::now()));
        self.request_redraw();
    }

    /// Which utility icon button, if any, is under the given pixel position.
    pub(crate) fn util_button_at(&self, px: f64, py: f64) -> Option<UtilButton> {
        let z = &self.hit_zones;
        [
            (UtilButton::AgentsSidebar, z.agents_sidebar_btn),
            (UtilButton::Settings, z.settings_btn),
            (UtilButton::Usage, z.usage_btn),
            (UtilButton::Monitor, z.monitor_btn),
            (UtilButton::Docker, z.docker_btn),
            (UtilButton::Commands, z.commands_btn),
            (UtilButton::Servers, z.servers_btn),
            (UtilButton::Git, z.git_btn),
        ]
        .into_iter()
        .find(|(_, r)| r.is_some_and(|r| r.contains(px, py)))
        .map(|(b, _)| b)
    }

    pub(crate) fn request_redraw(&self) {
        if let Some(ref win) = self.window {
            win.request_redraw();
        }
    }

    pub(crate) fn pixel_to_cell(&self, px: f64, py: f64) -> Option<(usize, usize)> {
        let (vp_x, vp_y, _, _) = viewport_bounds(self.win_w, self.win_h, &self.cfg);
        let x = px as isize - vp_x as isize;
        let y = py as isize - vp_y as isize;
        if x < 0 || y < 0 {
            return None;
        }
        let col = (x as usize) / self.font.cell_w.max(1);
        let row = (y as usize) / self.font.cell_h.max(1);
        let (cols, rows) = self.grid_dims();
        Some((row.min(rows - 1), col.min(cols - 1)))
    }


    pub(crate) fn adjust_font_size(&mut self, delta: f32) {
        let next = if delta == 0.0 {
            self.cfg.font_size
        } else {
            (self.font.size + delta).clamp(9.0, 32.0)
        };
        self.font.set_size(next, self.cfg.line_height);
        self.resize_all_tabs();
        self.show_toast(format!("Font size: {}px", self.font.size.round() as i32));
    }

    pub(crate) fn cycle_theme(&mut self) {
        let next = Theme::next_name(self.theme.name);
        self.theme = Theme::by_name(next);
        self.cfg.theme = next.to_string();
        let _ = self.cfg.save();
        self.show_toast(format!("Theme: {next}"));
    }

    pub(crate) fn reload_config(&mut self) {
        self.cfg = Config::load();
        self.theme = Theme::by_name(&self.cfg.theme);
        if let Ok(mut new_font) = FontEngine::new(
            self.cfg.font_path.as_deref(),
            self.cfg.font_size,
            self.cfg.line_height,
        ) {
            new_font.set_scale(self.scale_factor as f32, self.cfg.line_height);
            self.font = new_font;
        }
        self.resize_all_tabs();
        self.sync_panel_server();
        self.show_toast("Reloaded config.toml");
    }


    pub(crate) fn toggle_usage_tab(&mut self) {
        self.usage.open = !self.usage.open;
        if self.usage.open {
            self.palette.open = false;
            self.monitor.open = false;
            self.commands.open = false;
            self.servers.open = false;
            self.settings.close();
            self.docker.open = false;
            self.git.open = false;
            self.markdown.open = false;
            let stale = self
                .usage
                .last_scan
                .map(|t| t.elapsed() >= Duration::from_secs(5))
                .unwrap_or(true);
            if self.usage.report.is_none() || stale {
                self.trigger_usage_scan(false);
            }
        }
        self.request_redraw();
    }

    pub(crate) fn toggle_monitor_tab(&mut self) {
        self.monitor.open = !self.monitor.open;
        if self.monitor.open {
            self.palette.open = false;
            self.usage.open = false;
            self.commands.open = false;
            self.servers.open = false;
            self.settings.close();
            self.docker.open = false;
            self.git.open = false;
            self.markdown.open = false;
            self.monitor.refresh();
        }
        self.request_redraw();
    }

    pub(crate) fn toggle_commands_tab(&mut self) {
        self.commands.open = !self.commands.open;
        if self.commands.open {
            self.palette.open = false;
            self.usage.open = false;
            self.monitor.open = false;
            self.settings.close();
            self.docker.open = false;
            self.git.open = false;
            self.servers.open = false;
            self.markdown.open = false;
            self.commands.clamp_selection();
        }
        self.request_redraw();
    }

    pub(crate) fn toggle_servers_tab(&mut self) {
        self.servers.open = !self.servers.open;
        if self.servers.open {
            self.palette.open = false;
            self.usage.open = false;
            self.monitor.open = false;
            self.commands.open = false;
            self.settings.close();
            self.docker.open = false;
            self.git.open = false;
            self.markdown.open = false;
            self.servers.pending_delete = None;
            self.servers.clamp_selection();
            if let Some(err) = self.servers.manager.load_error.clone() {
                self.show_toast(format!("Could not read servers.toml: {err}"));
            }
            self.maybe_auto_inspect_selected_server();
        }
        self.request_redraw();
    }

    pub(crate) fn toggle_settings_tab(&mut self) {
        self.settings.open = !self.settings.open;
        self.settings.recording_shortcut = None;
        self.settings.error = None;
        if self.settings.open {
            self.palette.open = false;
            self.usage.open = false;
            self.monitor.open = false;
            self.commands.open = false;
            self.servers.open = false;
            self.docker.open = false;
            self.git.open = false;
            self.markdown.open = false;
        }
        self.request_redraw();
    }

    pub(crate) fn toggle_docker_tab(&mut self) {
        self.docker.open = !self.docker.open;
        if self.docker.open {
            self.palette.open = false;
            self.usage.open = false;
            self.monitor.open = false;
            self.commands.open = false;
            self.servers.open = false;
            self.settings.close();
            self.git.open = false;
            self.markdown.open = false;
            self.trigger_container_scan();
        }
        self.request_redraw();
    }

    pub(crate) fn toggle_git_tab(&mut self) {
        self.git.open = !self.git.open;
        if self.git.open {
            self.palette.open = false;
            self.usage.open = false;
            self.monitor.open = false;
            self.commands.open = false;
            self.servers.open = false;
            self.settings.close();
            self.docker.open = false;
            self.markdown.open = false;
            let stale = self
                .git
                .last_scan
                .map(|t| t.elapsed() >= Duration::from_secs(10))
                .unwrap_or(true);
            if self.git.snapshot.is_none() || stale {
                self.trigger_git_scan(true);
            }
        }
        self.request_redraw();
    }

    pub(crate) fn toggle_agents_sidebar(&mut self) {
        self.agents_sidebar.context_menu = None;
        self.cfg.show_agents_sidebar = !self.cfg.show_agents_sidebar;
        let _ = self.cfg.save();
        if self.cfg.show_agents_sidebar {
            self.palette.open = false;
            self.usage.open = false;
            self.monitor.open = false;
            self.commands.open = false;
            self.servers.open = false;
            self.settings.close();
            self.docker.open = false;
            self.git.open = false;
            self.markdown.open = false;
            if !self.agents_sidebar.scanning {
                self.trigger_agents_scan();
            }
        }
        self.resize_all_tabs();
        self.request_redraw();
    }

    pub(crate) fn trigger_agents_scan(&mut self) {
        if self.agents_sidebar.scanning {
            return;
        }
        self.agents_sidebar.scanning = true;
        let probes: Vec<TabProbeInput> = self
            .tabs
            .iter()
            .enumerate()
            .map(|(idx, tab)| {
                let (title, cwd, screen_tail, last_notification) = tab
                    .grid
                    .lock()
                    .map(|g| {
                        let t = tab.custom_title.clone().unwrap_or_else(|| g.title.clone());
                        (
                            t,
                            g.cwd.clone(),
                            g.screen_tail_text(16),
                            g.last_notification.clone(),
                        )
                    })
                    .unwrap_or_else(|_| {
                        (
                            tab.custom_title.clone().unwrap_or_default(),
                            String::new(),
                            String::new(),
                            None,
                        )
                    });
                TabProbeInput {
                    tab_index: idx,
                    title,
                    cwd,
                    shell_pid: tab.child_pid(),
                    has_bell: tab.has_bell,
                    last_output_elapsed_secs: tab.last_output_elapsed_secs(),
                    screen_tail,
                    last_notification,
                }
            })
            .collect();
        let active_idx = self.active_tab;
        let tab_dtos: Vec<crate::panel::TabDto> = probes
            .iter()
            .map(|p| crate::panel::TabDto {
                index: p.tab_index,
                title: p.title.clone(),
                cwd: p.cwd.clone(),
                active: p.tab_index == active_idx,
                has_bell: p.has_bell,
                shell_pid: p.shell_pid,
                last_output_elapsed_secs: p.last_output_elapsed_secs.max(0.0) as u64,
                tail_lines: p.screen_tail.lines().map(str::to_string).collect(),
                agent_status: None,
                agent_name: None,
            })
            .collect();
        self.panel_bridge.set_tab_probes(probes.clone());
        self.panel_bridge.set_tabs(tab_dtos);
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            let entries = scan_agents(&probes);
            let _ = proxy.send_event(UserEvent::AgentsUpdated(entries));
        });
    }

    pub(crate) fn stop_agent(&mut self, entry: AgentEntry) {
        if !self.agents_sidebar.stopping_pids.insert(entry.pid) {
            return;
        }
        self.show_toast(format!("Stopping {} (PID {})…", entry.name, entry.pid));
        self.request_redraw();
        let proxy = self.proxy.clone();
        let pid = entry.pid;
        let name = entry.name;
        std::thread::spawn(move || {
            let result = stop_agent_pid(pid);
            let _ = proxy.send_event(UserEvent::AgentStopped { pid, name, result });
        });
    }

    pub(crate) fn execute_agent_context_action(&mut self, pid: u32, action: AgentContextAction) {
        let Some(entry) = self
            .agents_sidebar
            .entries
            .iter()
            .find(|e| e.pid == pid)
            .cloned()
        else {
            return;
        };
        match action {
            AgentContextAction::GoToTab => {
                if let AgentSource::Tab { tab_index, .. } = entry.source {
                    self.select_tab(tab_index);
                }
            }
            AgentContextAction::OpenFolder => {
                if !entry.cwd.is_empty() {
                    self.open_path(std::path::Path::new(&entry.cwd));
                }
            }
            AgentContextAction::CopyPath => {
                if !entry.cwd.is_empty() {
                    if let Some(ref mut cb) = self.clipboard {
                        if cb.set_text(entry.cwd.clone()).is_ok() {
                            self.show_toast("Copied agent path");
                        }
                    }
                }
            }
            AgentContextAction::Stop => {
                self.stop_agent(entry);
            }
        }
    }


    pub(crate) fn cmd_or_ctrl(&self) -> bool {
        if cfg!(target_os = "macos") {
            self.modifiers.super_key()
        } else {
            self.modifiers.control_key()
        }
    }

    /// True on macOS while Cmd is held; such keys are app-level and never plain input.
    pub(crate) fn super_held(&self) -> bool {
        cfg!(target_os = "macos") && self.modifiers.super_key()
    }

    /// Modifier for jumping to tab N: Cmd on macOS, Alt elsewhere.
    pub(crate) fn tab_jump_mod(&self) -> bool {
        if cfg!(target_os = "macos") {
            self.modifiers.super_key() && !self.modifiers.alt_key() && !self.modifiers.control_key()
        } else {
            self.modifiers.alt_key() && !self.modifiers.control_key()
        }
    }

    pub(crate) fn try_handle_global_tab_shortcut(&mut self, key: &Key, physical_key: PhysicalKey) -> bool {
        let ctrl = self.cmd_or_ctrl();
        let shift = self.modifiers.shift_key();
        let alt = self.modifiers.alt_key();

        // Configured tab shortcuts take highest priority
        if matches_configured_shortcut(self.cfg.commands_shortcut(), key, physical_key, ctrl, shift, alt) {
            self.toggle_commands_tab();
            return true;
        }
        if matches_configured_shortcut(self.cfg.servers_shortcut(), key, physical_key, ctrl, shift, alt) {
            self.toggle_servers_tab();
            return true;
        }
        if matches_configured_shortcut(self.cfg.monitor_shortcut(), key, physical_key, ctrl, shift, alt) {
            self.toggle_monitor_tab();
            return true;
        }
        if matches_configured_shortcut(self.cfg.usage_shortcut(), key, physical_key, ctrl, shift, alt) {
            self.toggle_usage_tab();
            return true;
        }
        if matches_configured_shortcut(self.cfg.docker_shortcut(), key, physical_key, ctrl, shift, alt) {
            self.toggle_docker_tab();
            return true;
        }
        if matches_configured_shortcut(self.cfg.git_shortcut(), key, physical_key, ctrl, shift, alt) {
            self.toggle_git_tab();
            return true;
        }

        // Settings tab shortcut: Ctrl+, (Cmd+, on macOS) or F6
        if (ctrl && !alt && !shift && matches!(key, Key::Character(c) if c.as_str() == ","))
            || (!ctrl && !alt && !shift && matches!(key, Key::Named(NamedKey::F6)))
        {
            self.toggle_settings_tab();
            return true;
        }

        // Agents sidebar toggle: Cmd+B (macOS) / Ctrl+B (Linux)
        if ctrl && !alt && !shift && matches!(key, Key::Character(c) if c.eq_ignore_ascii_case("b"))
        {
            self.toggle_agents_sidebar();
            return true;
        }

        // Default F-key fallbacks when not overridden by a custom shortcut above
        if !ctrl && !alt && !shift {
            match key {
                Key::Named(NamedKey::F3) => {
                    self.toggle_usage_tab();
                    return true;
                }
                Key::Named(NamedKey::F4) => {
                    self.toggle_monitor_tab();
                    return true;
                }
                Key::Named(NamedKey::F5) => {
                    self.toggle_commands_tab();
                    return true;
                }
                Key::Named(NamedKey::F7) => {
                    self.toggle_docker_tab();
                    return true;
                }
                Key::Named(NamedKey::F8) => {
                    self.toggle_git_tab();
                    return true;
                }
                _ => {}
            }
        }

        false
    }


    pub(crate) fn redraw(&mut self) {
        let terminal_cursor_focused = self.terminal_cursor_focused();
        // Check exited tabs
        let Some(ref window) = self.window else {
            return;
        };
        let Some(ref mut surface) = self.surface else {
            return;
        };
        if self.win_w == 0 || self.win_h == 0 || self.phys_w == 0 || self.phys_h == 0 || self.tabs.is_empty() {
            return;
        }

        // Expire toast after 1.6s
        if let Some((_, ts)) = &self.toast {
            if ts.elapsed() > Duration::from_millis(1600) {
                self.toast = None;
            }
        }

        // Sync history if shell emitted hist_updated
        if let Some(tab) = self.tabs.get(self.active_tab) {
            if let Ok(mut g) = tab.grid.lock() {
                if g.history_dirty {
                    g.history_dirty = false;
                    self.history.reload();
                }
            }
        }

        // Sync bell flags: background tabs get a bell dot, active visible tab clears it.
        let term_visible = !self.palette.open
            && !self.usage.open
            && !self.monitor.open
            && !self.commands.open
            && !self.servers.open
            && !self.settings.open
            && !self.docker.open
            && !self.git.open
            && !self.markdown.open;
        for (i, t) in self.tabs.iter_mut().enumerate() {
            if let Ok(mut g) = t.grid.lock() {
                if g.bell_rung {
                    g.bell_rung = false;
                    if i != self.active_tab || !term_visible {
                        t.has_bell = true;
                    }
                }
            }
            if i == self.active_tab && term_visible {
                t.has_bell = false;
            }
        }

        // Expire an armed Servers delete confirmation (same 4s window as tab close).
        self.servers.expire_pending_delete();

        // Expire pending close confirmation after 4 seconds.
        if let Some((_, since)) = self.pending_close_tab {
            if since.elapsed() >= CONFIRM_WINDOW {
                self.pending_close_tab = None;
            }
        }
        let pending_close_idx = self.pending_close_tab.map(|(i, _)| i);

        let summaries: Vec<TabSummary> = self
            .tabs
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let title = t.custom_title.clone().unwrap_or_else(|| {
                    t.grid
                        .lock()
                        .map(|g| g.title.clone())
                        .unwrap_or_else(|_| "itsadri".to_string())
                });
                TabSummary {
                    title,
                    exited: t.is_exited(),
                    remote: t.server_id.is_some(),
                    has_bell: t.has_bell,
                    confirm_close: pending_close_idx == Some(i),
                }
            })
            .collect();

        // Update OS window title only when it changes; calling set_title on every
        // redraw can re-invalidate the window (especially with macOS fullsize_content_view)
        // and trigger a continuous 100% CPU redraw loop.
        if let Some(s) = summaries.get(self.active_tab) {
            let win_title = if s.title.is_empty() {
                "itsadri-terminal".to_string()
            } else {
                format!("{} — itsadri-terminal", s.title)
            };
            if win_title != self.last_window_title {
                window.set_title(&win_title);
                self.last_window_title = win_title;
            }
        }

        let Ok(mut buffer) = surface.buffer_mut() else {
            return;
        };

        let tab = &self.tabs[self.active_tab];
        tab.dirty.store(false, Ordering::Release);
        let selection = tab.selection;

        let pal_view = if self.palette.open {
            Some(HistoryPaletteView {
                query: &self.palette.query,
                results: &self.palette.results,
                selected: self.palette.selected,
                total_entries: self.history.entries().len(),
            })
        } else {
            None
        };
        let usage_view = if self.usage.open {
            Some(UsageViewState {
                report: self.usage.report.as_ref(),
                scanning: self.usage.scanning,
                manual_scanning: self.usage.manual_scanning,
                range: self.usage.range,
                scroll: self.usage.scroll,
            })
        } else {
            None
        };
        let monitor_view = if self.monitor.open {
            Some(MonitorViewState {
                snapshot: self.monitor.snapshot.as_ref(),
                sort: self.monitor.sort,
                selected: self.monitor.selected,
                scroll: self.monitor.scroll,
                filter: self.monitor.filter.as_str(),
                filter_cursor: self.monitor.filter.cursor(),
                visible: &self.monitor.visible,
            })
        } else {
            None
        };
        let cursor_on = self.window_focused
            && (self.cursor_blink_on || self.last_input.elapsed() < Duration::from_millis(450));
        let commands_view = if self.commands.open {
            Some(CommandsViewState {
                entries: &self.commands.manager.entries,
                selected: self.commands.selected,
                scroll: self.commands.scroll,
                log_scroll: self.commands.log_scroll,
                form: self.commands.form.as_ref().map(|f| CommandFormView {
                    is_edit: matches!(f.mode, CommandFormMode::Edit(_)),
                    name_input: f.name_input.as_str(),
                    name_cursor: f.name_input.cursor(),
                    command_input: f.command_input.as_str(),
                    command_cursor: f.command_input.cursor(),
                    directory_input: f.directory_input.as_str(),
                    directory_cursor: f.directory_input.cursor(),
                    active_field: f.active_field,
                    error: f.error.as_deref(),
                }),
                cursor_blink_on: cursor_on,
            })
        } else {
            None
        };
        let connected_servers = if self.servers.open { connected_server_ids(&self.tabs) } else { Vec::new() };
        let servers_view = if self.servers.open {
            let insp_cache = self
                .servers
                .selected_id()
                .and_then(|id| self.servers.inspections.get(&id));
            Some(ServersViewState {
                entries: &self.servers.manager.entries,
                selected: self.servers.selected,
                scroll: self.servers.scroll,
                cmd_scroll: self.servers.cmd_scroll,
                stack_scroll: self.servers.stack_scroll,
                subtab: self.servers.subtab,
                connected: &connected_servers,
                form: self.servers.form.as_ref().map(|f| f.view()),
                confirm_delete: self.servers.pending_delete.map(|(t, _)| t),
                load_error: self.servers.manager.load_error.as_deref(),
                inspection: insp_cache.and_then(|c| c.inspection.as_ref()),
                inspecting: insp_cache.is_some_and(|c| c.inspecting),
                inspect_error: insp_cache.and_then(|c| c.error.as_deref()),
                remote_env: self.servers.remote_env.as_ref().map(|e| e.view()),
                cursor_blink_on: cursor_on,
            })
        } else {
            None
        };
        let settings_view = if self.settings.open {
            let panel_pairing = self.panel_server.as_ref().map(|h| h.pairing_payload());
            let panel_url = panel_pairing.as_ref().map(|p| p.url.clone());
            let panel_pairing_json = panel_pairing
                .as_ref()
                .and_then(|p| serde_json::to_string(p).ok());
            Some(SettingsViewState {
                selected: self.settings.selected,
                recording_shortcut: self.settings.recording_shortcut,
                error: self.settings.error.as_deref(),
                scroll: self.settings.scroll,
                font_presets: &self.font_presets,
                panel_running: self.panel_server.is_some(),
                panel_url,
                panel_pairing_json,
                panel_error: self.panel_error.as_deref(),
            })
        } else {
            None
        };
        let docker_form_detected = self.docker.form.as_ref().map(|f| {
            let p = expand_directory(f.dir_input.as_str());
            let exists = !f.dir_input.as_str().trim().is_empty() && p.is_dir();
            let file = if exists { find_compose_file(&p) } else { None };
            (exists, file)
        });
        let docker_view = if self.docker.open {
            Some(DockerViewState {
                entries: &self.docker.manager.entries,
                selected: self.docker.selected,
                scroll: self.docker.scroll,
                log_scroll: self.docker.log_scroll,
                form: self.docker.form.as_ref().map(|f| {
                    let (dir_exists, detected_file) = docker_form_detected
                        .as_ref()
                        .map(|(e, f)| (*e, f.as_deref()))
                        .unwrap_or((false, None));
                    DockerFormView {
                        is_edit: matches!(f.mode, DockerFormMode::Edit(_)),
                        dir_input: f.dir_input.as_str(),
                        dir_cursor: f.dir_input.cursor(),
                        detected_file,
                        dir_exists,
                        error: f.error.as_deref(),
                    }
                }),
                cursor_blink_on: cursor_on,
                containers: &self.docker.containers,
                stopping: &self.docker.stopping,
                rebuilding: &self.docker.rebuilding,
                container_logs: &self.docker.container_logs,
                container_job_running: self.docker.container_jobs_running > 0,
                container_selected: self.docker.container_selected,
                container_scroll: self.docker.container_scroll,
                focus: self.docker.focus,
            })
        } else {
            None
        };
        let git_dir_exists = self.git.dirs_form.as_ref().is_some_and(|f| {
            let trimmed = f.dir_input.as_str().trim();
            !trimmed.is_empty() && expand_directory(trimmed).is_dir()
        });
        let git_view = if self.git.open {
            Some(GitViewState {
                snapshot: self.git.snapshot.as_ref(),
                scanning: self.git.scanning,
                action_running: self.git.action_running,
                filter: self.git.filter,
                sort: self.git.sort,
                query: self.git.query.as_str(),
                query_cursor: self.git.query.cursor(),
                visible: &self.git.visible,
                selected: self.git.selected,
                scroll: self.git.scroll,
                cursor_blink_on: cursor_on,
                scan_roots: &self.cfg.git_scan_roots,
                dirs_form: self.git.dirs_form.as_ref().map(|f| GitDirsFormView {
                    dir_input: f.dir_input.as_str(),
                    dir_cursor: f.dir_input.cursor(),
                    dir_exists: git_dir_exists,
                    error: f.error.as_deref(),
                }),
            })
        } else {
            None
        };
        let md_path_display = if self.markdown.open {
            self.markdown
                .active_doc()
                .map(|d| shorten_md_path(&d.path))
                .unwrap_or_default()
        } else {
            String::new()
        };
        let markdown_view = if self.markdown.open {
            self.markdown.active_doc().map(|doc| MarkdownViewState {
                title: &doc.title,
                path_display: &md_path_display,
                docs: self
                    .markdown
                    .docs
                    .iter()
                    .enumerate()
                    .map(|(i, d)| (d.title.as_str(), i == self.markdown.active))
                    .collect(),
                doc: &doc.doc,
                error: doc.error.as_deref(),
                scroll: doc.scroll,
                can_go_back: !doc.history.is_empty(),
                search_open: self.markdown.search_open,
                search_input: self.markdown.search_input.as_str(),
                search_cursor: self.markdown.search_input.cursor(),
                search_current: self.markdown.search_current,
                hovered_link: self.markdown.hovered_link.as_deref(),
                cursor_blink_on: cursor_on,
            })
        } else {
            None
        };
        let active_commands_count = self.commands.manager.active_count();
        let docker_up = self.docker.manager.up_count();
        let docker_running = (docker_up > 0).then_some(docker_up);
        let git_dirty_count = self.git.dirty_count();
        let agents_waiting_count = self.agents_sidebar.waiting_count();
        let agents_sidebar_view = if self.cfg.show_agents_sidebar {
            Some(AgentsSidebarView {
                entries: &self.agents_sidebar.entries,
                filter: self.agents_sidebar.filter,
                scroll: self.agents_sidebar.scroll,
                active_tab: self.active_tab,
                scanning: self.agents_sidebar.scanning,
                stopping_pids: &self.agents_sidebar.stopping_pids,
                unread_done_pids: &self.agents_sidebar.unread_done_pids,
                pending_approvals: &self.agents_sidebar.pending_approvals,
                resize_highlight: self.resizing_agents_sidebar || self.hovered_agents_resize,
                context_menu: self.agents_sidebar.context_menu.as_ref(),
            })
        } else {
            None
        };
        let toast_str = self.toast.as_ref().map(|(s, _)| s.as_str());
        let search_bar_view = if self.search.open {
            Some(SearchBarView {
                query: self.search.input.as_str(),
                cursor: self.search.input.cursor(),
                case_sensitive: self.search.case_sensitive,
                total_matches: self.search.matches.len(),
                current_match: self.search.current,
                cursor_blink_on: cursor_on,
            })
        } else {
            None
        };
        let search_matches: &[crate::terminal::grid::SearchMatch] = if self.search.open {
            &self.search.matches
        } else {
            &[]
        };
        let active_match = if self.search.open && !self.search.matches.is_empty() {
            Some(self.search.current)
        } else {
            None
        };
        let cmd_mod = if cfg!(target_os = "macos") {
            self.modifiers.super_key()
        } else {
            self.modifiers.control_key()
        };
        let hovered_link_view = self.hovered_link.as_ref().map(|(r, s, e, target)| HoveredLinkView {
            row: *r,
            start_col: *s,
            end_col: *e,
            armed: match target {
                ClickTarget::Command(_) => cmd_mod,
                _ => self.hovered_armed,
            },
            is_dir: matches!(target, ClickTarget::Directory(_)),
            is_command: matches!(target, ClickTarget::Command(_)),
        });
        let renaming_tab = self
            .tab_rename
            .as_ref()
            .map(|(idx, inp)| (*idx, inp.as_str(), inp.cursor(), cursor_on));

        if let Ok(grid) = tab.grid.lock() {
            let hover_hint = hover_action_hint(
                self.hovered_cwd_segment,
                self.hovered_link.as_ref().map(|(_, _, _, t)| t),
                grid.is_alt_screen(),
            );
            self.hit_zones = render_frame(
                &mut buffer,
                self.phys_w,
                self.phys_h,
                self.win_w,
                self.win_h,
                self.scale_factor as f32,
                &self.cfg,
                &self.theme,
                &mut self.font,
                &summaries,
                self.active_tab,
                &grid,
                selection,
                search_matches,
                active_match,
                hovered_link_view,
                self.hovered_cwd_segment,
                hover_hint,
                search_bar_view.as_ref(),
                renaming_tab,
                cursor_on,
                terminal_cursor_focused,
                pal_view.as_ref(),
                usage_view.as_ref(),
                monitor_view.as_ref(),
                commands_view.as_ref(),
                servers_view.as_ref(),
                settings_view.as_ref(),
                docker_view.as_ref(),
                git_view.as_ref(),
                markdown_view.as_ref(),
                active_commands_count,
                docker_running,
                git_dirty_count,
                agents_sidebar_view.as_ref(),
                agents_waiting_count,
                toast_str,
                self.hovered_util,
            );
        }

        let _ = buffer.present();
    }
}

#[cfg(target_os = "macos")]
impl TerminalApp {
    /// Logical width reserved at the tab bar's left edge for the native traffic lights
    const TRAFFIC_LIGHTS_INSET: usize = 78;
    /// Logical height of the title bar strip kept free when the tab bar is hidden
    const TITLEBAR_STRIP: usize = 28;

    /// Recompute the logical-pixel title bar insets; the traffic lights are hidden in fullscreen
    fn refresh_mac_chrome(&self) -> bool {
        use crate::ui::renderer;

        let Some(window) = self.window.as_ref() else {
            return false;
        };
        let (inset, strip) = if window.fullscreen().is_some() {
            (0, 0)
        } else {
            (Self::TRAFFIC_LIGHTS_INSET, Self::TITLEBAR_STRIP)
        };
        let changed = renderer::tab_bar_left_inset() != inset || renderer::mac_titlebar_strip() != strip;
        renderer::set_mac_chrome(inset, strip);
        changed
    }
}

impl ApplicationHandler<UserEvent> for TerminalApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        #[cfg_attr(not(any(target_os = "linux", target_os = "macos")), allow(unused_mut))]
        let mut attrs = Window::default_attributes()
            .with_title("itsadri-terminal")
            .with_inner_size(LogicalSize::new(
                self.cfg.window_width,
                self.cfg.window_height,
            ));

        #[cfg(target_os = "linux")]
        {
            use winit::platform::wayland::WindowAttributesExtWayland;
            attrs = attrs.with_name("itsadri-terminal", "itsadri-terminal");
        }

        #[cfg(target_os = "macos")]
        {
            use winit::platform::macos::{OptionAsAlt, WindowAttributesExtMacOS};
            // Left Option acts as Alt (readline Alt+b/f/Backspace/arrows); right Option still composes
            // characters such as @ # | \ { } on Spanish/German layouts
            attrs = attrs.with_option_as_alt(OptionAsAlt::OnlyLeft);
            // Unified title bar: our tab bar draws under the native traffic lights
            attrs = attrs
                .with_titlebar_transparent(true)
                .with_title_hidden(true)
                .with_fullsize_content_view(true);
        }

        let window = Rc::new(
            event_loop
                .create_window(attrs)
                .expect("failed to create window"),
        );
        let scale = window.scale_factor().clamp(0.5, 4.0);
        self.scale_factor = scale;
        self.font.set_scale(scale as f32, self.cfg.line_height);
        let size = window.inner_size();
        self.phys_w = size.width.max(1) as usize;
        self.phys_h = size.height.max(1) as usize;
        self.win_w = (self.phys_w as f64 / scale).round().max(1.0) as usize;
        self.win_h = (self.phys_h as f64 / scale).round().max(1.0) as usize;

        let context = Context::new(window.clone()).expect("failed to create softbuffer context");
        let mut surface =
            Surface::new(&context, window.clone()).expect("failed to create softbuffer surface");
        if let (Some(w), Some(h)) = (
            NonZeroU32::new(self.phys_w as u32),
            NonZeroU32::new(self.phys_h as u32),
        ) {
            let _ = surface.resize(w, h);
        }

        self.window = Some(window);
        self.surface = Some(surface);
        #[cfg(target_os = "macos")]
        self.refresh_mac_chrome();

        // Spawn initial tab
        self.spawn_tab(None);
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        match event {
            UserEvent::PtyWake => {
                self.pty_wake_pending.store(false, Ordering::Release);
                // Auto-close tabs whose shell exited cleanly. SSH tabs stay open as
                // "disconnected" so the user can read the error and press Enter to reconnect.
                let mut i = 0;
                while i < self.tabs.len() {
                    if self.tabs[i].is_exited() && !self.tabs[i].is_disconnected_remote() {
                        self.tabs.remove(i);
                        if self.tabs.is_empty() {
                            event_loop.exit();
                            return;
                        }
                        if self.active_tab >= self.tabs.len() {
                            self.active_tab = self.tabs.len() - 1;
                        }
                    } else {
                        i += 1;
                    }
                }
                self.hovered_cell = None;
                if self.hovered_link.is_some() {
                    self.update_hovered_link();
                }
                self.request_redraw();
            }
            UserEvent::UsageUpdated(report) => {
                self.usage.scanning = false;
                self.usage.manual_scanning = false;
                self.usage.report = Some(report);
                self.usage.last_scan = Some(Instant::now());
                if self.usage.open {
                    self.request_redraw();
                }
            }
            UserEvent::CommandEvent(ev) => {
                self.commands.manager.apply_event(ev);
                self.request_redraw();
            }
            UserEvent::Docker(ev) => {
                let done = matches!(ev, DockerEvent::Done { .. });
                let is_container_job = matches!(
                    ev,
                    DockerEvent::Output { id: CONTAINER_JOB_ID, .. }
                        | DockerEvent::Done { id: CONTAINER_JOB_ID, .. }
                );
                if is_container_job {
                    self.handle_container_job_event(ev);
                } else {
                    let rebuilt = match &ev {
                        DockerEvent::Done { id, action: ComposeAction::Rebuild, code, .. } => self
                            .docker
                            .rebuild_dirs
                            .remove(id)
                            .map(|project| (project, *code)),
                        _ => None,
                    };
                    if let Some(toast) = self.docker.manager.apply_event(ev) {
                        self.show_toast(toast);
                    }
                    if let Some((project, code)) = rebuilt {
                        self.docker.rebuilding.remove(&project);
                        if code == Some(0) {
                            self.show_toast(format!("Rebuilt {project}"));
                        } else {
                            self.show_toast(format!(
                                "Rebuild failed ({project}): exit {}",
                                code.unwrap_or(-1)
                            ));
                        }
                    }
                }
                if done && self.docker.open {
                    self.trigger_container_scan();
                }
                self.request_redraw();
            }
            UserEvent::DockerContainers(res) => {
                self.docker.containers_scanning = false;
                self.docker.containers_last_scan = Some(Instant::now());
                if res.is_err() {
                    self.docker.stopping.clear();
                }
                if let Ok(list) = &res {
                    let prev = self
                        .docker
                        .selected_container()
                        .map(|c| (c.id.clone(), c.name.clone()));
                    self.docker.container_selected = reselect(
                        prev.as_ref().map(|(i, n)| (i.as_str(), n.as_str())),
                        list,
                        self.docker.container_selected,
                    );
                    self.docker.container_scroll = self.docker.container_scroll.min(self.docker.container_selected);
                    self.docker.stopping.retain(|id| list.iter().any(|c| &c.id == id));
                    self.docker.manager.sync_statuses_from_containers(list);
                }
                self.docker.containers = Some(res);
                self.request_redraw();
            }
            UserEvent::DockerContainerStopped { id, name, result } => {
                match result {
                    Ok(()) => self.show_toast(format!("Stopped {name}")),
                    Err(e) => {
                        self.docker.stopping.remove(&id);
                        self.show_toast(format!("Stop failed ({name}): {e}"));
                    }
                }
                if self.docker.open {
                    self.trigger_container_scan();
                }
                self.request_redraw();
            }
            UserEvent::GitUpdated(snap) => {
                let keep = self.git.selected_repo().map(|r| r.path.clone());
                self.git.scanning = false;
                self.git.last_scan = Some(Instant::now());
                self.git.snapshot = Some(snap);
                self.git.recompute_visible(keep.as_ref());
                self.request_redraw();
            }
            UserEvent::GitGithubUpdated {
                gh_available,
                gh_authenticated,
                info,
            } => {
                for (slug, gh) in &info {
                    self.git.github_cache.insert(slug.clone(), gh.clone());
                }
                let keep = self.git.selected_repo().map(|r| r.path.clone());
                if let Some(ref mut snap) = self.git.snapshot {
                    snap.gh_available = gh_available;
                    snap.gh_authenticated = gh_authenticated;
                    snap.gh_loading = false;
                    for repo in &mut snap.repos {
                        if let Some(ref slug) = repo.github_slug {
                            if let Some(gh) = self.git.github_cache.get(slug) {
                                repo.github = Some(gh.clone());
                            }
                        }
                    }
                }
                self.git.recompute_visible(keep.as_ref());
                self.request_redraw();
            }
            UserEvent::GitActionFinished(res) => {
                self.git.action_running = false;
                self.show_toast(res.message);
                self.trigger_git_scan(false);
            }
            UserEvent::AgentsUpdated(entries) => {
                let term_visible = !self.palette.open
                    && !self.usage.open
                    && !self.monitor.open
                    && !self.commands.open
                    && !self.servers.open
                    && !self.settings.open
                    && !self.docker.open
                    && !self.git.open;
                let active_visible_tab = term_visible.then_some(self.active_tab);
                self.agents_sidebar.apply_scan(entries, active_visible_tab);
                self.request_redraw();
            }
            UserEvent::AgentStopped { pid, name, result } => {
                self.agents_sidebar.stopping_pids.remove(&pid);
                match result {
                    Ok(()) => {
                        self.agents_sidebar.entries.retain(|e| e.pid != pid);
                        if self
                            .agents_sidebar
                            .context_menu
                            .as_ref()
                            .is_some_and(|m| m.pid == pid)
                        {
                            self.agents_sidebar.context_menu = None;
                        }
                        self.agents_sidebar.clamp_scroll();
                        self.show_toast(format!("Stopped {name} (PID {pid})"));
                    }
                    Err(e) => {
                        self.show_toast(format!("Failed to stop {name}: {e}"));
                    }
                }
                self.agents_sidebar.last_scan = None;
                self.trigger_agents_scan();
                self.request_redraw();
            }
            UserEvent::ApprovalRequested(req) => {
                self.notify_panel_approval_requested(&req);
                self.agents_sidebar.push_approval(req);
                self.request_redraw();
            }
            UserEvent::ApprovalDismissed(id) => {
                self.notify_panel_approval_dismissed(&id);
                self.agents_sidebar.dismiss_approval(&id);
                self.request_redraw();
            }
            UserEvent::ServerInspected { server_id, result } => {
                self.on_server_inspected(server_id, result);
            }
            UserEvent::ServerEnvLoaded { server_id, path, result } => {
                self.on_server_env_loaded(server_id, path, result);
            }
            UserEvent::ServerEnvSaved { server_id, path, result } => {
                self.on_server_env_saved(server_id, path, result);
            }
            UserEvent::PanelResolveApproval { id, decision } => {
                self.resolve_approval_from_panel(id, decision);
            }
            UserEvent::PanelRunInTerminal { command, directory } => {
                self.run_panel_command_in_tab(&command, directory.as_deref());
            }
            UserEvent::PanelFocusTab { index } => {
                self.focus_tab_from_panel(index);
            }
            UserEvent::PanelSendTabInput { index, bytes } => {
                self.send_tab_input_from_panel(index, bytes);
            }
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let now = Instant::now();
        let mut next_wake = now + Duration::from_millis(500);

        if self.cfg.cursor_blink && self.window_focused {
            let elapsed = now.duration_since(self.last_blink);
            if elapsed >= Duration::from_millis(530) {
                self.cursor_blink_on = !self.cursor_blink_on;
                self.last_blink = now;
                self.request_redraw();
            }
            next_wake = next_wake.min(self.last_blink + Duration::from_millis(530));
        }

        if let Some((_, ts)) = &self.toast {
            let expire = *ts + Duration::from_millis(1650);
            if now >= expire {
                self.toast = None;
                self.request_redraw();
            } else {
                next_wake = next_wake.min(expire);
            }
        }

        // Live auto-refresh every 5 seconds while Usage tab is open
        if self.markdown.open {
            self.poll_markdown_auto_reload();
            next_wake = next_wake.min(self.markdown.last_poll + crate::ui::views::markdown_ctrl::MD_POLL_INTERVAL);
        }

        if self.usage.open && !self.usage.scanning {
            let interval = Duration::from_secs(5);
            match self.usage.last_scan {
                Some(last) if now.duration_since(last) >= interval => {
                    self.trigger_usage_scan(false);
                }
                Some(last) => {
                    next_wake = next_wake.min(last + interval);
                }
                None => {
                    self.trigger_usage_scan(false);
                }
            }
        }

        // Poll the Docker engine every 3 seconds while the Docker tab is open
        if self.docker.open && !self.docker.containers_scanning {
            let interval = Duration::from_secs(3);
            match self.docker.containers_last_scan {
                Some(last) if now.duration_since(last) < interval => {
                    next_wake = next_wake.min(last + interval);
                }
                _ => self.trigger_container_scan(),
            }
        }

        // Live auto-refresh every 1.2 seconds while System Monitor tab is open
        if self.monitor.open {
            let interval = Duration::from_millis(1200);
            match self.monitor.last_sample {
                Some(last) if now.duration_since(last) >= interval => {
                    self.monitor.refresh();
                    self.request_redraw();
                }
                Some(last) => {
                    next_wake = next_wake.min(last + interval);
                }
                None => {
                    self.monitor.refresh();
                    self.request_redraw();
                }
            }
        }

        // Revert an armed Servers delete button when its confirm window runs out.
        if let Some((_, since)) = self.servers.pending_delete {
            if self.servers.expire_pending_delete() {
                self.request_redraw();
            } else {
                next_wake = next_wake.min(since + CONFIRM_WINDOW);
            }
        }
        if let Some((_, since)) = self.servers.remote_env.as_ref().and_then(|e| e.pending_discard) {
            if self.servers.expire_pending_delete() {
                self.request_redraw();
            } else {
                next_wake = next_wake.min(since + CONFIRM_WINDOW);
            }
        }

        // Live uptime tick while Commands tab is open with active commands
        if self.commands.open && self.commands.manager.active_count() > 0 {
            next_wake = next_wake.min(now + Duration::from_secs(1));
        }

        // Poll running AI agents every 2 seconds (keeps sidebar & waiting badge live)
        if !self.agents_sidebar.scanning {
            let interval = Duration::from_secs(2);
            match self.agents_sidebar.last_scan {
                Some(last) if now.duration_since(last) < interval => {
                    next_wake = next_wake.min(last + interval);
                }
                _ => self.trigger_agents_scan(),
            }
        }

        event_loop.set_control_flow(ControlFlow::WaitUntil(next_wake));
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => {
                self.commands.manager.shutdown_foreground();
                event_loop.exit();
            }
            WindowEvent::Focused(focused) => {
                self.window_focused = focused;
                if focused {
                    self.cursor_blink_on = true;
                    self.last_blink = Instant::now();
                } else {
                    self.cursor_blink_on = false;
                }
                self.request_redraw();
            }
            WindowEvent::Resized(new_size) => {
                let pw = new_size.width.max(1) as usize;
                let ph = new_size.height.max(1) as usize;
                if let Some(ref win) = self.window {
                    let new_scale = win.scale_factor().clamp(0.5, 4.0);
                    if (new_scale - self.scale_factor).abs() > 1e-4 {
                        self.scale_factor = new_scale;
                        self.font.set_scale(new_scale as f32, self.cfg.line_height);
                    }
                }
                self.phys_w = pw;
                self.phys_h = ph;
                self.win_w = (pw as f64 / self.scale_factor).round().max(1.0) as usize;
                self.win_h = (ph as f64 / self.scale_factor).round().max(1.0) as usize;
                #[cfg(target_os = "macos")]
                self.refresh_mac_chrome();
                if let Some(ref mut surface) = self.surface {
                    if let (Some(nw), Some(nh)) = (NonZeroU32::new(pw as u32), NonZeroU32::new(ph as u32))
                    {
                        let _ = surface.resize(nw, nh);
                    }
                }
                self.resize_all_tabs();
                self.request_redraw();
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                let new_scale = scale_factor.clamp(0.5, 4.0);
                if (new_scale - self.scale_factor).abs() > 1e-4 {
                    self.scale_factor = new_scale;
                    self.font.set_scale(new_scale as f32, self.cfg.line_height);
                    if let Some(ref win) = self.window {
                        let size = win.inner_size();
                        self.phys_w = size.width.max(1) as usize;
                        self.phys_h = size.height.max(1) as usize;
                        if let Some(ref mut surface) = self.surface {
                            if let (Some(nw), Some(nh)) = (
                                NonZeroU32::new(self.phys_w as u32),
                                NonZeroU32::new(self.phys_h as u32),
                            ) {
                                let _ = surface.resize(nw, nh);
                            }
                        }
                    }
                    self.win_w = (self.phys_w as f64 / self.scale_factor).round().max(1.0) as usize;
                    self.win_h = (self.phys_h as f64 / self.scale_factor).round().max(1.0) as usize;
                }
                #[cfg(target_os = "macos")]
                self.refresh_mac_chrome();
                self.resize_all_tabs();
                self.request_redraw();
            }
            WindowEvent::ModifiersChanged(mods) => {
                self.modifiers = mods.state();
                self.update_hovered_link();
                if matches!(self.hovered_link, Some((_, _, _, ClickTarget::Command(_)))) {
                    self.request_redraw();
                }
            }
            WindowEvent::DroppedFile(path) => {
                if self.markdown.open && is_markdown_path(&path) {
                    self.open_markdown_file(path);
                } else if self.is_terminal_visible() {
                    if let Some(tab) = self.tabs.get_mut(self.active_tab).filter(|t| !t.is_disconnected_remote()) {
                        let escaped = shell_escape_path(&path);
                        let mut payload = escaped;
                        payload.push(' ');
                        tab.write_bytes(payload.as_bytes());
                        self.last_input = Instant::now();
                        self.cursor_blink_on = true;
                        self.request_redraw();
                    }
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state != ElementState::Pressed {
                    return;
                }
                if self.agents_sidebar.context_menu.is_some()
                    && matches!(event.logical_key, Key::Named(NamedKey::Escape))
                {
                    self.agents_sidebar.context_menu = None;
                    self.request_redraw();
                    return;
                }
                let text = event.text.as_deref();
                if self.tab_rename.is_some() {
                    self.handle_tab_rename_key(&event.logical_key, text);
                } else if self.palette.open {
                    self.handle_palette_key(&event.logical_key, event.physical_key, text);
                } else if self.settings.open {
                    self.handle_settings_key(&event.logical_key, event.physical_key, event_loop);
                } else if self.docker.open {
                    self.handle_docker_key(&event.logical_key, event.physical_key, text, event_loop);
                } else if self.git.open {
                    self.handle_git_key(&event.logical_key, event.physical_key, text, event_loop);
                } else if self.servers.open {
                    self.handle_servers_key(&event.logical_key, event.physical_key, text, event_loop);
                } else if self.commands.open {
                    self.handle_commands_key(&event.logical_key, event.physical_key, text, event_loop);
                } else if self.monitor.open {
                    self.handle_monitor_key(&event.logical_key, event.physical_key, text, event_loop);
                } else if self.usage.open {
                    self.handle_usage_key(&event.logical_key, event.physical_key, event_loop);
                } else if self.markdown.open {
                    self.handle_markdown_key(&event.logical_key, event.physical_key, text, event_loop);
                } else if self.search.open {
                    self.handle_search_key(&event.logical_key, event.physical_key, text);
                } else {
                    self.handle_terminal_key(&event.logical_key, event.physical_key, text, event_loop);
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                let lx = position.x / self.scale_factor;
                let ly = position.y / self.scale_factor;
                self.cursor_pos = (lx, ly);
                if let Some(ref mut menu) = self.agents_sidebar.context_menu {
                    let hovered = self
                        .hit_zones
                        .agents_context_menu_items
                        .iter()
                        .enumerate()
                        .find_map(|(i, (_, enabled, r))| {
                            (*enabled && r.contains(lx, ly)).then_some(i)
                        });
                    if hovered != menu.hovered_item {
                        menu.hovered_item = hovered;
                        if let Some(ref win) = self.window {
                            win.set_cursor(if hovered.is_some() {
                                CursorIcon::Pointer
                            } else {
                                CursorIcon::Default
                            });
                        }
                        self.request_redraw();
                    }
                    return;
                }
                if self.resizing_agents_sidebar {
                    let desired = lx.round().max(0.0) as usize;
                    let clamped = clamp_sidebar_width(desired, self.win_w);
                    if clamped != self.cfg.agents_sidebar_width {
                        self.cfg.agents_sidebar_width = clamped;
                        self.resize_all_tabs();
                        self.request_redraw();
                    }
                    return;
                }
                let overlay_open = self.palette.open
                    || self.usage.open
                    || self.monitor.open
                    || self.commands.open
                    || self.servers.open
                    || self.settings.open
                    || self.docker.open
                    || self.git.open
                    || self.markdown.open;
                if self.markdown.open {
                    self.handle_markdown_hover(lx, ly);
                }
                let over_agents_resize = self.cfg.show_agents_sidebar
                    && !overlay_open
                    && self
                        .hit_zones
                        .agents_sidebar_resize_handle
                        .is_some_and(|r| r.contains(lx, ly));
                if over_agents_resize != self.hovered_agents_resize {
                    self.hovered_agents_resize = over_agents_resize;
                    if let Some(ref win) = self.window {
                        win.set_cursor(if over_agents_resize {
                            CursorIcon::EwResize
                        } else if self.hovered_armed {
                            CursorIcon::Pointer
                        } else {
                            CursorIcon::Default
                        });
                    }
                    self.request_redraw();
                }
                if let Some((drag_idx, start_x, mut moved)) = self.dragging_tab {
                    if !moved && (lx - start_x).abs() > 8.0 {
                        moved = true;
                    }
                    if moved {
                        let mut swap_target = None;
                        if drag_idx > 0 {
                            if let Some(&(_, left_r, _)) = self.hit_zones.tabs.get(drag_idx - 1) {
                                if lx < (left_r.x + left_r.w / 2) as f64 {
                                    swap_target = Some(drag_idx - 1);
                                }
                            }
                        }
                        if swap_target.is_none() && drag_idx + 1 < self.tabs.len() {
                            if let Some(&(_, right_r, _)) = self.hit_zones.tabs.get(drag_idx + 1) {
                                if lx > (right_r.x + right_r.w / 2) as f64 {
                                    swap_target = Some(drag_idx + 1);
                                }
                            }
                        }
                        if let Some(target) = swap_target {
                            self.tabs.swap(drag_idx, target);
                            self.active_tab = target;
                            self.dragging_tab = Some((target, lx, true));
                            self.request_redraw();
                        } else {
                            self.dragging_tab = Some((drag_idx, start_x, moved));
                        }
                    } else {
                        self.dragging_tab = Some((drag_idx, start_x, moved));
                    }
                }
                let hovered = self.util_button_at(lx, ly);
                if hovered != self.hovered_util {
                    self.hovered_util = hovered;
                    self.request_redraw();
                }
                self.update_hovered_link();
                if self.selecting && !self.palette.open {
                    if let Some(cell) = self.pixel_to_cell(lx, ly) {
                        if let Some(tab) = self.tabs.get_mut(self.active_tab) {
                            if let Some((start, _)) = tab.selection {
                                tab.selection = Some((start, cell));
                                self.request_redraw();
                            }
                        }
                    }
                }
            }
            WindowEvent::CursorLeft { .. } => {
                if self.hovered_util.take().is_some() {
                    self.request_redraw();
                }
                let had_hover = self.hovered_link.take().is_some()
                    || self.hovered_cwd_segment.take().is_some()
                    || self.hovered_armed
                    || (self.hovered_agents_resize && !self.resizing_agents_sidebar);
                self.hovered_cell = None;
                self.hovered_armed = false;
                if !self.resizing_agents_sidebar {
                    self.hovered_agents_resize = false;
                }
                if had_hover {
                    if let Some(ref win) = self.window {
                        if !self.resizing_agents_sidebar {
                            win.set_cursor(CursorIcon::Default);
                        }
                    }
                    self.request_redraw();
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let (px, py) = self.cursor_pos;
                if self.hovered_util.take().is_some() {
                    self.request_redraw();
                }
                match (button, state) {
                    (MouseButton::Left, ElementState::Pressed) => {
                        if let Some(menu) = self.agents_sidebar.context_menu.take() {
                            if let Some(ref win) = self.window {
                                win.set_cursor(CursorIcon::Default);
                            }
                            let clicked = self
                                .hit_zones
                                .agents_context_menu_items
                                .iter()
                                .find(|(_, _, r)| r.contains(px, py))
                                .map(|(action, enabled, _)| (*action, *enabled));
                            if let Some((action, true)) = clicked {
                                self.execute_agent_context_action(menu.pid, action);
                            }
                            self.request_redraw();
                            return;
                        }
                        if self.tab_rename.is_some() {
                            self.commit_tab_rename();
                        }
                        if self.palette.open {
                            // Clicking outside palette dismisses it
                            self.palette.open = false;
                            self.request_redraw();
                            return;
                        }
                        // Check tab bar clicks
                        if (py as usize) < top_reserved(&self.cfg) {
                            if let Some(r) = self.hit_zones.agents_sidebar_btn {
                                if r.contains(px, py) {
                                    self.toggle_agents_sidebar();
                                    return;
                                }
                            }
                            if let Some(r) = self.hit_zones.settings_btn {
                                if r.contains(px, py) {
                                    self.toggle_settings_tab();
                                    return;
                                }
                            }
                            if let Some(r) = self.hit_zones.usage_btn {
                                if r.contains(px, py) {
                                    self.toggle_usage_tab();
                                    return;
                                }
                            }
                            if let Some(r) = self.hit_zones.monitor_btn {
                                if r.contains(px, py) {
                                    self.toggle_monitor_tab();
                                    return;
                                }
                            }
                            if let Some(r) = self.hit_zones.docker_btn {
                                if r.contains(px, py) {
                                    self.toggle_docker_tab();
                                    return;
                                }
                            }
                            if let Some(r) = self.hit_zones.commands_btn {
                                if r.contains(px, py) {
                                    self.toggle_commands_tab();
                                    return;
                                }
                            }
                            if let Some(r) = self.hit_zones.servers_btn {
                                if r.contains(px, py) {
                                    self.toggle_servers_tab();
                                    return;
                                }
                            }
                            if let Some(r) = self.hit_zones.git_btn {
                                if r.contains(px, py) {
                                    self.toggle_git_tab();
                                    return;
                                }
                            }
                            if let Some(r) = self.hit_zones.new_tab_btn {
                                if r.contains(px, py) {
                                    self.usage.open = false;
                                    self.monitor.open = false;
                                    self.commands.open = false;
                                    self.servers.open = false;
                                    self.docker.open = false;
                                    self.git.open = false;
                                    self.markdown.open = false;
                                    self.settings.close();
                                    let cwd =
                                        self.tabs.get(self.active_tab).and_then(|t| t.cwd_path());
                                    self.spawn_tab(cwd);
                                    return;
                                }
                            }
                            let hit_tabs = self.hit_zones.tabs.clone();
                            for (idx, tab_rect, close_rect) in hit_tabs {
                                if close_rect.contains(px, py) {
                                    self.close_tab(idx, event_loop);
                                    return;
                                }
                                if tab_rect.contains(px, py) {
                                    let now = Instant::now();
                                    let is_double = self.tab_last_click.is_some_and(|(lidx, t)| {
                                        lidx == idx && now.duration_since(t) < Duration::from_millis(380)
                                    });
                                    self.usage.open = false;
                                    self.monitor.open = false;
                                    self.commands.open = false;
                                    self.servers.open = false;
                                    self.docker.open = false;
                                    self.git.open = false;
                                    self.markdown.open = false;
                                    self.settings.close();
                                    self.select_tab(idx);
                                    if is_double {
                                        self.tab_last_click = None;
                                        self.dragging_tab = None;
                                        self.start_tab_rename(idx);
                                    } else {
                                        self.tab_last_click = Some((idx, now));
                                        self.dragging_tab = Some((idx, px, false));
                                    }
                                    return;
                                }
                            }
                            // Empty tab bar / title bar strip: drag the window, double-click zooms
                            #[cfg(target_os = "macos")]
                            {
                                if let Some(window) = self.window.clone() {
                                    let now = Instant::now();
                                    let double = self.titlebar_last_click.is_some_and(|(t, lx, ly)| {
                                        now.duration_since(t) < Duration::from_millis(400)
                                            && (px - lx).abs() < 4.0
                                            && (py - ly).abs() < 4.0
                                    });
                                    if double {
                                        self.titlebar_last_click = None;
                                        window.set_maximized(!window.is_maximized());
                                    } else {
                                        self.titlebar_last_click = Some((now, px, py));
                                        let _ = window.drag_window();
                                    }
                                }
                            }
                            return;
                        }

                        // Clicks inside full-screen Settings view
                        if self.settings.open {
                            if let Some(r) = self.hit_zones.settings_reset_all_btn {
                                if r.contains(px, py) {
                                    self.reset_all_settings();
                                    return;
                                }
                            }
                            let font_btns = self.hit_zones.settings_font_btns.clone();
                            for (idx, (target, row_r, minus_r, plus_r)) in font_btns.into_iter().enumerate() {
                                if minus_r.contains(px, py) {
                                    self.settings.selected = idx;
                                    self.settings.recording_shortcut = None;
                                    self.settings.error = None;
                                    self.adjust_view_font_size(target, -1.0);
                                    return;
                                }
                                if plus_r.contains(px, py) {
                                    self.settings.selected = idx;
                                    self.settings.recording_shortcut = None;
                                    self.settings.error = None;
                                    self.adjust_view_font_size(target, 1.0);
                                    return;
                                }
                                if row_r.contains(px, py) {
                                    self.settings.selected = idx;
                                    self.settings.recording_shortcut = None;
                                    self.settings.error = None;
                                    self.request_redraw();
                                    return;
                                }
                            }
                            let font_fam_btns = self.hit_zones.settings_font_family_btns.clone();
                            for (fpath, r) in font_fam_btns {
                                if r.contains(px, py) {
                                    self.settings.selected = SettingsTabState::FONT_FAMILY_ROW;
                                    self.settings.recording_shortcut = None;
                                    self.settings.error = None;
                                    self.set_font_preset(&fpath);
                                    return;
                                }
                            }
                            let theme_btns = self.hit_zones.settings_theme_btns.clone();
                            for (tname, r) in theme_btns {
                                if r.contains(px, py) {
                                    self.settings.selected = SettingsTabState::THEME_ROW;
                                    self.settings.recording_shortcut = None;
                                    self.settings.error = None;
                                    self.set_theme(tname);
                                    return;
                                }
                            }
                            let sc_btns = self.hit_zones.settings_shortcut_btns.clone();
                            for (i, (target, row_r, change_r, reset_r)) in sc_btns.into_iter().enumerate() {
                                let row_idx = SettingsTabState::FIRST_SHORTCUT_ROW + i;
                                if reset_r.contains(px, py) {
                                    self.settings.selected = row_idx;
                                    self.reset_shortcut(target);
                                    return;
                                }
                                if change_r.contains(px, py) {
                                    self.settings.selected = row_idx;
                                    if self.settings.recording_shortcut == Some(target) {
                                        self.settings.recording_shortcut = None;
                                    } else {
                                        self.settings.recording_shortcut = Some(target);
                                    }
                                    self.settings.error = None;
                                    self.request_redraw();
                                    return;
                                }
                                if row_r.contains(px, py) {
                                    self.settings.selected = row_idx;
                                    self.settings.recording_shortcut = Some(target);
                                    self.settings.error = None;
                                    self.request_redraw();
                                    return;
                                }
                            }
                            if let Some(r) = self.hit_zones.settings_panel_toggle_btn {
                                if r.contains(px, py) {
                                    self.toggle_panel_server();
                                    return;
                                }
                            }
                            if let Some(r) = self.hit_zones.settings_panel_copy_url_btn {
                                if r.contains(px, py) {
                                    self.copy_panel_url();
                                    return;
                                }
                            }
                            if let Some(r) = self.hit_zones.settings_panel_copy_token_btn {
                                if r.contains(px, py) {
                                    self.copy_panel_token();
                                    return;
                                }
                            }
                            if let Some(r) = self.hit_zones.settings_panel_copy_pairing_btn {
                                if r.contains(px, py) {
                                    self.copy_panel_pairing_json();
                                    return;
                                }
                            }
                            if let Some(r) = self.hit_zones.settings_panel_regen_btn {
                                if r.contains(px, py) {
                                    self.regenerate_panel_token();
                                    return;
                                }
                            }
                            if self.settings.recording_shortcut.is_some() {
                                self.settings.recording_shortcut = None;
                                self.settings.error = None;
                                self.request_redraw();
                            }
                            return;
                        }

                        // Clicks inside full-screen Docker view
                        if self.docker.open {
                            if let Some(r) = self.hit_zones.docker_add_btn {
                                if r.contains(px, py) {
                                    self.open_docker_add_form();
                                    return;
                                }
                            }
                            if let Some(r) = self.hit_zones.docker_down_all_btn {
                                if r.contains(px, py) {
                                    self.down_all_docker();
                                    return;
                                }
                            }
                            if self.docker.form.is_some() {
                                if let Some(r) = self.hit_zones.docker_form_cancel_btn {
                                    if r.contains(px, py) {
                                        self.docker.form = None;
                                        self.request_redraw();
                                        return;
                                    }
                                }
                                if let Some(r) = self.hit_zones.docker_form_submit_btn {
                                    if r.contains(px, py) {
                                        self.submit_docker_form();
                                        return;
                                    }
                                }
                            }
                            let cont_rows = self.hit_zones.docker_container_rows.clone();
                            for row in cont_rows {
                                if row.rebuild_btn.is_some_and(|r| r.contains(px, py)) {
                                    self.docker.set_focus(DockerFocus::Containers);
                                    self.docker.container_selected = row.index;
                                    self.rebuild_container_project(row.index);
                                    self.request_redraw();
                                    return;
                                }
                                if row.stop_btn.contains(px, py) {
                                    self.docker.set_focus(DockerFocus::Containers);
                                    self.docker.container_selected = row.index;
                                    if let Some((id, name)) = self
                                        .docker
                                        .container_list()
                                        .get(row.index)
                                        .map(|c| (c.id.clone(), c.name.clone()))
                                    {
                                        self.stop_container(id, name);
                                    }
                                    self.request_redraw();
                                    return;
                                }
                                if row.row_rect.contains(px, py) {
                                    self.docker.set_focus(DockerFocus::Containers);
                                    self.docker.container_selected = row.index;
                                    self.request_redraw();
                                    return;
                                }
                            }
                            if self
                                .hit_zones
                                .docker_dirs_area
                                .is_some_and(|r| r.contains(px, py))
                            {
                                self.docker.set_focus(DockerFocus::Dirs);
                                self.request_redraw();
                            }
                            let dock_rows = self.hit_zones.docker_rows.clone();
                            for row in dock_rows {
                                if row.up_btn.contains(px, py) {
                                    self.docker.selected = row.index;
                                    self.run_docker_action(row.id, ComposeAction::Up);
                                    return;
                                }
                                if row.rebuild_btn.contains(px, py) {
                                    self.docker.selected = row.index;
                                    self.docker.set_focus(DockerFocus::Dirs);
                                    self.rebuild_docker_dir(row.id);
                                    return;
                                }
                                if row.down_btn.contains(px, py) {
                                    self.docker.selected = row.index;
                                    self.run_docker_action(row.id, ComposeAction::Down);
                                    return;
                                }
                                if row.edit_btn.contains(px, py) {
                                    self.docker.selected = row.index;
                                    self.open_docker_edit_form(row.id);
                                    return;
                                }
                                if row.delete_btn.contains(px, py) {
                                    self.delete_docker_dir(row.id);
                                    return;
                                }
                                if row.row_rect.contains(px, py) {
                                    if self.docker.selected != row.index {
                                        self.docker.selected = row.index;
                                        self.docker.log_scroll = 0;
                                    }
                                    self.request_redraw();
                                    return;
                                }
                            }
                            return;
                        }

                        // Clicks inside full-screen Servers view
                        if self.servers.open {
                            self.handle_servers_click(px, py);
                            return;
                        }

                        // Clicks inside full-screen Markdown viewer
                        if self.markdown.open {
                            self.handle_markdown_click(px, py);
                            return;
                        }

                        // Clicks inside full-screen Commands view
                        if self.commands.open {
                            if let Some(r) = self.hit_zones.cmd_add_btn {
                                if r.contains(px, py) {
                                    self.open_add_command_form();
                                    return;
                                }
                            }
                            if let Some(r) = self.hit_zones.cmd_stop_all_btn {
                                if r.contains(px, py) {
                                    let cb = self.command_event_cb();
                                    let n = self.commands.manager.stop_all(cb);
                                    if n > 0 {
                                        self.show_toast(format!("Stopping {n} command(s)..."));
                                    }
                                    return;
                                }
                            }
                            if self.commands.form.is_some() {
                                if let Some(r) = self.hit_zones.cmd_form_name_field {
                                    if r.contains(px, py) {
                                        if let Some(ref mut f) = self.commands.form {
                                            f.active_field = CommandFormField::Name;
                                        }
                                        self.last_input = Instant::now();
                                        self.cursor_blink_on = true;
                                        self.request_redraw();
                                        return;
                                    }
                                }
                                if let Some(r) = self.hit_zones.cmd_form_cmd_field {
                                    if r.contains(px, py) {
                                        if let Some(ref mut f) = self.commands.form {
                                            f.active_field = CommandFormField::Command;
                                        }
                                        self.last_input = Instant::now();
                                        self.cursor_blink_on = true;
                                        self.request_redraw();
                                        return;
                                    }
                                }
                                if let Some(r) = self.hit_zones.cmd_form_dir_field {
                                    if r.contains(px, py) {
                                        if let Some(ref mut f) = self.commands.form {
                                            f.active_field = CommandFormField::Directory;
                                        }
                                        self.last_input = Instant::now();
                                        self.cursor_blink_on = true;
                                        self.request_redraw();
                                        return;
                                    }
                                }
                                if let Some(r) = self.hit_zones.cmd_form_primary_btn {
                                    if r.contains(px, py) {
                                        let is_add = self
                                            .commands
                                            .form
                                            .as_ref()
                                            .map(|f| matches!(f.mode, CommandFormMode::Add))
                                            .unwrap_or(false);
                                        self.submit_command_form(is_add);
                                        return;
                                    }
                                }
                                if let Some(r) = self.hit_zones.cmd_form_secondary_btn {
                                    if r.contains(px, py) {
                                        let is_edit = self
                                            .commands
                                            .form
                                            .as_ref()
                                            .map(|f| matches!(f.mode, CommandFormMode::Edit(_)))
                                            .unwrap_or(false);
                                        // In Add mode: "Save Only" (run_after = false)
                                        // In Edit mode: "Save & Run" (run_after = true)
                                        self.submit_command_form(is_edit);
                                        return;
                                    }
                                }
                                if let Some(r) = self.hit_zones.cmd_form_cancel_btn {
                                    if r.contains(px, py) {
                                        self.commands.form = None;
                                        self.request_redraw();
                                        return;
                                    }
                                }
                            }
                            let cmd_rows = self.hit_zones.cmd_rows.clone();
                            for row in cmd_rows {
                                if row.toggle_btn.contains(px, py) {
                                    self.commands.selected = row.index;
                                    self.commands.log_scroll = 0;
                                    self.toggle_command_run(row.id);
                                    return;
                                }
                                if row.edit_btn.contains(px, py) {
                                    self.commands.selected = row.index;
                                    self.open_edit_command_form(row.id);
                                    return;
                                }
                                if row.delete_btn.contains(px, py) {
                                    self.delete_command(row.id);
                                    return;
                                }
                                if row.row_rect.contains(px, py) {
                                    self.commands.selected = row.index;
                                    self.commands.log_scroll = 0;
                                    self.request_redraw();
                                    return;
                                }
                            }
                            return;
                        }

                        // Clicks inside full-screen Git & GitHub Projects view
                        if self.git.open {
                            let _ = self.handle_git_click(px, py);
                            return;
                        }

                        // Clicks inside full-screen System Monitor view
                        if self.monitor.open {
                            if let Some(r) = self.hit_zones.monitor_refresh_btn {
                                if r.contains(px, py) {
                                    self.monitor.refresh();
                                    self.show_toast("Refreshed system monitor");
                                    return;
                                }
                            }
                            let sort_btns = self.hit_zones.monitor_sort_btns.clone();
                            for (sort, r) in sort_btns {
                                if r.contains(px, py) {
                                    self.monitor.set_sort(sort);
                                    self.request_redraw();
                                    return;
                                }
                            }
                            let proc_rows = self.hit_zones.monitor_proc_rows.clone();
                            for (idx, r) in proc_rows {
                                if r.contains(px, py) {
                                    if idx < self.monitor.visible_len() {
                                        self.monitor.selected = idx;
                                    }
                                    self.request_redraw();
                                    return;
                                }
                            }
                            return;
                        }

                        // Clicks inside full-screen Usage view
                        if self.usage.open {
                            if let Some(r) = self.hit_zones.usage_refresh_btn {
                                if r.contains(px, py) {
                                    self.trigger_usage_scan(true);
                                    self.show_toast("Refreshing agent usage...");
                                    return;
                                }
                            }
                            let range_btns = self.hit_zones.usage_range_btns.clone();
                            for (range, r) in range_btns {
                                if r.contains(px, py) {
                                    self.usage.range = range;
                                    self.usage.scroll = 0;
                                    self.request_redraw();
                                    return;
                                }
                            }
                            return;
                        }

                        // Dragging right edge of left Agents sidebar to resize
                        if self.cfg.show_agents_sidebar
                            && self
                                .hit_zones
                                .agents_sidebar_resize_handle
                                .is_some_and(|r| r.contains(px, py))
                        {
                            self.resizing_agents_sidebar = true;
                            self.hovered_agents_resize = true;
                            if let Some(ref win) = self.window {
                                win.set_cursor(CursorIcon::EwResize);
                            }
                            self.request_redraw();
                            return;
                        }

                        // Clicks inside left Agents sidebar
                        if self.cfg.show_agents_sidebar
                            && self.hit_zones.agents_sidebar_area.is_some_and(|r| r.contains(px, py))
                        {
                            if self
                                .hit_zones
                                .agents_sidebar_close_btn
                                .is_some_and(|r| r.contains(px, py))
                            {
                                self.toggle_agents_sidebar();
                                return;
                            }
                            let filter_btns = self.hit_zones.agents_filter_btns.clone();
                            for (filter, r) in filter_btns {
                                if r.contains(px, py) {
                                    self.agents_sidebar.filter = filter;
                                    self.agents_sidebar.scroll = 0;
                                    self.request_redraw();
                                    return;
                                }
                            }
                            let approval_btns = self.hit_zones.agents_approval_btns.clone();
                            for (id, decision, r) in approval_btns {
                                if r.contains(px, py) {
                                    let summary = self
                                        .agents_sidebar
                                        .pending_approvals
                                        .iter()
                                        .find(|a| a.id == id)
                                        .map(|a| {
                                            if !a.command.is_empty() {
                                                a.command.clone()
                                            } else {
                                                a.tool.clone()
                                            }
                                        })
                                        .unwrap_or_else(|| id.clone());
                                    self.agents_sidebar.dismiss_approval(&id);
                                    self.notify_panel_approval_dismissed(&id);
                                    if let Some(ref srv) = self.approval_server {
                                        srv.resolve(&id, decision);
                                    }
                                    let short: String = summary.chars().take(48).collect();
                                    self.show_toast(format!("{}: {short}", decision.label()));
                                    self.request_redraw();
                                    return;
                                }
                            }
                            let agent_rows = self.hit_zones.agents_rows.clone();
                            for (entry_idx, r) in agent_rows {
                                if r.contains(px, py) {
                                    if let Some(entry) =
                                        self.agents_sidebar.entries.get(entry_idx).cloned()
                                    {
                                        match entry.source {
                                            AgentSource::Tab { tab_index, .. } => {
                                                self.select_tab(tab_index);
                                            }
                                            AgentSource::External => {
                                                let home = dirs::home_dir();
                                                let dir = shorten_cwd(&entry.cwd, home.as_deref());
                                                self.show_toast(format!(
                                                    "{} ({}) · PID {} · {}",
                                                    entry.name,
                                                    entry.status.label(),
                                                    entry.pid,
                                                    dir
                                                ));
                                            }
                                        }
                                    }
                                    return;
                                }
                            }
                            return;
                        }

                        // Clicks inside floating scrollback search bar
                        if self.search.open {
                            if self.hit_zones.search_close_btn.is_some_and(|r| r.contains(px, py)) {
                                self.search.close();
                                self.request_redraw();
                                return;
                            }
                            if self.hit_zones.search_prev_btn.is_some_and(|r| r.contains(px, py)) {
                                self.search_step(false);
                                return;
                            }
                            if self.hit_zones.search_next_btn.is_some_and(|r| r.contains(px, py)) {
                                self.search_step(true);
                                return;
                            }
                            if self.hit_zones.search_case_btn.is_some_and(|r| r.contains(px, py)) {
                                self.search.case_sensitive = !self.search.case_sensitive;
                                self.refresh_search(true);
                                self.request_redraw();
                                return;
                            }
                            if self.hit_zones.search_bar.is_some_and(|r| r.contains(px, py)) {
                                return;
                            }
                        }

                        // Clicks on bottom status bar CWD breadcrumbs
                        if self.cfg.show_status_bar
                            && (py as usize) >= self.win_h.saturating_sub(STATUS_BAR_H)
                        {
                            let clicked_dir = self
                                .hit_zones
                                .status_cwd_segments
                                .iter()
                                .find(|(_, r)| r.contains(px, py))
                                .map(|(p, _)| p.clone());
                            if let Some(dir) = clicked_dir {
                                let alt_screen = self
                                    .tabs
                                    .get(self.active_tab)
                                    .and_then(|t| t.grid.lock().ok())
                                    .is_some_and(|g| g.is_alt_screen());
                                if self.modifiers.alt_key() || alt_screen {
                                    self.open_path(&dir);
                                } else {
                                    self.cd_to_path(&dir);
                                }
                                return;
                            }
                        }

                        // Cmd+Click (macOS) / Ctrl+Click (Linux) activates hovered links, files, and dirs.
                        // Option/Alt+Click on a directory reveals it in Finder / file manager.
                        if let Some((_, _, _, target)) = self.hovered_link.clone() {
                            match target {
                                ClickTarget::Directory(path) if self.modifiers.alt_key() => {
                                    self.open_path(&path);
                                    return;
                                }
                                ClickTarget::Directory(path) if self.cmd_or_ctrl() => {
                                    let alt_screen = self
                                        .tabs
                                        .get(self.active_tab)
                                        .and_then(|t| t.grid.lock().ok())
                                        .is_some_and(|g| g.is_alt_screen());
                                    if alt_screen {
                                        self.open_path(&path);
                                    } else {
                                        self.cd_to_path(&path);
                                    }
                                    return;
                                }
                                ClickTarget::File(path)
                                    if is_markdown_path(&path) && self.modifiers.alt_key() =>
                                {
                                    self.open_path(&path);
                                    return;
                                }
                                ClickTarget::File(path)
                                    if is_markdown_path(&path) && self.cmd_or_ctrl() =>
                                {
                                    self.open_markdown_file(path);
                                    return;
                                }
                                ClickTarget::File(path) if self.cmd_or_ctrl() => {
                                    self.open_path(&path);
                                    return;
                                }
                                ClickTarget::Url(url) if self.cmd_or_ctrl() => {
                                    self.open_url(&url);
                                    return;
                                }
                                ClickTarget::Command(cmd) if self.cmd_or_ctrl() => {
                                    self.open_command_in_new_tab(&cmd);
                                    return;
                                }
                                _ => {}
                            }
                        }

                        // Terminal viewport selection (single, double = word, triple = line)
                        if let Some(cell) = self.pixel_to_cell(px, py) {
                            if self.last_click.elapsed() < Duration::from_millis(380) {
                                self.click_count = (self.click_count % 3) + 1;
                            } else {
                                self.click_count = 1;
                            }
                            self.last_click = Instant::now();

                            if let Some(tab) = self.tabs.get_mut(self.active_tab) {
                                if self.click_count == 3 {
                                    let cols = tab.grid.lock().map(|g| g.cols).unwrap_or(80);
                                    tab.selection = Some(((cell.0, 0), (cell.0, cols - 1)));
                                    self.selecting = false;
                                    self.selection_pending_copy = true;
                                } else if self.click_count == 2 {
                                    let sel = tab.grid.lock().ok().and_then(|g| {
                                        let row = g.visible_row(cell.0)?;
                                        let mut l = cell.1;
                                        let mut r = cell.1;
                                        let is_word = |c: char| !c.is_whitespace();
                                        while l > 0 && is_word(row[l - 1].ch) {
                                            l -= 1;
                                        }
                                        while r + 1 < row.len() && is_word(row[r + 1].ch) {
                                            r += 1;
                                        }
                                        Some(((cell.0, l), (cell.0, r)))
                                    });
                                    tab.selection = sel;
                                    self.selecting = false;
                                    self.selection_pending_copy = sel.is_some();
                                } else {
                                    tab.selection = Some((cell, cell));
                                    self.selecting = true;
                                    self.selection_pending_copy = true;
                                }
                            }
                            self.request_redraw();
                        }
                    }
                    (MouseButton::Left, ElementState::Released) => {
                        if self.resizing_agents_sidebar {
                            self.resizing_agents_sidebar = false;
                            let _ = self.cfg.save();
                            let over_handle = self.cfg.show_agents_sidebar
                                && self
                                    .hit_zones
                                    .agents_sidebar_resize_handle
                                    .is_some_and(|r| r.contains(px, py));
                            self.hovered_agents_resize = over_handle;
                            if let Some(ref win) = self.window {
                                win.set_cursor(if over_handle {
                                    CursorIcon::EwResize
                                } else {
                                    CursorIcon::Default
                                });
                            }
                            self.request_redraw();
                            return;
                        }
                        self.dragging_tab = None;
                        let should_copy = self.selecting || self.selection_pending_copy;
                        self.selecting = false;
                        self.selection_pending_copy = false;
                        // Clear degenerate 1-cell click selection
                        let mut cleared = false;
                        if let Some(tab) = self.tabs.get_mut(self.active_tab) {
                            if let Some((a, b)) = tab.selection {
                                if a == b && self.click_count == 1 {
                                    tab.selection = None;
                                    cleared = true;
                                }
                            }
                        }
                        if cleared {
                            if !self.cmd_or_ctrl() && !self.modifiers.alt_key() {
                                if let Some((_, _, _, ClickTarget::Command(cmd))) =
                                    self.hovered_link.clone()
                                {
                                    self.copy_command(&cmd);
                                }
                            }
                            self.request_redraw();
                        } else if should_copy && self.cfg.copy_on_select {
                            self.copy_selection();
                        }
                    }
                    (MouseButton::Right, ElementState::Pressed) => {
                        let overlay_open = self.palette.open
                            || self.usage.open
                            || self.monitor.open
                            || self.commands.open
                            || self.servers.open
                            || self.settings.open
                            || self.docker.open
                            || self.git.open;
                        if self.cfg.show_agents_sidebar && !overlay_open {
                            let hit_pid = self
                                .hit_zones
                                .agents_rows
                                .iter()
                                .find(|(_, r)| r.contains(px, py))
                                .and_then(|(idx, _)| self.agents_sidebar.entries.get(*idx))
                                .map(|e| e.pid);
                            if let Some(pid) = hit_pid {
                                self.agents_sidebar.context_menu = Some(AgentContextMenu {
                                    pid,
                                    x: px.round() as i32,
                                    y: py.round() as i32,
                                    hovered_item: None,
                                });
                                self.request_redraw();
                                return;
                            }
                        }
                        if self.agents_sidebar.context_menu.take().is_some() {
                            self.request_redraw();
                        }
                    }
                    (MouseButton::Middle, ElementState::Pressed) => {
                        self.paste_clipboard();
                    }
                    _ => {}
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let delta = match delta {
                    MouseScrollDelta::LineDelta(x, y) => MouseScrollDelta::LineDelta(x, y),
                    MouseScrollDelta::PixelDelta(p) => MouseScrollDelta::PixelDelta(
                        winit::dpi::PhysicalPosition::new(
                            p.x / self.scale_factor,
                            p.y / self.scale_factor,
                        ),
                    ),
                };
                if self.agents_sidebar.context_menu.take().is_some() {
                    self.request_redraw();
                }
                if self.palette.open {
                    let lines = match delta {
                        MouseScrollDelta::LineDelta(_, y) => y as isize,
                        MouseScrollDelta::PixelDelta(p) => (p.y / 24.0).round() as isize,
                    };
                    if !self.palette.results.is_empty() {
                        if lines > 0 {
                            self.palette.selected = self.palette.selected.saturating_sub(1);
                        } else if lines < 0 {
                            self.palette.selected =
                                (self.palette.selected + 1).min(self.palette.results.len() - 1);
                        }
                        self.request_redraw();
                    }
                    return;
                }
                if self.settings.open {
                    let lines = match delta {
                        MouseScrollDelta::LineDelta(_, y) => y as isize,
                        MouseScrollDelta::PixelDelta(p) => (p.y / 24.0).round() as isize,
                    };
                    if lines > 0 {
                        self.settings.scroll = self.settings.scroll.saturating_sub(lines as usize);
                        self.request_redraw();
                    } else if lines < 0 {
                        let max_scroll = if self.hit_zones.settings_row_spans.is_empty() {
                            18
                        } else {
                            settings_max_scroll(
                                self.hit_zones.settings_content_h,
                                self.hit_zones.settings_viewport_h,
                            )
                        };
                        self.settings.scroll = (self.settings.scroll.saturating_add((-lines) as usize))
                            .min(max_scroll);
                        self.request_redraw();
                    }
                    return;
                }
                if self.docker.open {
                    let lines = match delta {
                        MouseScrollDelta::LineDelta(_, y) => y as isize,
                        MouseScrollDelta::PixelDelta(p) => (p.y / 24.0).round() as isize,
                    };
                    let (px, py) = self.cursor_pos;
                    let over_logs = self
                        .hit_zones
                        .docker_log_area
                        .map(|r| r.contains(px, py))
                        .unwrap_or(false);
                    let over_containers = self
                        .hit_zones
                        .docker_containers_area
                        .is_some_and(|r| r.contains(px, py));
                    if over_containers {
                        let max_scroll = self.docker.container_list().len().saturating_sub(1);
                        if lines > 0 {
                            self.docker.container_scroll =
                                self.docker.container_scroll.saturating_sub(lines as usize);
                        } else if lines < 0 {
                            self.docker.container_scroll = self
                                .docker
                                .container_scroll
                                .saturating_add((-lines) as usize)
                                .min(max_scroll);
                        }
                    } else if over_logs {
                        if lines > 0 {
                            self.docker.log_scroll =
                                self.docker.log_scroll.saturating_add(lines as usize);
                        } else if lines < 0 {
                            self.docker.log_scroll =
                                self.docker.log_scroll.saturating_sub((-lines) as usize);
                        }
                    } else {
                        let max_scroll = self.docker.len().saturating_sub(1);
                        if lines > 0 {
                            self.docker.scroll =
                                self.docker.scroll.saturating_sub(lines as usize);
                        } else if lines < 0 {
                            self.docker.scroll =
                                (self.docker.scroll.saturating_add((-lines) as usize))
                                    .min(max_scroll);
                        }
                    }
                    self.request_redraw();
                    return;
                }
                if self.markdown.open {
                    let delta_px = match delta {
                        MouseScrollDelta::LineDelta(_, y) => (-y * 42.0).round() as i32,
                        MouseScrollDelta::PixelDelta(p) => (-p.y).round() as i32,
                    };
                    if delta_px != 0 {
                        self.scroll_markdown(delta_px);
                    }
                    return;
                }
                if self.servers.open {
                    let lines = match delta {
                        MouseScrollDelta::LineDelta(_, y) => y as isize,
                        MouseScrollDelta::PixelDelta(p) => (p.y / 24.0).round() as isize,
                    };
                    let (px, py) = self.cursor_pos;
                    let over_env_vars = self
                        .hit_zones
                        .srv_env_var_area
                        .is_some_and(|r| r.contains(px, py));
                    let over_stacks = self
                        .hit_zones
                        .srv_stack_area
                        .is_some_and(|r| r.contains(px, py));
                    let over_commands = self
                        .hit_zones
                        .srv_cmd_area
                        .is_some_and(|r| r.contains(px, py));
                    if over_env_vars {
                        if let Some(env) = self.servers.remote_env.as_mut() {
                            let max_scroll = env.rows.len().saturating_sub(1);
                            if lines > 0 {
                                env.var_scroll = env.var_scroll.saturating_sub(lines as usize);
                            } else if lines < 0 {
                                env.var_scroll = env.var_scroll.saturating_add((-lines) as usize).min(max_scroll);
                            }
                        }
                    } else if over_stacks {
                        let n = self
                            .servers
                            .selected_id()
                            .and_then(|id| self.servers.inspections.get(&id))
                            .and_then(|c| c.inspection.as_ref())
                            .map_or(0, |i| i.stacks.len());
                        let max_scroll = n.saturating_sub(1);
                        if lines > 0 {
                            self.servers.stack_scroll = self.servers.stack_scroll.saturating_sub(lines as usize);
                        } else if lines < 0 {
                            self.servers.stack_scroll = self.servers.stack_scroll.saturating_add((-lines) as usize).min(max_scroll);
                        }
                    } else if over_commands {
                        let n = self
                            .servers
                            .selected_id()
                            .and_then(|id| self.servers.manager.find_by_id(id))
                            .map_or(0, |s| s.commands.len());
                        let max_scroll = n.saturating_sub(1);
                        if lines > 0 {
                            self.servers.cmd_scroll = self.servers.cmd_scroll.saturating_sub(lines as usize);
                        } else if lines < 0 {
                            self.servers.cmd_scroll = self.servers.cmd_scroll.saturating_add((-lines) as usize).min(max_scroll);
                        }
                    } else {
                        let max_scroll = self.servers.manager.entries.len().saturating_sub(1);
                        if lines > 0 {
                            self.servers.scroll = self.servers.scroll.saturating_sub(lines as usize);
                        } else if lines < 0 {
                            self.servers.scroll = self.servers.scroll.saturating_add((-lines) as usize).min(max_scroll);
                        }
                    }
                    self.request_redraw();
                    return;
                }
                if self.commands.open {
                    let lines = match delta {
                        MouseScrollDelta::LineDelta(_, y) => y as isize,
                        MouseScrollDelta::PixelDelta(p) => (p.y / 24.0).round() as isize,
                    };
                    let (px, py) = self.cursor_pos;
                    let over_logs = self
                        .hit_zones
                        .cmd_log_area
                        .map(|r| r.contains(px, py))
                        .unwrap_or(false);
                    if over_logs {
                        if lines > 0 {
                            self.commands.log_scroll =
                                self.commands.log_scroll.saturating_add(lines as usize);
                        } else if lines < 0 {
                            self.commands.log_scroll =
                                self.commands.log_scroll.saturating_sub((-lines) as usize);
                        }
                    } else {
                        let max_scroll = self.commands.manager.entries.len().saturating_sub(1);
                        if lines > 0 {
                            self.commands.scroll =
                                self.commands.scroll.saturating_sub(lines as usize);
                        } else if lines < 0 {
                            self.commands.scroll =
                                (self.commands.scroll.saturating_add((-lines) as usize))
                                    .min(max_scroll);
                        }
                    }
                    self.request_redraw();
                    return;
                }
                if self.git.open {
                    let lines = match delta {
                        MouseScrollDelta::LineDelta(_, y) => y as isize,
                        MouseScrollDelta::PixelDelta(p) => (p.y / 24.0).round() as isize,
                    };
                    let max_scroll = self.git.visible.len().saturating_sub(1);
                    if lines > 0 {
                        self.git.scroll = self.git.scroll.saturating_sub(lines as usize);
                        self.request_redraw();
                    } else if lines < 0 {
                        self.git.scroll =
                            (self.git.scroll.saturating_add((-lines) as usize)).min(max_scroll);
                        self.request_redraw();
                    }
                    return;
                }
                if self.monitor.open {
                    let lines = match delta {
                        MouseScrollDelta::LineDelta(_, y) => y as isize,
                        MouseScrollDelta::PixelDelta(p) => (p.y / 24.0).round() as isize,
                    };
                    let max_scroll = self.monitor.visible_len().saturating_sub(1);
                    if lines > 0 {
                        self.monitor.scroll = self.monitor.scroll.saturating_sub(lines as usize);
                        self.request_redraw();
                    } else if lines < 0 {
                        self.monitor.scroll =
                            (self.monitor.scroll.saturating_add((-lines) as usize)).min(max_scroll);
                        self.request_redraw();
                    }
                    return;
                }
                if self.usage.open {
                    let lines = match delta {
                        MouseScrollDelta::LineDelta(_, y) => y as isize,
                        MouseScrollDelta::PixelDelta(p) => (p.y / 24.0).round() as isize,
                    };
                    if lines > 0 {
                        self.usage.scroll = self.usage.scroll.saturating_sub(lines as usize);
                        self.request_redraw();
                    } else if lines < 0 {
                        self.usage.scroll = self.usage.scroll.saturating_add((-lines) as usize);
                        self.request_redraw();
                    }
                    return;
                }
                if self.cfg.show_agents_sidebar
                    && self
                        .hit_zones
                        .agents_sidebar_area
                        .is_some_and(|r| r.contains(self.cursor_pos.0, self.cursor_pos.1))
                {
                    let lines = match delta {
                        MouseScrollDelta::LineDelta(_, y) => y as isize,
                        MouseScrollDelta::PixelDelta(p) => (p.y / 24.0).round() as isize,
                    };
                    let max_scroll = self.agents_sidebar.filtered_len().saturating_sub(1);
                    if lines > 0 {
                        self.agents_sidebar.scroll =
                            self.agents_sidebar.scroll.saturating_sub(lines as usize);
                        self.request_redraw();
                    } else if lines < 0 {
                        self.agents_sidebar.scroll = self
                            .agents_sidebar
                            .scroll
                            .saturating_add((-lines) as usize)
                            .min(max_scroll);
                        self.request_redraw();
                    }
                    return;
                }
                let lines = self.accumulate_scroll_lines(delta, 14.0, 3.0);
                if lines != 0 {
                    // Shift+wheel bypasses app mouse tracking to scroll local scrollback.
                    // A disconnected SSH tab has no app to report to, so always scroll locally.
                    let bypass_tracking = self.modifiers.shift_key()
                        || self.tabs.get(self.active_tab).is_some_and(|t| t.is_disconnected_remote());
                    let tracking = if bypass_tracking {
                        None
                    } else {
                        self.tabs.get(self.active_tab).and_then(|tab| {
                            tab.grid
                                .lock()
                                .ok()
                                .and_then(|g| g.mouse_tracking().then_some(g.mouse_sgr))
                        })
                    };
                    if let Some(sgr) = tracking {
                        let (row, col) = self
                            .pixel_to_cell(self.cursor_pos.0, self.cursor_pos.1)
                            .unwrap_or((0, 0));
                        let report = encode_mouse_wheel(
                            lines > 0,
                            col,
                            row,
                            self.modifiers.shift_key(),
                            self.modifiers.alt_key(),
                            self.modifiers.control_key(),
                            sgr,
                        );
                        if let Some(tab) = self.tabs.get_mut(self.active_tab) {
                            for _ in 0..lines.unsigned_abs().min(10) {
                                tab.write_bytes(&report);
                            }
                        }
                        return;
                    }
                    if let Some(tab) = self.tabs.get(self.active_tab) {
                        if let Ok(mut g) = tab.grid.lock() {
                            g.scroll_view(lines);
                        }
                    }
                    self.hovered_cell = None;
                    self.update_hovered_link();
                    self.request_redraw();
                }
            }
            WindowEvent::RedrawRequested => {
                #[cfg(target_os = "macos")]
                {
                    if self.refresh_mac_chrome() {
                        self.resize_all_tabs();
                    }
                }
                self.redraw();
            }
            _ => {}
        }
    }
}


fn truncate_tail(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars {
        return s.to_string();
    }
    let keep = max_chars.saturating_sub(1);
    let tail: String = s.chars().skip(count - keep).collect();
    format!("…{tail}")
}

pub(crate) fn shell_escape_path(path: &std::path::Path) -> String {
    let s = path.to_string_lossy();
    let needs_quotes = s.is_empty()
        || s.chars().any(|c| {
            c.is_whitespace()
                || matches!(
                    c,
                    '\'' | '"'
                        | '\\'
                        | '$'
                        | '`'
                        | '!'
                        | '&'
                        | '|'
                        | ';'
                        | '('
                        | ')'
                        | '<'
                        | '>'
                        | '*'
                        | '?'
                        | '['
                        | ']'
                        | '{'
                        | '}'
                        | '#'
                        | '~'
                )
        });
    if !needs_quotes {
        return s.into_owned();
    }
    let mut out = String::with_capacity(s.len() + 2);
    out.push('\'');
    for ch in s.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

pub fn run_gui(opts: AppOptions) -> Result<(), String> {
    let event_loop = EventLoop::<UserEvent>::with_user_event()
        .build()
        .map_err(|e| format!("event loop error: {e}"))?;
    let proxy = event_loop.create_proxy();
    let mut app = TerminalApp::new(proxy, opts)?;
    event_loop
        .run_app(&mut app)
        .map_err(|e| format!("run_app error: {e}"))
}

#[cfg(test)]
mod path_escape_tests {
    use super::shell_escape_path;
    use std::path::Path;

    #[test]
    fn escapes_spaces_and_quotes() {
        assert_eq!(shell_escape_path(Path::new("/tmp/foo.txt")), "/tmp/foo.txt");
        assert_eq!(
            shell_escape_path(Path::new("/tmp/my file.txt")),
            "'/tmp/my file.txt'"
        );
        assert_eq!(
            shell_escape_path(Path::new("/tmp/it's here")),
            "'/tmp/it'\\''s here'"
        );
    }
}
