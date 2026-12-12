//! Servers tab state & keyboard / mouse controller.

use crate::servers::{ServerError, ServerManager, ssh_argv};
use crate::terminal::TerminalTab;
use crate::ui::app::{CONFIRM_WINDOW, TerminalApp};
use crate::ui::key_encoding::matches_shortcut_key;
use crate::ui::renderer::{ServerDeleteTarget, ServerFormFieldView, ServerFormView};
use crate::ui::text_input::TextInput;
use crate::ui::widgets::text_input_key::{TextInputOutcome, apply_text_input_key};
use std::time::Instant;
use winit::event_loop::ActiveEventLoop;
use winit::keyboard::{Key, KeyCode, NamedKey, PhysicalKey};

// Field indices of the server form (the order inputs are stored and Tab cycles through).
const SF_NAME: usize = 0;
const SF_TARGET: usize = 1;
const SF_PORT: usize = 2;
const SF_IDENTITY: usize = 3;
const SF_STARTUP: usize = 4;
// Field indices of the saved-command form.
const CF_NAME: usize = 0;
const CF_COMMAND: usize = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ServerFormKind {
    /// `None` = add a new server, `Some(id)` = edit that server.
    Server(Option<u64>),
    /// A saved command of `server_id`; `edit` as above.
    Command { server_id: u64, edit: Option<u64> },
}

pub(crate) struct ServerFormState {
    pub(crate) kind: ServerFormKind,
    pub(crate) inputs: Vec<TextInput>,
    pub(crate) active: usize,
    pub(crate) error: Option<String>,
}

impl ServerFormState {
    fn new(kind: ServerFormKind, values: Vec<String>, active: usize) -> Self {
        Self {
            kind,
            inputs: values.into_iter().map(TextInput::from_string).collect(),
            active,
            error: None,
        }
    }

    /// Moves focus to the next (or previous) field, wrapping around.
    pub(crate) fn cycle(&mut self, backwards: bool) {
        let n = self.inputs.len().max(1);
        self.active = if backwards { (self.active + n - 1) % n } else { (self.active + 1) % n };
    }

    pub(crate) fn view(&self) -> ServerFormView<'_> {
        // (label, placeholder, row, weight) per input, in input order.
        let specs: &[(&'static str, &'static str, usize, i32)] = match self.kind {
            ServerFormKind::Server(_) => &[
                ("Name", "optional", 0, 25),
                ("Target", "user@host", 0, 45),
                ("Port", "22", 0, 12),
                ("Identity file", "optional, e.g. ~/.ssh/id_ed25519", 1, 45),
                ("Startup command", "optional, runs after login", 1, 55),
            ],
            ServerFormKind::Command { .. } => &[
                ("Name", "optional", 0, 30),
                ("Command", "e.g. docker compose logs -f", 0, 70),
            ],
        };
        let (title, submit_label) = match self.kind {
            ServerFormKind::Server(None) => ("ADD SERVER", "Add"),
            ServerFormKind::Server(Some(_)) => ("EDIT SERVER", "Save"),
            ServerFormKind::Command { edit: None, .. } => ("ADD COMMAND", "Add"),
            ServerFormKind::Command { edit: Some(_), .. } => ("EDIT COMMAND", "Save"),
        };
        ServerFormView {
            title,
            submit_label,
            fields: self
                .inputs
                .iter()
                .zip(specs)
                .map(|(input, &(label, placeholder, row, weight))| ServerFormFieldView {
                    label,
                    placeholder,
                    text: input.as_str(),
                    cursor: input.cursor(),
                    row,
                    weight,
                })
                .collect(),
            active: self.active,
            error: self.error.as_deref(),
        }
    }
}

pub(crate) struct ServersTabState {
    pub(crate) open: bool,
    pub(crate) manager: ServerManager,
    pub(crate) selected: usize,
    pub(crate) scroll: usize,
    pub(crate) cmd_scroll: usize,
    pub(crate) form: Option<ServerFormState>,
    /// First press of a delete, waiting for the second one within `CONFIRM_WINDOW`.
    pub(crate) pending_delete: Option<(ServerDeleteTarget, Instant)>,
}

