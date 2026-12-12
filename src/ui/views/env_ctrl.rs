//! Env Editor tab state & keyboard / mouse controller.

use crate::env_editor::{EnvDocument, EnvFileManager};
use crate::ui::app::{CONFIRM_WINDOW, TerminalApp};
use crate::ui::renderer::{EnvFileFormView, EnvVarField, EnvVarRowView};
use crate::ui::text_input::TextInput;
use crate::ui::widgets::text_input_key::{TextInputOutcome, apply_text_input_key};
use std::collections::HashSet;
use std::time::Instant;
use winit::event_loop::ActiveEventLoop;
use winit::keyboard::{Key, NamedKey, PhysicalKey};

const FF_NAME: usize = 0;
const FF_PATH: usize = 1;

pub(crate) struct EnvFileFormState {
    /// `None` = adding a new `.env` file entry, `Some(id)` = editing an existing entry.
    pub(crate) edit_id: Option<u64>,
    pub(crate) name: TextInput,
    pub(crate) path: TextInput,
    pub(crate) active: usize,
    pub(crate) error: Option<String>,
}

impl EnvFileFormState {
    fn new(edit_id: Option<u64>, name: String, path: String) -> Self {
        Self {
            edit_id,
            name: TextInput::from_string(name),
            path: TextInput::from_string(path),
            active: FF_PATH,
            error: None,
        }
    }

    pub(crate) fn cycle(&mut self) {
        self.active = if self.active == FF_NAME { FF_PATH } else { FF_NAME };
    }

    pub(crate) fn active_input_mut(&mut self) -> &mut TextInput {
        if self.active == FF_NAME {
            &mut self.name
        } else {
            &mut self.path
        }
    }

    pub(crate) fn view(&self) -> EnvFileFormView<'_> {
        EnvFileFormView {
            is_edit: self.edit_id.is_some(),
            name_text: self.name.as_str(),
            name_cursor: self.name.cursor(),
            path_text: self.path.as_str(),
            path_cursor: self.path.cursor(),
            active: self.active,
            error: self.error.as_deref(),
        }
    }
}

pub(crate) struct EnvVarRowInput {
    pub(crate) key: TextInput,
    pub(crate) value: TextInput,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PendingDiscardAction {
    SelectFile(usize),
    Reload,
}

pub(crate) struct EnvTabState {
    pub(crate) open: bool,
    pub(crate) manager: EnvFileManager,
    pub(crate) selected: usize,
    pub(crate) file_scroll: usize,
    pub(crate) var_scroll: usize,
    pub(crate) doc: EnvDocument,
    pub(crate) rows: Vec<EnvVarRowInput>,
    pub(crate) loaded_file_id: Option<u64>,
    pub(crate) file_existed: bool,
    pub(crate) file_io_error: Option<String>,
    pub(crate) dirty: bool,
    pub(crate) mask_values: bool,
    pub(crate) focused_var: Option<(usize, EnvVarField)>,
    pub(crate) file_form: Option<EnvFileFormState>,
    /// First press of a file delete button, waiting for confirmation within `CONFIRM_WINDOW`.
    pub(crate) pending_delete_file: Option<(u64, Instant)>,
    /// First click to switch/reload while dirty, waiting for confirmation within `CONFIRM_WINDOW`.
    pub(crate) pending_discard: Option<(PendingDiscardAction, Instant)>,
}

impl EnvTabState {
    pub(crate) fn new() -> Self {
        Self {
            open: false,
            manager: EnvFileManager::load(),
            selected: 0,
            file_scroll: 0,
            var_scroll: 0,
            doc: EnvDocument::empty(),
            rows: Vec::new(),
            loaded_file_id: None,
            file_existed: false,
            file_io_error: None,
            dirty: false,
            mask_values: false,
            focused_var: None,
            file_form: None,
            pending_delete_file: None,
            pending_discard: None,
        }
    }

    pub(crate) fn selected_entry_id(&self) -> Option<u64> {
        self.manager.entries.get(self.selected).map(|e| e.id)
    }

    pub(crate) fn rebuild_rows_from_doc(&mut self) {
        self.rows = self
            .doc
            .vars()
            .into_iter()
            .map(|v| EnvVarRowInput {
                key: TextInput::from_string(v.key.clone()),
                value: TextInput::from_string(v.value.clone()),
            })
            .collect();
    }

