//! Markdown viewer state, file loading, auto-reload, search, and keyboard controller.

use crate::markdown::{MarkdownDoc, ResolvedLink, parse_markdown, resolve_markdown_link};
use crate::ui::app::TerminalApp;
use crate::ui::text_input::TextInput;
use crate::ui::widgets::text_input_key::{TextInputOutcome, apply_text_input_key};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};
use winit::event_loop::ActiveEventLoop;
use winit::keyboard::{Key, NamedKey, PhysicalKey};

pub(crate) const MD_POLL_INTERVAL: Duration = Duration::from_millis(1500);
const MAX_OPEN_MD_DOCS: usize = 12;

pub(crate) struct OpenMarkdownDoc {
    pub(crate) path: PathBuf,
    pub(crate) title: String,
    pub(crate) doc: MarkdownDoc,
    pub(crate) error: Option<String>,
    pub(crate) scroll: i32,
    pub(crate) modified: Option<SystemTime>,
    pub(crate) history: Vec<PathBuf>,
}

impl OpenMarkdownDoc {
    pub(crate) fn load(path: PathBuf, history: Vec<PathBuf>) -> Self {
        let title = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| path.to_string_lossy().to_string());
        let modified = fs::metadata(&path).and_then(|m| m.modified()).ok();
        match fs::read_to_string(&path) {
            Ok(raw) => Self {
                path,
                title,
                doc: parse_markdown(&raw),
                error: None,
                scroll: 0,
                modified,
                history,
            },
            Err(e) => Self {
                path,
                title,
                doc: MarkdownDoc::default(),
                error: Some(format!("Could not read file: {e}")),
                scroll: 0,
                modified,
                history,
            },
        }
    }

    pub(crate) fn reload(&mut self) -> bool {
        let new_mod = fs::metadata(&self.path).and_then(|m| m.modified()).ok();
        match fs::read_to_string(&self.path) {
            Ok(raw) => {
                self.doc = parse_markdown(&raw);
                self.error = None;
                self.modified = new_mod;
                true
            }
            Err(e) => {
                self.error = Some(format!("Could not read file: {e}"));
                self.modified = new_mod;
                false
            }
        }
    }

    pub(crate) fn reload_if_modified(&mut self) -> bool {
        let new_mod = fs::metadata(&self.path).and_then(|m| m.modified()).ok();
        if new_mod.is_some() && new_mod != self.modified {
            self.reload()
        } else {
            false
        }
    }
}

pub(crate) struct MarkdownViewerState {
    pub(crate) open: bool,
    pub(crate) docs: Vec<OpenMarkdownDoc>,
    pub(crate) active: usize,
    pub(crate) last_poll: Instant,
    pub(crate) search_open: bool,
    pub(crate) search_input: TextInput,
    pub(crate) search_current: usize,
    pub(crate) hovered_link: Option<String>,
}

impl MarkdownViewerState {
    pub(crate) fn new() -> Self {
        Self {
            open: false,
            docs: Vec::new(),
            active: 0,
            last_poll: Instant::now(),
            search_open: false,
            search_input: TextInput::new(),
            search_current: 0,
            hovered_link: None,
        }
    }

    pub(crate) fn active_doc(&self) -> Option<&OpenMarkdownDoc> {
        self.docs.get(self.active)
    }

    pub(crate) fn active_doc_mut(&mut self) -> Option<&mut OpenMarkdownDoc> {
        self.docs.get_mut(self.active)
    }
}

impl TerminalApp {
    pub(crate) fn open_markdown_file(&mut self, path: PathBuf) {
        let canonical = fs::canonicalize(&path).unwrap_or(path);
        self.close_other_overlays_for_markdown();

        if let Some(idx) = self.markdown.docs.iter().position(|d| d.path == canonical) {
            self.markdown.active = idx;
            let _ = self.markdown.docs[idx].reload_if_modified();
        } else {
            if self.markdown.docs.len() >= MAX_OPEN_MD_DOCS {
                self.markdown.docs.remove(0);
            }
            let doc = OpenMarkdownDoc::load(canonical, Vec::new());
            self.markdown.docs.push(doc);
            self.markdown.active = self.markdown.docs.len() - 1;
        }
        self.markdown.open = true;
        self.markdown.last_poll = Instant::now();
        self.markdown.hovered_link = None;
        self.markdown.search_current = 0;
        self.request_redraw();
    }