impl ServersTabState {
    pub(crate) fn new() -> Self {
        Self {
            open: false,
            manager: ServerManager::load(),
            selected: 0,
            scroll: 0,
            cmd_scroll: 0,
            form: None,
            pending_delete: None,
        }
    }

    pub(crate) fn clamp_selection(&mut self) {
        let len = self.manager.entries.len();
        self.selected = clamp_index(self.selected, len);
        self.scroll = self.scroll.min(self.selected);
        self.cmd_scroll = 0;
        // A form belongs to the server shown when it was opened.
        self.form = None;
    }

    pub(crate) fn move_selection(&mut self, delta: isize, page_rows: usize) {
        let len = self.manager.entries.len();
        if len == 0 {
            return;
        }
        self.selected = (self.selected as isize + delta).clamp(0, (len - 1) as isize) as usize;
        self.scroll = scroll_for_selection(self.selected, self.scroll, page_rows);
        self.cmd_scroll = 0;
        self.pending_delete = None;
        self.form = None;
    }

    /// Selects the server with `id` (if present) and scrolls it into view.
    pub(crate) fn select_id(&mut self, id: u64, page_rows: usize) {
        if let Some(pos) = self.manager.entries.iter().position(|s| s.id == id) {
            self.selected = pos;
            self.scroll = scroll_for_selection(pos, self.scroll, page_rows);
            self.cmd_scroll = 0;
        }
    }

    pub(crate) fn selected_id(&self) -> Option<u64> {
        self.manager.entries.get(self.selected).map(|s| s.id)
    }

    /// True once while `pending_delete` is expired, clearing it. Lets the event loop redraw
    /// when an armed "Sure?" button should revert.
    pub(crate) fn expire_pending_delete(&mut self) -> bool {
        match self.pending_delete {
            Some((_, since)) if since.elapsed() >= CONFIRM_WINDOW => {
                self.pending_delete = None;
                true
            }
            _ => false,
        }
    }
}

/// Clamps `index` to a valid position in a list of `len` items (0 when empty).
pub(crate) fn clamp_index(index: usize, len: usize) -> usize {
    index.min(len.saturating_sub(1))
}

/// New scroll offset so `selected` is inside the `page_rows` visible rows.
pub(crate) fn scroll_for_selection(selected: usize, scroll: usize, page_rows: usize) -> usize {
    let page = page_rows.max(1);
    if selected < scroll {
        selected
    } else if selected >= scroll + page {
        selected + 1 - page
    } else {
        scroll
    }
}

/// Parses the form's port text: empty means "default" (`None`); anything that is not a
/// number in `u16` range is `InvalidPort`. `0` parses and is rejected by `Server::validate`.
pub(crate) fn parse_port(text: &str) -> Result<Option<u16>, ServerError> {
    let t = text.trim();
    if t.is_empty() {
        return Ok(None);
    }
    t.parse::<u16>().map(Some).map_err(|_| ServerError::InvalidPort)
}

/// The form field an error is about, so focus can jump to it.
pub(crate) fn error_field(kind: ServerFormKind, err: &ServerError) -> Option<usize> {
    match (kind, err) {
        (
            ServerFormKind::Server(_),
            ServerError::EmptyTarget | ServerError::TargetHasWhitespace | ServerError::TargetStartsWithDash,
        ) => Some(SF_TARGET),
        (ServerFormKind::Server(_), ServerError::InvalidPort) => Some(SF_PORT),
        (ServerFormKind::Command { .. }, ServerError::EmptyCommand) => Some(CF_COMMAND),
        _ => None,
    }
}

/// True when `pending` is an un-expired first press for exactly `target`.
pub(crate) fn is_delete_confirmed(
    pending: Option<(ServerDeleteTarget, Instant)>,
    target: ServerDeleteTarget,
) -> bool {
    pending.is_some_and(|(t, since)| t == target && since.elapsed() < CONFIRM_WINDOW)
}

/// Server id of a session tab when it is live (not exited).
fn live_id(server_id: Option<u64>, exited: bool) -> Option<u64> {
    server_id.filter(|_| !exited)
}

/// Position of the session for `id` among `(server_id, exited)` pairs, live or exited as asked.
fn find_session(tabs: impl Iterator<Item = (Option<u64>, bool)>, id: u64, want_exited: bool) -> Option<usize> {
    tabs.into_iter().position(|(sid, exited)| sid == Some(id) && exited == want_exited)
}