    pub(crate) fn load_selected_file(&mut self) {
        self.pending_discard = None;
        self.focused_var = None;
        self.var_scroll = 0;
        self.dirty = false;
        self.file_io_error = None;

        let Some(entry) = self.manager.entries.get(self.selected).cloned() else {
            self.loaded_file_id = None;
            self.doc = EnvDocument::empty();
            self.rows.clear();
            self.file_existed = false;
            return;
        };

        self.loaded_file_id = Some(entry.id);
        match EnvFileManager::read_document(&entry.path) {
            Ok((doc, existed)) => {
                self.doc = doc;
                self.file_existed = existed;
                self.rebuild_rows_from_doc();
            }
            Err(err) => {
                self.doc = EnvDocument::empty();
                self.rows.clear();
                self.file_existed = false;
                self.file_io_error = Some(err.to_string());
            }
        }
    }

    pub(crate) fn clamp_selection(&mut self) {
        let len = self.manager.entries.len();
        self.selected = clamp_index(self.selected, len);
        self.file_scroll = self.file_scroll.min(self.selected);
    }

    pub(crate) fn add_variable(&mut self, page_rows: usize) {
        let idx = self.doc.push_var(String::new(), String::new());
        self.rows.push(EnvVarRowInput {
            key: TextInput::new(),
            value: TextInput::new(),
        });
        self.dirty = true;
        self.focused_var = Some((idx, EnvVarField::Key));
        self.var_scroll = scroll_for_selection(idx, self.var_scroll, page_rows);
    }

    pub(crate) fn delete_variable(&mut self, idx: usize) -> bool {
        if idx >= self.rows.len() {
            return false;
        }
        self.doc.remove_var(idx);
        self.rows.remove(idx);
        self.dirty = true;
        self.focused_var = match self.focused_var {
            Some((r, _)) if r == idx => None,
            Some((r, f)) if r > idx => Some((r - 1, f)),
            other => other,
        };
        let max_scroll = self.rows.len().saturating_sub(1);
        self.var_scroll = self.var_scroll.min(max_scroll);
        true
    }

    pub(crate) fn sync_row_to_doc(&mut self, idx: usize) {
        if let (Some(row), Some(var)) = (self.rows.get(idx), self.doc.var_at_mut(idx)) {
            if var.key != row.key.as_str() {
                var.key = row.key.as_str().to_string();
                self.dirty = true;
            }
            if var.value != row.value.as_str() {
                var.value = row.value.as_str().to_string();
                self.dirty = true;
            }
        }
    }

    pub(crate) fn duplicate_keys(&self) -> HashSet<String> {
        self.doc.duplicate_keys()
    }

    pub(crate) fn row_views(&self) -> Vec<EnvVarRowView<'_>> {
        self.rows
            .iter()
            .map(|r| EnvVarRowView {
                key: r.key.as_str(),
                key_cursor: r.key.cursor(),
                value: r.value.as_str(),
                value_cursor: r.value.cursor(),
            })
            .collect()
    }

    pub(crate) fn expire_pending(&mut self) -> bool {
        let mut changed = false;
        if let Some((_, since)) = self.pending_delete_file {
            if since.elapsed() >= CONFIRM_WINDOW {
                self.pending_delete_file = None;
                changed = true;
            }
        }
        if let Some((_, since)) = self.pending_discard {
            if since.elapsed() >= CONFIRM_WINDOW {
                self.pending_discard = None;
                changed = true;
            }
        }
        changed
    }
}

fn clamp_index(idx: usize, len: usize) -> usize {
    if len == 0 { 0 } else { idx.min(len - 1) }
}

fn scroll_for_selection(selected: usize, scroll: usize, page_rows: usize) -> usize {
    let page = page_rows.max(1);
    if selected < scroll {
        selected
    } else if selected >= scroll + page {
        selected + 1 - page
    } else {
        scroll
    }
}

impl TerminalApp {
    pub(crate) fn toggle_env_tab(&mut self) {
        let opening = !self.env.open;
        if opening {
            self.palette.open = false;
            self.search.open = false;
            self.usage.open = false;
            self.monitor.open = false;
            self.commands.open = false;
            self.servers.open = false;
            self.settings.close();
            self.docker.open = false;
            self.git.open = false;
        }
        self.env.open = opening;
        if opening {
            self.env.file_form = None;
            self.env.pending_delete_file = None;
            self.env.pending_discard = None;
            self.env.clamp_selection();
            // Load the selected file if none loaded yet (or if selection changed).
            if self.env.loaded_file_id != self.env.selected_entry_id() {
                self.env.load_selected_file();
            }
            if let Some(err) = self.env.manager.load_error.clone() {
                self.show_toast(format!("Could not read env_files.toml: {err}"));
            }
        }
        self.request_redraw();
    }