    pub(crate) fn navigate_markdown_link(&mut self, raw_link: &str) {
        let Some(current_path) = self.markdown.active_doc().map(|d| d.path.clone()) else {
            return;
        };
        let Some(resolved) = resolve_markdown_link(raw_link, &current_path) else {
            return;
        };
        match resolved {
            ResolvedLink::Url(url) => self.open_url(&url),
            ResolvedLink::OtherFile(path) => self.open_path(&path),
            ResolvedLink::MarkdownFile(target) => {
                let canonical = fs::canonicalize(&target).unwrap_or(target);
                if let Some(doc) = self.markdown.active_doc_mut() {
                    let mut history = std::mem::take(&mut doc.history);
                    history.push(doc.path.clone());
                    *doc = OpenMarkdownDoc::load(canonical, history);
                }
                self.markdown.search_current = 0;
                self.markdown.hovered_link = None;
                self.request_redraw();
            }
        }
    }

    pub(crate) fn markdown_go_back(&mut self) {
        let Some(doc) = self.markdown.active_doc_mut() else {
            return;
        };
        let Some(prev) = doc.history.pop() else {
            return;
        };
        let history = std::mem::take(&mut doc.history);
        *doc = OpenMarkdownDoc::load(prev, history);
        self.markdown.search_current = 0;
        self.markdown.hovered_link = None;
        self.request_redraw();
    }

    pub(crate) fn close_markdown_doc(&mut self, idx: usize) {
        if idx >= self.markdown.docs.len() {
            return;
        }
        self.markdown.docs.remove(idx);
        if self.markdown.docs.is_empty() {
            self.markdown.active = 0;
            self.markdown.open = false;
            self.markdown.search_open = false;
        } else if self.markdown.active >= self.markdown.docs.len() {
            self.markdown.active = self.markdown.docs.len() - 1;
        }
        self.markdown.hovered_link = None;
        self.request_redraw();
    }

    pub(crate) fn reload_active_markdown(&mut self, notify: bool) {
        if let Some(doc) = self.markdown.active_doc_mut() {
            let ok = doc.reload();
            if notify {
                if ok {
                    self.show_toast("Reloaded Markdown");
                } else {
                    self.show_toast("Failed to reload Markdown");
                }
            }
            self.request_redraw();
        }
    }

    pub(crate) fn poll_markdown_auto_reload(&mut self) {
        if !self.markdown.open || self.markdown.last_poll.elapsed() < MD_POLL_INTERVAL {
            return;
        }
        self.markdown.last_poll = Instant::now();
        if let Some(doc) = self.markdown.active_doc_mut() {
            if doc.reload_if_modified() {
                self.show_toast("File updated — reloaded");
                self.request_redraw();
            }
        }
    }

    pub(crate) fn scroll_markdown(&mut self, delta_px: i32) {
        let max_scroll = (self.hit_zones.md_content_h - self.hit_zones.md_viewport_h).max(0);
        if let Some(doc) = self.markdown.active_doc_mut() {
            let next = (doc.scroll + delta_px).clamp(0, max_scroll);
            if next != doc.scroll {
                doc.scroll = next;
                self.request_redraw();
            }
        }
    }

    pub(crate) fn markdown_search_step(&mut self, forward: bool) {
        let total = self.hit_zones.md_match_ys.len();
        if total == 0 {
            self.markdown.search_current = 0;
            return;
        }
        if forward {
            self.markdown.search_current = (self.markdown.search_current + 1) % total;
        } else if self.markdown.search_current == 0 {
            self.markdown.search_current = total - 1;
        } else {
            self.markdown.search_current -= 1;
        }
        self.scroll_markdown_to_current_match();
        self.request_redraw();
    }