/// Index of the live session tab for `server_id`, if any.
pub(crate) fn live_tab_for_server(tabs: &[TerminalTab], server_id: u64) -> Option<usize> {
    find_session(tabs.iter().map(|t| (t.server_id, t.is_exited())), server_id, false)
}

/// Index of an exited ("disconnected") session tab for `server_id`, if any.
pub(crate) fn exited_tab_for_server(tabs: &[TerminalTab], server_id: u64) -> Option<usize> {
    find_session(tabs.iter().map(|t| (t.server_id, t.is_exited())), server_id, true)
}

/// What `connect_server` does, given the server's live / exited tab indices.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ConnectAction {
    Select(usize),
    ReplaceAt(usize),
    ConnectNew,
}

pub(crate) fn connect_action(live: Option<usize>, exited: Option<usize>) -> ConnectAction {
    match (live, exited) {
        (Some(i), _) => ConnectAction::Select(i),
        (None, Some(i)) => ConnectAction::ReplaceAt(i),
        (None, None) => ConnectAction::ConnectNew,
    }
}

/// What a live session tab is showing, as far as typing a saved command is concerned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LiveShell {
    Prompt,
    AltScreen,
    AuthPrompt,
}

/// What `run_server_command` does. `live` is `(tab index, what it shows)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RunAction {
    Send(usize),
    Busy,
    AwaitingLogin,
    ReplaceAt(usize),
    ConnectNew,
}

pub(crate) fn run_action(live: Option<(usize, LiveShell)>, exited: Option<usize>) -> RunAction {
    match (live, exited) {
        (Some((_, LiveShell::AltScreen)), _) => RunAction::Busy,
        (Some((_, LiveShell::AuthPrompt)), _) => RunAction::AwaitingLogin,
        (Some((i, LiveShell::Prompt)), _) => RunAction::Send(i),
        (None, Some(i)) => RunAction::ReplaceAt(i),
        (None, None) => RunAction::ConnectNew,
    }
}

fn is_auth_prompt_line(line: &str) -> bool {
    const KEYWORDS: [&str; 5] = ["password", "passphrase", "verification code", "passcode", "pin for"];
    let l = line.trim().to_lowercase();
    if l.contains("(yes/no") || l.contains("please type 'yes'") {
        return true;
    }
    if !l.ends_with(':') {
        return false;
    }
    KEYWORDS.iter().any(|kw| {
        l.rfind(kw).is_some_and(|at| !l[at + kw.len()..].trim_end_matches(':').contains(':'))
    })
}

/// True when the cursor line is an ssh password / passphrase / code / host-key prompt, where
/// typed text would be taken as a secret or an answer instead of a shell command. `prev` is
/// the row above the cursor, consulted only when the cursor row alone is not a prompt, so a
/// prompt wrapped over two rows is still caught.
pub(crate) fn looks_like_auth_prompt(prev: &str, line: &str) -> bool {
    is_auth_prompt_line(line) || is_auth_prompt_line(&format!("{} {}", prev.trim_end(), line.trim_start()))
}

/// Ids of servers that have at least one live (non-exited) session tab.
pub(crate) fn connected_server_ids(tabs: &[TerminalTab]) -> Vec<u64> {
    let mut ids: Vec<u64> = tabs
        .iter()
        .filter_map(|t| live_id(t.server_id, t.is_exited()))
        .collect();
    ids.sort_unstable();
    ids.dedup();
    ids
}

impl TerminalApp {
    fn touch_input(&mut self) {
        self.last_input = Instant::now();
        self.cursor_blink_on = true;
        self.request_redraw();
    }

    pub(crate) fn open_add_server_form(&mut self) {
        self.servers.pending_delete = None;
        self.servers.form = Some(ServerFormState::new(
            ServerFormKind::Server(None),
            vec![String::new(); 5],
            SF_TARGET,
        ));
        self.touch_input();
    }