    pub(crate) fn open_add_env_file_form(&mut self) {
        let default_path = self
            .tabs
            .get(self.active_tab)
            .and_then(|t| t.cwd_path())
            .map(|p| p.join(".env").to_string_lossy().into_owned())
            .unwrap_or_else(|| ".env".to_string());
        self.env.focused_var = None;
        self.env.pending_delete_file = None;
        self.env.pending_discard = None;
        self.env.file_form = Some(EnvFileFormState::new(None, String::new(), default_path));
        self.request_redraw();
    }

    pub(crate) fn open_edit_env_file_form(&mut self, id: u64) {
        let Some(entry) = self.env.manager.get(id).cloned() else {
            return;
        };
        self.env.focused_var = None;
        self.env.pending_delete_file = None;
        self.env.pending_discard = None;
        self.env.file_form = Some(EnvFileFormState::new(Some(id), entry.name, entry.path));
        self.request_redraw();
    }

    pub(crate) fn submit_env_file_form(&mut self) {
        let Some(form) = self.env.file_form.as_ref() else {
            return;
        };
        let edit_id = form.edit_id;
        let name = form.name.as_str().to_string();
        let path = form.path.as_str().to_string();

        let res = match edit_id {
            None => self.env.manager.add(name, path).map(Some),
            Some(id) => self.env.manager.update(id, name, path).map(|()| Some(id)),
        };

        match res {
            Ok(Some(id)) => {
                self.env.file_form = None;
                let page = self.hit_zones.env_file_page_rows.max(1);
                if let Some(pos) = self.env.manager.entries.iter().position(|e| e.id == id) {
                    self.env.selected = pos;
                    self.env.file_scroll = scroll_for_selection(pos, self.env.file_scroll, page);
                }
                self.env.load_selected_file();
                self.show_toast(if edit_id.is_some() {
                    "Env file updated"
                } else {
                    "Env file added"
                });
            }
            Ok(None) => {}
            Err(err) => {
                if let Some(f) = self.env.file_form.as_mut() {
                    f.error = Some(err.to_string());
                }
                self.request_redraw();
            }
        }
    }

    pub(crate) fn select_env_file(&mut self, idx: usize) {
        if idx >= self.env.manager.entries.len() {
            return;
        }
        if idx == self.env.selected && self.env.loaded_file_id == self.env.selected_entry_id() {
            return;
        }
        if self.env.dirty {
            let target = PendingDiscardAction::SelectFile(idx);
            let confirmed = matches!(
                self.env.pending_discard,
                Some((prev, since)) if prev == target && since.elapsed() < CONFIRM_WINDOW
            );
            if !confirmed {
                self.env.pending_discard = Some((target, Instant::now()));
                self.show_toast("Unsaved changes — Save (Cmd/Ctrl+S) or click again to discard");
                return;
            }
        }
        self.env.selected = idx;
        let page = self.hit_zones.env_file_page_rows.max(1);
        self.env.file_scroll = scroll_for_selection(idx, self.env.file_scroll, page);
        self.env.file_form = None;
        self.env.pending_delete_file = None;
        self.env.load_selected_file();
        self.request_redraw();
    }

    pub(crate) fn delete_env_file(&mut self, id: u64) {
        let confirmed = matches!(
            self.env.pending_delete_file,
            Some((prev, since)) if prev == id && since.elapsed() < CONFIRM_WINDOW
        );
        if !confirmed {
            self.env.pending_delete_file = Some((id, Instant::now()));
            self.request_redraw();
            return;
        }
        self.env.pending_delete_file = None;
        match self.env.manager.remove(id) {
            Ok(()) => {
                self.env.clamp_selection();
                self.env.load_selected_file();
                self.show_toast("Removed from Env Editor list (file on disk untouched)");
            }
            Err(err) => {
                self.show_toast(format!("Remove failed: {err}"));
            }
        }
    }