    pub(crate) fn scroll_markdown_to_current_match(&mut self) {
        let Some(&target_y) = self.hit_zones.md_match_ys.get(self.markdown.search_current) else {
            return;
        };
        let vp_h = self.hit_zones.md_viewport_h.max(1);
        let max_scroll = (self.hit_zones.md_content_h - vp_h).max(0);
        let desired = (target_y - vp_h / 3).clamp(0, max_scroll);
        if let Some(doc) = self.markdown.active_doc_mut() {
            doc.scroll = desired;
        }
    }

    pub(crate) fn close_other_overlays_for_markdown(&mut self) {
        self.palette.open = false;
        self.search.close();
        self.usage.open = false;
        self.monitor.open = false;
        self.commands.open = false;
        self.servers.open = false;
        self.settings.open = false;
        self.docker.open = false;
        self.git.open = false;
        self.agents_sidebar.context_menu = None;
    }

    pub(crate) fn handle_markdown_key(
        &mut self,
        key: &Key,
        physical_key: PhysicalKey,
        text: Option<&str>,
        _event_loop: &ActiveEventLoop,
    ) {
        let ctrl = self.modifiers.control_key();
        let shift = self.modifiers.shift_key();
        let alt = self.modifiers.alt_key();
        let cmd = self.cmd_or_ctrl();

        // Cmd+F (macOS) / Ctrl+Shift+F (Linux) toggles in-viewer search.
        let is_search_shortcut = match key {
            Key::Character(c) if c.eq_ignore_ascii_case("f") => {
                if cfg!(target_os = "macos") {
                    self.modifiers.super_key() && !ctrl && !alt
                } else {
                    ctrl && shift && !alt
                }
            }
            _ => false,
        };
        if is_search_shortcut {
            self.markdown.search_open = true;
            self.last_input = Instant::now();
            self.cursor_blink_on = true;
            self.request_redraw();
            return;
        }

        // Cmd+W closes the active Markdown document (or viewer).
        if matches!(key, Key::Character(c) if c.eq_ignore_ascii_case("w")) && cmd && !alt {
            let active = self.markdown.active;
            self.close_markdown_doc(active);
            return;
        }

        if self.markdown.search_open {
            match key {
                Key::Named(NamedKey::Escape) => {
                    self.markdown.search_open = false;
                    self.request_redraw();
                    return;
                }
                Key::Named(NamedKey::Enter) | Key::Named(NamedKey::F3) => {
                    self.markdown_search_step(!shift);
                    return;
                }
                _ => {
                    let super_held = self.super_held();
                    let outcome = apply_text_input_key(
                        &mut self.markdown.search_input,
                        key,
                        text,
                        ctrl,
                        alt,
                        super_held,
                    );
                    if outcome != TextInputOutcome::Unhandled {
                        if outcome == TextInputOutcome::Edited {
                            self.markdown.search_current = 0;
                        }
                        self.last_input = Instant::now();
                        self.cursor_blink_on = true;
                        self.request_redraw();
                        return;
                    }
                }
            }
        }

        if self.try_handle_global_tab_shortcut(key, physical_key) {
            return;
        }
        if self.super_held() && !matches!(key, Key::Character(_)) {
            return;
        }

        let page_px = (self.hit_zones.md_viewport_h - 80).max(160);
        let line_px = 42;

        match key {
            Key::Named(NamedKey::Escape) => {
                self.markdown.open = false;
                self.markdown.search_open = false;
                self.request_redraw();
            }
            Key::Named(NamedKey::F2) => {
                self.cycle_theme();
            }
            Key::Named(NamedKey::ArrowUp) => {
                self.scroll_markdown(-line_px);
            }
            Key::Named(NamedKey::ArrowDown) => {
                self.scroll_markdown(line_px);
            }
            Key::Named(NamedKey::PageUp) => {
                self.scroll_markdown(-page_px);
            }
            Key::Named(NamedKey::PageDown) | Key::Named(NamedKey::Space) => {
                self.scroll_markdown(if shift { -page_px } else { page_px });
            }
            Key::Named(NamedKey::Home) => {
                if let Some(doc) = self.markdown.active_doc_mut() {
                    doc.scroll = 0;
                    self.request_redraw();
                }
            }
            Key::Named(NamedKey::End) => {
                let max_scroll =
                    (self.hit_zones.md_content_h - self.hit_zones.md_viewport_h).max(0);
                if let Some(doc) = self.markdown.active_doc_mut() {
                    doc.scroll = max_scroll;
                    self.request_redraw();
                }
            }
            Key::Named(NamedKey::Backspace) if !ctrl && !alt => {
                self.markdown_go_back();
            }
            Key::Character(c) if !ctrl && !alt && !self.super_held() => match c.as_str() {
                "j" => self.scroll_markdown(line_px),
                "k" => self.scroll_markdown(-line_px),
                "g" => {
                    if let Some(doc) = self.markdown.active_doc_mut() {
                        doc.scroll = 0;
                        self.request_redraw();
                    }
                }
                "G" => {
                    let max_scroll =
                        (self.hit_zones.md_content_h - self.hit_zones.md_viewport_h).max(0);
                    if let Some(doc) = self.markdown.active_doc_mut() {
                        doc.scroll = max_scroll;
                        self.request_redraw();
                    }
                }
                "r" | "R" => self.reload_active_markdown(true),
                "/" => {
                    self.markdown.search_open = true;
                    self.last_input = Instant::now();
                    self.cursor_blink_on = true;
                    self.request_redraw();
                }
                "n" => self.markdown_search_step(true),
                "N" => self.markdown_search_step(false),
                "o" | "O" => {
                    if let Some(path) = self.markdown.active_doc().map(|d| d.path.clone()) {
                        self.open_path(&path);
                    }
                }
                _ => {}
            },
            Key::Character(c)
                if self.tab_jump_mod() && c.chars().next().is_some_and(|ch| ch.is_ascii_digit()) =>
            {
                if let Some(d) = c.chars().next().and_then(|ch| ch.to_digit(10)) {
                    if d >= 1 && (d as usize) <= self.tabs.len() {
                        self.active_tab = (d as usize) - 1;
                        self.markdown.open = false;
                        self.request_redraw();
                    }
                }
            }
            _ => {}
        }
    }