    pub(crate) fn open_edit_server_form(&mut self, id: u64) {
        let Some(server) = self.servers.manager.find_by_id(id) else {
            return;
        };
        let values = vec![
            server.name.clone(),
            server.target.clone(),
            server.port.map(|p| p.to_string()).unwrap_or_default(),
            server.identity_file.clone(),
            server.startup_command.clone(),
        ];
        self.servers.pending_delete = None;
        self.servers.form = Some(ServerFormState::new(ServerFormKind::Server(Some(id)), values, SF_TARGET));
        self.touch_input();
    }

    pub(crate) fn open_add_server_command_form(&mut self, server_id: u64) {
        self.servers.pending_delete = None;
        self.servers.form = Some(ServerFormState::new(
            ServerFormKind::Command { server_id, edit: None },
            vec![String::new(); 2],
            CF_COMMAND,
        ));
        self.touch_input();
    }

    pub(crate) fn open_edit_server_command_form(&mut self, server_id: u64, cmd_id: u64) {
        let Some(cmd) = self
            .servers
            .manager
            .find_by_id(server_id)
            .and_then(|s| s.commands.iter().find(|c| c.id == cmd_id))
        else {
            return;
        };
        let values = vec![cmd.name.clone(), cmd.command.clone()];
        self.servers.pending_delete = None;
        self.servers.form = Some(ServerFormState::new(
            ServerFormKind::Command { server_id, edit: Some(cmd_id) },
            values,
            CF_COMMAND,
        ));
        self.touch_input();
    }

    pub(crate) fn submit_server_form(&mut self) {
        let Some(form) = self.servers.form.as_ref() else {
            return;
        };
        let kind = form.kind;
        let texts: Vec<String> = form.inputs.iter().map(|i| i.as_str().trim().to_string()).collect();
        let page_rows = self.hit_zones.srv_page_rows;

        let result: Result<(Option<u64>, &'static str), ServerError> = match kind {
            ServerFormKind::Server(edit) => parse_port(&texts[SF_PORT]).and_then(|port| {
                let (name, target, identity, startup) = (
                    texts[SF_NAME].clone(),
                    texts[SF_TARGET].clone(),
                    texts[SF_IDENTITY].clone(),
                    texts[SF_STARTUP].clone(),
                );
                match edit {
                    None => self
                        .servers
                        .manager
                        .add_server(name, target, port, identity, startup)
                        .map(|id| (Some(id), "Server saved")),
                    Some(id) => self
                        .servers
                        .manager
                        .update_server(id, name, target, port, identity, startup)
                        .map(|()| (Some(id), "Server updated")),
                }
            }),
            ServerFormKind::Command { server_id, edit } => {
                let (name, command) = (texts[CF_NAME].clone(), texts[CF_COMMAND].clone());
                match edit {
                    None => self
                        .servers
                        .manager
                        .add_command(server_id, name, command)
                        .map(|_| (Some(server_id), "Command saved")),
                    Some(cmd_id) => self
                        .servers
                        .manager
                        .update_command(server_id, cmd_id, name, command)
                        .map(|()| (Some(server_id), "Command updated")),
                }
            }
        };

        match result {
            Ok((select, msg)) => {
                self.servers.form = None;
                if let Some(id) = select {
                    self.servers.select_id(id, page_rows);
                }
                self.show_toast(msg);
            }
            Err(err) => {
                if let Some(form) = self.servers.form.as_mut() {
                    if let Some(field) = error_field(kind, &err) {
                        form.active = field;
                    }
                    form.error = Some(err.to_string());
                }
                self.request_redraw();
            }
        }
    }

    /// First call arms `target` and asks for a second press; the second (within the window)
    /// returns true so the caller performs the delete.
    fn confirm_delete(&mut self, target: ServerDeleteTarget) -> bool {
        if is_delete_confirmed(self.servers.pending_delete, target) {
            self.servers.pending_delete = None;
            return true;
        }
        self.servers.pending_delete = Some((target, Instant::now()));
        self.show_toast("Press again to confirm delete");
        false
    }

    pub(crate) fn delete_selected_server(&mut self, id: u64) {
        if !self.confirm_delete(ServerDeleteTarget::Server(id)) {
            return;
        }
        match self.servers.manager.delete_server(id) {
            Ok(()) => {
                self.servers.clamp_selection();
                self.show_toast("Server removed");
            }
            Err(e) => self.show_toast(e.to_string()),
        }
        self.request_redraw();
    }