    pub(crate) fn reload_env_file(&mut self) {
        if self.env.selected_entry_id().is_none() {
            return;
        }
        if self.env.dirty {
            let target = PendingDiscardAction::Reload;
            let confirmed = matches!(
                self.env.pending_discard,
                Some((prev, since)) if prev == target && since.elapsed() < CONFIRM_WINDOW
            );
            if !confirmed {
                self.env.pending_discard = Some((target, Instant::now()));
                self.show_toast("Unsaved changes — click Reload again to discard");
                return;
            }
        }
        self.env.load_selected_file();
        self.show_toast("Reloaded .env from disk");
    }

    pub(crate) fn save_env_file(&mut self) {
        let Some(entry) = self.env.manager.entries.get(self.env.selected).cloned() else {
            return;
        };
        // Reject saving if any variable row has an empty key so we don't corrupt the .env file.
        if let Some((idx, _)) = self
            .env
            .rows
            .iter()
            .enumerate()
            .find(|(_, r)| r.key.as_str().trim().is_empty())
        {
            let page = self.hit_zones.env_var_page_rows.max(1);
            self.env.focused_var = Some((idx, EnvVarField::Key));
            self.env.var_scroll = scroll_for_selection(idx, self.env.var_scroll, page);
            self.show_toast(format!("Key cannot be empty (row {})", idx + 1));
            return;
        }

        match EnvFileManager::write_document(&entry.path, &self.env.doc) {
            Ok(()) => {
                self.env.dirty = false;
                self.env.file_existed = true;
                self.env.file_io_error = None;
                self.env.pending_discard = None;
                self.show_toast(format!("Saved {}", entry.display_name()));
            }
            Err(err) => {
                self.env.file_io_error = Some(err.to_string());
                self.show_toast(format!("Save failed: {err}"));
            }
        }
    }

