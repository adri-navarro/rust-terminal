//! Scrollback search bar state and keyboard controller.

use crate::terminal::grid::SearchMatch;
use crate::ui::app::TerminalApp;
use crate::ui::text_input::TextInput;
use crate::ui::widgets::text_input_key::{TextInputOutcome, apply_text_input_key};
use std::time::Instant;
use winit::keyboard::{Key, NamedKey, PhysicalKey};

pub(crate) struct SearchState {
    pub(crate) open: bool,
    pub(crate) input: TextInput,
    pub(crate) case_sensitive: bool,
    pub(crate) matches: Vec<SearchMatch>,
    pub(crate) current: usize,
}

impl SearchState {
    pub(crate) fn new() -> Self {
        Self {
            open: false,
            input: TextInput::new(),
            case_sensitive: false,
            matches: Vec::new(),
            current: 0,
        }
    }

    pub(crate) fn close(&mut self) {
        self.open = false;
        self.matches.clear();
        self.current = 0;
    }
}

impl TerminalApp {
    pub(crate) fn open_search(&mut self) {
        self.search.open = true;
        self.refresh_search(true);
        self.last_input = Instant::now();
        self.cursor_blink_on = true;
        self.request_redraw();
    }

    pub(crate) fn refresh_search(&mut self, jump_to_latest: bool) {
        let query = self.search.input.as_str().to_string();
        let case_sensitive = self.search.case_sensitive;
        let matches = self
            .tabs
            .get(self.active_tab)
            .and_then(|t| t.grid.lock().ok())
            .map(|g| g.search(&query, case_sensitive))
            .unwrap_or_default();

        self.search.matches = matches;
        if self.search.matches.is_empty() {
            self.search.current = 0;
            return;
        }
        if jump_to_latest || self.search.current >= self.search.matches.len() {
            self.search.current = self.search.matches.len() - 1;
        }
        self.scroll_to_current_match();
    }

    pub(crate) fn scroll_to_current_match(&mut self) {
        let Some(&m) = self.search.matches.get(self.search.current) else {
            return;
        };
        if let Some(tab) = self.tabs.get(self.active_tab) {
            if let Ok(mut g) = tab.grid.lock() {
                g.scroll_to_abs_row(m.abs_row);
            }
        }
    }

    pub(crate) fn search_step(&mut self, forward: bool) {
        if self.search.matches.is_empty() {
            return;
        }
        let len = self.search.matches.len();
        if forward {
            self.search.current = (self.search.current + 1) % len;
        } else {
            self.search.current = if self.search.current == 0 {
                len - 1
            } else {
                self.search.current - 1
            };
        }
        self.scroll_to_current_match();
        self.request_redraw();
    }

    pub(crate) fn handle_search_key(
        &mut self,
        key: &Key,
        _physical_key: PhysicalKey,
        text: Option<&str>,
    ) {
        let ctrl = self.modifiers.control_key();
        let cmd = self.cmd_or_ctrl();
        let shift = self.modifiers.shift_key();
        let alt = self.modifiers.alt_key();

        match key {
            Key::Named(NamedKey::Escape) => {
                self.search.close();
                self.request_redraw();
                return;
            }
            Key::Named(NamedKey::Enter) | Key::Named(NamedKey::F3) => {
                // Enter / F3 steps backward through scrollback (older) or forward with Shift?
                // Standard: Enter = next (forward), Shift+Enter = previous (older).
                self.search_step(!shift);
                return;
            }
            Key::Named(NamedKey::ArrowUp) if !ctrl && !alt => {
                self.search_step(false);
                return;
            }
            Key::Named(NamedKey::ArrowDown) if !ctrl && !alt => {
                self.search_step(true);
                return;
            }
            Key::Character(c) if cmd && !alt && c.eq_ignore_ascii_case("g") => {
                self.search_step(!shift);
                return;
            }
            Key::Character(c) if cmd && !alt && !shift && c.eq_ignore_ascii_case("v") => {
                self.paste_clipboard();
                return;
            }
            Key::Character(c) if cmd && !alt && !shift && c.eq_ignore_ascii_case("f") => {
                // Pressing Cmd+F / Ctrl+Shift+F again focuses or selects all; keep open.
                self.request_redraw();
                return;
            }
            Key::Character(c) if alt && !ctrl && c.eq_ignore_ascii_case("c") => {
                self.search.case_sensitive = !self.search.case_sensitive;
                self.refresh_search(true);
                self.request_redraw();
                return;
            }
            _ => {}
        }

        let super_held = self.super_held();
        let outcome = apply_text_input_key(
            &mut self.search.input,
            key,
            text,
            ctrl,
            alt,
            super_held,
        );
        match outcome {
            TextInputOutcome::Edited => {
                self.refresh_search(true);
                self.last_input = Instant::now();
                self.cursor_blink_on = true;
                self.request_redraw();
            }
            TextInputOutcome::CursorMoved => {
                self.last_input = Instant::now();
                self.cursor_blink_on = true;
                self.request_redraw();
            }
            TextInputOutcome::Unhandled => {}
        }
    }
}