    pub(crate) fn delete_server_command(&mut self, server_id: u64, cmd_id: u64) {
        if !self.confirm_delete(ServerDeleteTarget::Command(cmd_id)) {
            return;
        }
        match self.servers.manager.delete_command(server_id, cmd_id) {
            Ok(()) => {
                if self.servers.form.as_ref().is_some_and(|f| {
                    matches!(f.kind, ServerFormKind::Command { edit: Some(id), .. } if id == cmd_id)
                }) {
                    self.servers.form = None;
                }
                let n = self.servers.manager.find_by_id(server_id).map_or(0, |s| s.commands.len());
                self.servers.cmd_scroll = clamp_index(self.servers.cmd_scroll, n);
                self.show_toast("Command removed");
            }
            Err(e) => self.show_toast(e.to_string()),
        }
        self.request_redraw();
    }

    /// Opens (or reuses) the SSH session tab for `id`.
    pub(crate) fn connect_server(&mut self, id: u64) {
        let Some(name) = self.servers.manager.find_by_id(id).map(|s| s.display_name().to_string()) else {
            return;
        };
        let live = live_tab_for_server(&self.tabs, id);
        let exited = exited_tab_for_server(&self.tabs, id);
        match connect_action(live, exited) {
            ConnectAction::Select(i) => {
                self.select_tab(i);
                self.servers.open = false;
                self.show_toast(format!("Switched to {name}"));
            }
            ConnectAction::ReplaceAt(i) => self.start_server_session(id, None, Some(i)),
            ConnectAction::ConnectNew => self.start_server_session(id, None, None),
        }
    }

    /// Reconnects the exited session tab at `idx` in place (Enter on a disconnected tab).
    pub(crate) fn reconnect_server_tab(&mut self, idx: usize) {
        let Some(id) = self.tabs.get(idx).filter(|t| t.is_disconnected_remote()).and_then(|t| t.server_id) else {
            return;
        };
        if self.servers.manager.find_by_id(id).is_none() {
            self.show_toast("Server no longer exists");
            return;
        }
        self.start_server_session(id, None, Some(idx));
    }

    /// Spawns an ssh session for `id`. The saved command (if any) always travels as ssh's
    /// remote-command argument, never as bytes typed into the new PTY. `replace` swaps the
    /// tab at that index in place so the tab bar never flashes.
    fn start_server_session(&mut self, id: u64, remote_cmd: Option<&str>, replace: Option<usize>) {
        let Some(server) = self.servers.manager.find_by_id(id) else {
            return;
        };
        let name = server.display_name().to_string();
        let home = dirs::home_dir();
        let argv = ssh_argv(server, remote_cmd, home.as_deref());
        let (cols, rows) = self.grid_dims();
        match TerminalTab::spawn_program(
            cols,
            rows,
            self.cfg.scrollback_lines,
            &argv,
            home.as_deref(),
            self.pty_wake_fn(),
        ) {
            Ok(mut tab) => {
                tab.server_id = Some(id);
                tab.custom_title = Some(name.clone());
                let idx = match replace.filter(|&i| i < self.tabs.len()) {
                    Some(i) => {
                        self.tabs[i] = tab;
                        i
                    }
                    None => {
                        self.tabs.push(tab);
                        self.tabs.len() - 1
                    }
                };
                if self.tab_rename.as_ref().is_some_and(|(ridx, _)| *ridx == idx) {
                    self.tab_rename = None;
                }
                self.select_tab(idx);
                self.servers.open = false;
                self.last_input = Instant::now();
                self.cursor_blink_on = true;
                self.show_toast(format!("Connecting to {name}"));
            }
            Err(e) => self.show_toast(format!("Tab error: {e}")),
        }
    }