    pub(crate) fn handle_env_key(
        &mut self,
        logical_key: &Key,
        physical_key: PhysicalKey,
        text: Option<&str>,
        event_loop: &ActiveEventLoop,
    ) {
        let ctrl = self.modifiers.control_key();
        let shift = self.modifiers.shift_key();
        let alt = self.modifiers.alt_key();
        let super_key = self.modifiers.super_key();

        // 1. Inline Add/Edit File form captures keyboard when open
        if self.env.file_form.is_some() {
            match logical_key {
                Key::Named(NamedKey::Escape) => {
                    self.env.file_form = None;
                    self.request_redraw();
                    return;
                }
                Key::Named(NamedKey::Tab) => {
                    if let Some(f) = self.env.file_form.as_mut() {
                        f.cycle();
                    }
                    self.request_redraw();
                    return;
                }
                Key::Named(NamedKey::Enter) => {
                    self.submit_env_file_form();
                    return;
                }
                Key::Character(c) if self.cmd_or_ctrl() && !alt && c.eq_ignore_ascii_case("v") => {
                    if let Some(clip) = self.clipboard.as_mut().and_then(|cb| cb.get_text().ok()) {
                        if let Some(f) = self.env.file_form.as_mut() {
                            if f.active_input_mut().insert_filtered(&clip) {
                                f.error = None;
                                self.last_input = Instant::now();
                                self.cursor_blink_on = true;
                                self.request_redraw();
                            }
                        }
                    }
                    return;
                }
                _ => {}
            }
            let outcome = if let Some(f) = self.env.file_form.as_mut() {
                apply_text_input_key(
                    f.active_input_mut(),
                    logical_key,
                    text,
                    ctrl,
                    alt,
                    super_key,
                )
            } else {
                TextInputOutcome::Unhandled
            };
            if outcome != TextInputOutcome::Unhandled {
                if outcome == TextInputOutcome::Edited {
                    if let Some(f) = self.env.file_form.as_mut() {
                        f.error = None;
                    }
                }
                self.last_input = Instant::now();
                self.cursor_blink_on = true;
                self.request_redraw();
            }
            return;
        }

        // 2. Cmd/Ctrl+S saves immediately from anywhere in the Env tab (including inside an inputbox)
        if self.cmd_or_ctrl()
            && !alt
            && !shift
            && matches!(logical_key, Key::Character(c) if c.eq_ignore_ascii_case("s"))
        {
            self.save_env_file();
            return;
        }

        // 3. Inline variable Key / Value inputbox focus
        if let Some((row_idx, field)) = self.env.focused_var {
            let page = self.hit_zones.env_var_page_rows.max(1);
            match logical_key {
                Key::Named(NamedKey::Escape) => {
                    self.env.focused_var = None;
                    self.request_redraw();
                    return;
                }
                Key::Named(NamedKey::Tab) => {
                    let row_count = self.env.rows.len();
                    if row_count > 0 {
                        let next = if shift {
                            match field {
                                EnvVarField::Value => (row_idx, EnvVarField::Key),
                                EnvVarField::Key => {
                                    let prev_row = if row_idx == 0 { row_count - 1 } else { row_idx - 1 };
                                    (prev_row, EnvVarField::Value)
                                }
                            }
                        } else {
                            match field {
                                EnvVarField::Key => (row_idx, EnvVarField::Value),
                                EnvVarField::Value => {
                                    let next_row = (row_idx + 1) % row_count;
                                    (next_row, EnvVarField::Key)
                                }
                            }
                        };
                        self.env.focused_var = Some(next);
                        self.env.var_scroll = scroll_for_selection(next.0, self.env.var_scroll, page);
                    }
                    self.request_redraw();
                    return;
                }
                Key::Named(NamedKey::Enter) => {
                    match field {
                        EnvVarField::Key => {
                            self.env.focused_var = Some((row_idx, EnvVarField::Value));
                        }
                        EnvVarField::Value => {
                            if row_idx + 1 < self.env.rows.len() {
                                let next_row = row_idx + 1;
                                self.env.focused_var = Some((next_row, EnvVarField::Key));
                                self.env.var_scroll =
                                    scroll_for_selection(next_row, self.env.var_scroll, page);
                            } else {
                                // Enter on the last row's value adds a new variable!
                                self.env.add_variable(page);
                            }
                        }
                    }
                    self.request_redraw();
                    return;
                }
                Key::Named(NamedKey::ArrowUp) => {
                    if row_idx > 0 {
                        let next_row = row_idx - 1;
                        self.env.focused_var = Some((next_row, field));
                        self.env.var_scroll =
                            scroll_for_selection(next_row, self.env.var_scroll, page);
                        self.request_redraw();
                    }
                    return;
                }
                Key::Named(NamedKey::ArrowDown) => {
                    if row_idx + 1 < self.env.rows.len() {
                        let next_row = row_idx + 1;
                        self.env.focused_var = Some((next_row, field));
                        self.env.var_scroll =
                            scroll_for_selection(next_row, self.env.var_scroll, page);
                        self.request_redraw();
                    }
                    return;
                }
                Key::Character(c) if self.cmd_or_ctrl() && !alt && c.eq_ignore_ascii_case("v") => {
                    if let Some(clip) = self.clipboard.as_mut().and_then(|cb| cb.get_text().ok()) {
                        let pasted = if let Some(row) = self.env.rows.get_mut(row_idx) {
                            let input = match field {
                                EnvVarField::Key => &mut row.key,
                                EnvVarField::Value => &mut row.value,
                            };
                            input.insert_filtered(&clip)
                        } else {
                            false
                        };
                        if pasted {
                            self.env.sync_row_to_doc(row_idx);
                            self.last_input = Instant::now();
                            self.cursor_blink_on = true;
                            self.request_redraw();
                        }
                    }
                    return;
                }
                _ => {}
            }

            let outcome = if let Some(row) = self.env.rows.get_mut(row_idx) {
                let input = match field {
                    EnvVarField::Key => &mut row.key,
                    EnvVarField::Value => &mut row.value,
                };
                apply_text_input_key(input, logical_key, text, ctrl, alt, super_key)
            } else {
                TextInputOutcome::Unhandled
            };
            if outcome != TextInputOutcome::Unhandled {
                if outcome == TextInputOutcome::Edited {
                    self.env.sync_row_to_doc(row_idx);
                }
                self.last_input = Instant::now();
                self.cursor_blink_on = true;
                self.request_redraw();
            }
            return;
        }

        // 4. Non-editing Env tab shortcuts
        if self.try_handle_global_tab_shortcut(logical_key, physical_key) {
            return;
        }

        match logical_key {
            Key::Named(NamedKey::Escape) => {
                if self.env.pending_delete_file.take().is_some()
                    || self.env.pending_discard.take().is_some()
                {
                    self.request_redraw();
                } else {
                    self.env.open = false;
                    self.request_redraw();
                }
            }
            Key::Character(c) if self.cmd_or_ctrl() && !alt && c.eq_ignore_ascii_case("w") => {
                self.close_tab(self.active_tab, event_loop);
            }
            Key::Named(NamedKey::ArrowUp) => {
                if self.env.selected > 0 {
                    self.select_env_file(self.env.selected - 1);
                }
            }
            Key::Named(NamedKey::ArrowDown) => {
                if self.env.selected + 1 < self.env.manager.entries.len() {
                    self.select_env_file(self.env.selected + 1);
                }
            }
            Key::Character(c) if !ctrl && !alt && !super_key => match c.as_str() {
                "a" => self.open_add_env_file_form(),
                "n" => {
                    if self.env.selected_entry_id().is_some() {
                        let page = self.hit_zones.env_var_page_rows.max(1);
                        self.env.add_variable(page);
                        self.last_input = Instant::now();
                        self.cursor_blink_on = true;
                        self.request_redraw();
                    }
                }
                "m" => {
                    self.env.mask_values = !self.env.mask_values;
                    self.request_redraw();
                }
                "r" => self.reload_env_file(),
                _ => {}
            },
            _ => {}
        }
    }