    pub(crate) fn copy_markdown_code_block(&mut self, block_idx: usize) {
        let code = self
            .markdown
            .active_doc()
            .and_then(|doc| find_code_block_by_index(&doc.doc.blocks, block_idx))
            .map(str::to_string);
        if let Some(code) = code {
            if self.set_clipboard_text(&code) {
                self.show_toast("Copied code block");
            }
        }
    }

    pub(crate) fn handle_markdown_click(&mut self, px: f64, py: f64) {
        if self.hit_zones.md_close_btn.is_some_and(|r| r.contains(px, py)) {
            self.markdown.open = false;
            self.markdown.search_open = false;
            self.request_redraw();
            return;
        }
        if self.hit_zones.md_back_btn.is_some_and(|r| r.contains(px, py)) {
            self.markdown_go_back();
            return;
        }
        if self.hit_zones.md_reload_btn.is_some_and(|r| r.contains(px, py)) {
            self.reload_active_markdown(true);
            return;
        }
        if self.hit_zones.md_open_ext_btn.is_some_and(|r| r.contains(px, py)) {
            if let Some(path) = self.markdown.active_doc().map(|d| d.path.clone()) {
                self.open_path(&path);
            }
            return;
        }
        if self.hit_zones.md_search_btn.is_some_and(|r| r.contains(px, py)) {
            self.markdown.search_open = !self.markdown.search_open;
            self.last_input = Instant::now();
            self.cursor_blink_on = true;
            self.request_redraw();
            return;
        }
        if self.hit_zones.md_search_prev_btn.is_some_and(|r| r.contains(px, py)) {
            self.markdown_search_step(false);
            return;
        }
        if self.hit_zones.md_search_next_btn.is_some_and(|r| r.contains(px, py)) {
            self.markdown_search_step(true);
            return;
        }
        if self.hit_zones.md_search_close_btn.is_some_and(|r| r.contains(px, py)) {
            self.markdown.search_open = false;
            self.request_redraw();
            return;
        }
        let doc_tabs = self.hit_zones.md_doc_tabs.clone();
        for (idx, tab_rect, close_rect) in doc_tabs {
            if close_rect.contains(px, py) {
                self.close_markdown_doc(idx);
                return;
            }
            if tab_rect.contains(px, py) {
                if idx < self.markdown.docs.len() {
                    self.markdown.active = idx;
                    let _ = self.markdown.docs[idx].reload_if_modified();
                    self.markdown.search_current = 0;
                    self.markdown.hovered_link = None;
                    self.request_redraw();
                }
                return;
            }
        }
        let copy_btns = self.hit_zones.md_copy_btns.clone();
        for (code_idx, rect) in copy_btns {
            if rect.contains(px, py) {
                self.copy_markdown_code_block(code_idx);
                return;
            }
        }
        let links = self.hit_zones.md_links.clone();
        for (dest, rect) in links {
            if rect.contains(px, py) {
                self.navigate_markdown_link(&dest);
                return;
            }
        }
    }