    /// Runs a saved command on the server: typed into its live shell, or passed to a fresh
    /// ssh session as the remote command.
    pub(crate) fn run_server_command(&mut self, server_id: u64, cmd_id: u64) {
        let Some(server) = self.servers.manager.find_by_id(server_id) else {
            return;
        };
        let Some(cmd) = server.commands.iter().find(|c| c.id == cmd_id) else {
            return;
        };
        let server_name = server.display_name().to_string();
        let cmd_label = cmd.display_name().to_string();
        let command = cmd.command.clone();

        let live = live_tab_for_server(&self.tabs, server_id).map(|i| {
            let shell = self.tabs[i]
                .grid
                .lock()
                .map(|g| {
                    if g.is_alt_screen() {
                        LiveShell::AltScreen
                    } else {
                        let row_text = |r: usize| -> String {
                            g.cells.get(r).map_or_else(String::new, |row| row.iter().map(|c| c.ch).collect())
                        };
                        let line = row_text(g.cursor_row);
                        let prev = g.cursor_row.checked_sub(1).map_or_else(String::new, row_text);
                        if looks_like_auth_prompt(&prev, &line) { LiveShell::AuthPrompt } else { LiveShell::Prompt }
                    }
                })
                .unwrap_or(LiveShell::Prompt);
            (i, shell)
        });
        let exited = exited_tab_for_server(&self.tabs, server_id);
        match run_action(live, exited) {
            RunAction::Send(i) => {
                let tab = &self.tabs[i];
                if let Ok(mut g) = tab.grid.lock() {
                    g.reset_scroll();
                }
                tab.send_command_line(command.trim());
                self.select_tab(i);
                self.servers.open = false;
                self.last_input = Instant::now();
                self.cursor_blink_on = true;
                self.show_toast(format!("{server_name}: {cmd_label}"));
            }
            RunAction::Busy => {
                self.show_toast(format!("{server_name} is busy in a full-screen app"));
            }
            RunAction::AwaitingLogin => {
                self.show_toast(format!("{server_name} is waiting for login"));
            }
            RunAction::ReplaceAt(i) => self.start_server_session(server_id, Some(&command), Some(i)),
            RunAction::ConnectNew => self.start_server_session(server_id, Some(&command), None),
        }
    }

    /// Mouse click inside the Servers tab. Always consumes the click (full-screen view).
    pub(crate) fn handle_servers_click(&mut self, px: f64, py: f64) {
        // Any click disarms a pending delete unless it lands on the matching delete button.
        let pending = self.servers.pending_delete.take();
        let restore = |app: &mut Self| app.servers.pending_delete = pending;

        if self.servers.form.is_some() {
            let fields = self.hit_zones.srv_form_fields.clone();
            for (idx, r) in fields {
                if r.contains(px, py) {
                    if let Some(f) = self.servers.form.as_mut() {
                        f.active = idx;
                    }
                    self.touch_input();
                    return;
                }
            }
            if self.hit_zones.srv_form_submit_btn.is_some_and(|r| r.contains(px, py)) {
                self.submit_server_form();
                return;
            }
            if self.hit_zones.srv_form_cancel_btn.is_some_and(|r| r.contains(px, py)) {
                self.servers.form = None;
                self.request_redraw();
                return;
            }
        }
        if self.hit_zones.srv_add_btn.is_some_and(|r| r.contains(px, py)) {
            self.open_add_server_form();
            return;
        }

        let rows = self.hit_zones.srv_rows.clone();
        for row in rows {
            if row.row_rect.contains(px, py) {
                if self.servers.selected != row.index {
                    self.servers.selected = row.index;
                    self.servers.cmd_scroll = 0;
                    self.servers.form = None;
                }
                self.request_redraw();
                return;
            }
        }

        let Some(server_id) = self.servers.selected_id() else {
            return;
        };
        if self.hit_zones.srv_connect_btn.is_some_and(|r| r.contains(px, py)) {
            self.connect_server(server_id);
            return;
        }
        if self.hit_zones.srv_edit_btn.is_some_and(|r| r.contains(px, py)) {
            self.open_edit_server_form(server_id);
            return;
        }
        if self.hit_zones.srv_delete_btn.is_some_and(|r| r.contains(px, py)) {
            restore(self);
            self.delete_selected_server(server_id);
            return;
        }
        if self.hit_zones.srv_cmd_add_btn.is_some_and(|r| r.contains(px, py)) {
            self.open_add_server_command_form(server_id);
            return;
        }
        let cmd_rows = self.hit_zones.srv_cmd_rows.clone();
        for row in cmd_rows {
            if row.run_btn.contains(px, py) {
                self.run_server_command(server_id, row.id);
                return;
            }
            if row.edit_btn.contains(px, py) {
                self.open_edit_server_command_form(server_id, row.id);
                return;
            }
            if row.delete_btn.contains(px, py) {
                restore(self);
                self.delete_server_command(server_id, row.id);
                return;
            }
        }
        // Disarming a pending delete changes how a button is drawn.
        if pending.is_some() {
            self.request_redraw();
        }
    }