    pub(crate) fn handle_env_click(&mut self, px: f64, py: f64) {
        // Header "+ Add .env File" button
        if let Some(r) = self.hit_zones.env_add_file_btn {
            if r.contains(px, py) {
                self.open_add_env_file_form();
                return;
            }
        }

        // Inline Add/Edit File form clicks
        if self.env.file_form.is_some() {
            let fields = self.hit_zones.env_file_form_fields.clone();
            for (idx, r) in fields {
                if r.contains(px, py) {
                    if let Some(f) = self.env.file_form.as_mut() {
                        f.active = idx;
                    }
                    self.last_input = Instant::now();
                    self.cursor_blink_on = true;
                    self.request_redraw();
                    return;
                }
            }
            if let Some(r) = self.hit_zones.env_file_form_submit_btn {
                if r.contains(px, py) {
                    self.submit_env_file_form();
                    return;
                }
            }
            if let Some(r) = self.hit_zones.env_file_form_cancel_btn {
                if r.contains(px, py) {
                    self.env.file_form = None;
                    self.request_redraw();
                    return;
                }
            }
        }

        // Right-pane toolbar buttons
        if let Some(r) = self.hit_zones.env_add_var_btn {
            if r.contains(px, py) {
                let page = self.hit_zones.env_var_page_rows.max(1);
                self.env.add_variable(page);
                self.last_input = Instant::now();
                self.cursor_blink_on = true;
                self.request_redraw();
                return;
            }
        }
        if let Some(r) = self.hit_zones.env_mask_btn {
            if r.contains(px, py) {
                self.env.mask_values = !self.env.mask_values;
                self.request_redraw();
                return;
            }
        }
        if let Some(r) = self.hit_zones.env_reload_btn {
            if r.contains(px, py) {
                self.reload_env_file();
                return;
            }
        }
        if let Some(r) = self.hit_zones.env_save_btn {
            if r.contains(px, py) {
                self.save_env_file();
                return;
            }
        }

        // Left-pane saved file rows (edit, delete, or select)
        let file_rows = self.hit_zones.env_file_rows.clone();
        for row in file_rows {
            if row.edit_btn.contains(px, py) {
                self.open_edit_env_file_form(row.id);
                return;
            }
            if row.delete_btn.contains(px, py) {
                self.delete_env_file(row.id);
                return;
            }
            if row.row_rect.contains(px, py) {
                self.select_env_file(row.index);
                return;
            }
        }

        // Right-pane variable rows (Key box, Value box, Delete button)
        let var_rows = self.hit_zones.env_var_rows.clone();
        for row in var_rows {
            if row.delete_btn.contains(px, py) {
                if self.env.delete_variable(row.index) {
                    self.request_redraw();
                }
                return;
            }
            if row.key_rect.contains(px, py) {
                self.env.file_form = None;
                self.env.focused_var = Some((row.index, EnvVarField::Key));
                if let Some(r) = self.env.rows.get_mut(row.index) {
                    r.key.move_end();
                }
                self.last_input = Instant::now();
                self.cursor_blink_on = true;
                self.request_redraw();
                return;
            }
            if row.value_rect.contains(px, py) {
                self.env.file_form = None;
                self.env.focused_var = Some((row.index, EnvVarField::Value));
                if let Some(r) = self.env.rows.get_mut(row.index) {
                    r.value.move_end();
                }
                self.last_input = Instant::now();
                self.cursor_blink_on = true;
                self.request_redraw();
                return;
            }
        }

        // Clicking empty space unfocuses any active variable inputbox
        if self.env.focused_var.take().is_some() {
            self.request_redraw();
        }
    }
}