    pub(crate) fn handle_markdown_hover(&mut self, px: f64, py: f64) {
        let hovered_link = self
            .hit_zones
            .md_links
            .iter()
            .find(|(_, r)| r.contains(px, py))
            .map(|(dest, _)| dest.clone());
        let over_clickable = hovered_link.is_some()
            || self.hit_zones.md_back_btn.is_some_and(|r| r.contains(px, py))
            || self.hit_zones.md_close_btn.is_some_and(|r| r.contains(px, py))
            || self.hit_zones.md_open_ext_btn.is_some_and(|r| r.contains(px, py))
            || self.hit_zones.md_reload_btn.is_some_and(|r| r.contains(px, py))
            || self.hit_zones.md_search_btn.is_some_and(|r| r.contains(px, py))
            || self.hit_zones.md_search_prev_btn.is_some_and(|r| r.contains(px, py))
            || self.hit_zones.md_search_next_btn.is_some_and(|r| r.contains(px, py))
            || self.hit_zones.md_search_close_btn.is_some_and(|r| r.contains(px, py))
            || self.hit_zones.md_doc_tabs.iter().any(|(_, r, _)| r.contains(px, py))
            || self.hit_zones.md_copy_btns.iter().any(|(_, r)| r.contains(px, py));

        if let Some(ref win) = self.window {
            win.set_cursor(if over_clickable {
                winit::window::CursorIcon::Pointer
            } else {
                winit::window::CursorIcon::Default
            });
        }
        if hovered_link != self.markdown.hovered_link {
            self.markdown.hovered_link = hovered_link;
            self.request_redraw();
        }
    }
}

fn find_code_block_by_index(blocks: &[crate::markdown::MdBlock], target: usize) -> Option<&str> {
    fn walk<'a>(
        blocks: &'a [crate::markdown::MdBlock],
        target: usize,
        counter: &mut usize,
    ) -> Option<&'a str> {
        for b in blocks {
            match b {
                crate::markdown::MdBlock::CodeBlock { code, .. } => {
                    if *counter == target {
                        return Some(code.as_str());
                    }
                    *counter += 1;
                }
                crate::markdown::MdBlock::BlockQuote { blocks: inner } => {
                    if let Some(found) = walk(inner, target, counter) {
                        return Some(found);
                    }
                }
                _ => {}
            }
        }
        None
    }
    let mut counter = 0;
    walk(blocks, target, &mut counter)
}

pub(crate) fn shorten_md_path(path: &Path) -> String {
    if let Some(home) = dirs::home_dir() {
        if let Ok(rel) = path.strip_prefix(&home) {
            return format!("~/{}", rel.display());
        }
    }
    path.display().to_string()
}