    pub(crate) fn handle_servers_key(
        &mut self,
        key: &Key,
        physical_key: PhysicalKey,
        text: Option<&str>,
        event_loop: &ActiveEventLoop,
    ) {
        let ctrl = self.modifiers.control_key();
        let shift = self.modifiers.shift_key();
        let alt = self.modifiers.alt_key();

        // When the add/edit form is open, route keys to its inputs.
        if self.servers.form.is_some() {
            match key {
                Key::Named(NamedKey::Escape) => {
                    self.servers.form = None;
                    self.request_redraw();
                }
                Key::Named(NamedKey::Tab) | Key::Named(NamedKey::ArrowUp) | Key::Named(NamedKey::ArrowDown) => {
                    let backwards = matches!(key, Key::Named(NamedKey::ArrowUp))
                        || (matches!(key, Key::Named(NamedKey::Tab)) && shift);
                    if let Some(form) = self.servers.form.as_mut() {
                        form.cycle(backwards);
                    }
                    self.touch_input();
                }
                Key::Named(NamedKey::Enter) => self.submit_server_form(),
                _ if self.cmd_or_ctrl() && !alt && matches_shortcut_key(key, physical_key, 'v', KeyCode::KeyV) => {
                    self.paste_clipboard();
                }
                _ => {
                    let super_held = self.super_held();
                    let outcome = self.servers.form.as_mut().map_or(TextInputOutcome::Unhandled, |form| {
                        let active = form.active.min(form.inputs.len().saturating_sub(1));
                        let res = apply_text_input_key(&mut form.inputs[active], key, text, ctrl, alt, super_held);
                        if res == TextInputOutcome::Edited {
                            form.error = None;
                        }
                        res
                    });
                    if outcome != TextInputOutcome::Unhandled {
                        self.touch_input();
                    }
                }
            }
            return;
        }

        if self.try_handle_global_tab_shortcut(key, physical_key) {
            return;
        }
        // On macOS, Cmd+<non-character> (Enter, Delete, arrows...) must not trigger plain-key actions.
        if self.super_held() && !matches!(key, Key::Character(_)) {
            return;
        }
        let page_rows = self.hit_zones.srv_page_rows.max(1);
        let selected = self.servers.selected_id();
        match key {
            Key::Named(NamedKey::Escape) => {
                self.servers.open = false;
                self.servers.pending_delete = None;
                self.request_redraw();
            }
            Key::Named(NamedKey::F2) => self.cycle_theme(),
            Key::Named(NamedKey::ArrowUp) => {
                self.servers.move_selection(-1, page_rows);
                self.request_redraw();
            }
            Key::Named(NamedKey::ArrowDown) => {
                self.servers.move_selection(1, page_rows);
                self.request_redraw();
            }
            Key::Named(NamedKey::Enter) => match selected {
                Some(id) => self.connect_server(id),
                None => self.open_add_server_form(),
            },
            Key::Named(NamedKey::Delete) | Key::Named(NamedKey::Backspace) => {
                if let Some(id) = selected {
                    self.delete_selected_server(id);
                }
            }
            Key::Character(c) if self.tab_jump_mod() && c.chars().next().is_some_and(|ch| ch.is_ascii_digit()) => {
                if let Some(d) = c.chars().next().and_then(|ch| ch.to_digit(10)) {
                    if d >= 1 && (d as usize) <= self.tabs.len() {
                        self.active_tab = (d as usize) - 1;
                        self.servers.open = false;
                        self.request_redraw();
                    }
                }
            }
            Key::Character(c) if self.cmd_or_ctrl() && !alt => match c.to_ascii_lowercase().as_str() {
                "t" => {
                    self.servers.open = false;
                    let cwd = self.tabs.get(self.active_tab).and_then(|t| t.cwd_path());
                    self.spawn_tab(cwd);
                }
                "w" => self.close_tab(self.active_tab, event_loop),
                "k" if shift => self.cycle_theme(),
                "r" if shift => self.reload_config(),
                _ => {}
            },
            Key::Character(c) if !ctrl && !alt && !self.super_held() => match c.as_str() {
                "a" | "A" | "n" | "N" => self.open_add_server_form(),
                "e" | "E" => {
                    if let Some(id) = selected {
                        self.open_edit_server_form(id);
                    }
                }
                "c" | "C" => {
                    if let Some(id) = selected {
                        self.open_add_server_command_form(id);
                    }
                }
                "x" | "X" => {
                    if let Some(id) = selected {
                        self.delete_selected_server(id);
                    }
                }
                "j" => {
                    self.servers.move_selection(1, page_rows);
                    self.request_redraw();
                }
                "k" => {
                    self.servers.move_selection(-1, page_rows);
                    self.request_redraw();
                }
                _ => {}
            },
            _ => {}
        }
    }
}

#[cfg(test)]
mod session_action_tests {
    use super::*;

    #[test]
    fn connect_prefers_live_then_exited_then_new() {
        assert_eq!(connect_action(Some(2), Some(1)), ConnectAction::Select(2));
        assert_eq!(connect_action(None, Some(1)), ConnectAction::ReplaceAt(1));
        assert_eq!(connect_action(None, None), ConnectAction::ConnectNew);
    }

    #[test]
    fn run_sends_to_live_shell() {
        assert_eq!(run_action(Some((3, LiveShell::Prompt)), None), RunAction::Send(3));
        assert_eq!(run_action(Some((3, LiveShell::Prompt)), Some(1)), RunAction::Send(3));
    }

    #[test]
    fn run_is_busy_or_waiting_and_never_falls_through() {
        assert_eq!(run_action(Some((3, LiveShell::AltScreen)), None), RunAction::Busy);
        assert_eq!(run_action(Some((3, LiveShell::AltScreen)), Some(1)), RunAction::Busy);
        assert_eq!(run_action(Some((3, LiveShell::AuthPrompt)), Some(1)), RunAction::AwaitingLogin);
    }

    #[test]
    fn run_without_live_tab_connects() {
        assert_eq!(run_action(None, Some(1)), RunAction::ReplaceAt(1));
        assert_eq!(run_action(None, None), RunAction::ConnectNew);
    }

    #[test]
    fn auth_prompts_are_detected() {
        let yes = |l: &str| looks_like_auth_prompt("", l);
        assert!(yes("user@host's password: "));
        assert!(yes("Enter passphrase for key '/x/id': "));
        assert!(yes("Are you sure you want to continue connecting (yes/no/[fingerprint])? "));
        assert!(yes("Verification code: "));
        assert!(yes("Passcode or option (1-3): "));
        assert!(yes("Enter PIN for ECDSA-SK key /x: "));
        assert!(yes("Please type 'yes', 'no' or the fingerprint: "));
        assert!(!yes("user@host:~$ "));
        assert!(!yes("the password was changed yesterday"));
        assert!(!yes("password file: /etc/passwd ok"));
    }

    #[test]
    fn wrapped_prompt_is_detected_across_two_rows() {
        assert!(looks_like_auth_prompt(
            "Are you sure you want to continue connecting (yes/no/[fingerprint",
            "])? "
        ));
        assert!(looks_like_auth_prompt("Enter passphrase for key '/home/very/long/path/to/id_ed25", "519': "));
        assert!(!looks_like_auth_prompt("some output", "user@host:~$ "));
    }

    #[test]
    fn find_session_distinguishes_live_and_exited() {
        let tabs = [(None, false), (Some(7), true), (Some(7), false), (Some(8), false)];
        assert_eq!(find_session(tabs.iter().copied(), 7, false), Some(2));
        assert_eq!(find_session(tabs.iter().copied(), 7, true), Some(1));
        assert_eq!(find_session(tabs.iter().copied(), 8, true), None);
        assert_eq!(find_session(tabs.iter().copied(), 9, false), None);
        assert_eq!(live_id(Some(7), true), None);
        assert_eq!(live_id(Some(7), false), Some(7));
    }
}
