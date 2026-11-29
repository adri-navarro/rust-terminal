//! Git & GitHub Projects tab state, keyboard controller, and click handler.

use crate::git::{
    GitFilter, GitSnapshot, GitSort, GithubRepoInfo, RepoInfo, enrich_github_info, git_fetch,
    git_fetch_all, git_init, git_pull, scan_local_repos,
};
use crate::ui::app::{TerminalApp, UserEvent};
use crate::ui::text_input::TextInput;
use crate::ui::widgets::text_input_key::{TextInputOutcome, apply_text_input_key};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use winit::event_loop::ActiveEventLoop;
use winit::keyboard::{Key, NamedKey, PhysicalKey};

pub(crate) struct GitTabState {
    pub(crate) open: bool,
    pub(crate) scanning: bool,
    pub(crate) action_running: bool,
    pub(crate) snapshot: Option<GitSnapshot>,
    pub(crate) github_cache: HashMap<String, GithubRepoInfo>,
    pub(crate) filter: GitFilter,
    pub(crate) sort: GitSort,
    pub(crate) query: TextInput,
    pub(crate) visible: Vec<usize>,
    pub(crate) selected: usize,
    pub(crate) scroll: usize,
    pub(crate) last_scan: Option<Instant>,
    pub(crate) last_row_click: Option<(usize, Instant)>,
}

impl GitTabState {
    pub(crate) fn new() -> Self {
        Self {
            open: false,
            scanning: false,
            action_running: false,
            snapshot: None,
            github_cache: HashMap::new(),
            filter: GitFilter::All,
            sort: GitSort::Recent,
            query: TextInput::new(),
            visible: Vec::new(),
            selected: 0,
            scroll: 0,
            last_scan: None,
            last_row_click: None,
        }
    }

    pub(crate) fn selected_repo(&self) -> Option<&RepoInfo> {
        let idx = *self.visible.get(self.selected)?;
        self.snapshot.as_ref()?.repos.get(idx)
    }

    pub(crate) fn recompute_visible(&mut self, preserve_path: Option<&PathBuf>) {
        let Some(ref snap) = self.snapshot else {
            self.visible.clear();
            self.selected = 0;
            self.scroll = 0;
            return;
        };
        self.visible = snap.filter_and_sort(self.query.as_str(), self.filter, self.sort);
        if self.visible.is_empty() {
            self.selected = 0;
            self.scroll = 0;
            return;
        }
        if let Some(target_path) = preserve_path {
            if let Some(pos) = self
                .visible
                .iter()
                .position(|&idx| snap.repos.get(idx).is_some_and(|r| &r.path == target_path))
            {
                self.selected = pos;
                return;
            }
        }
        self.selected = self.selected.min(self.visible.len() - 1);
        self.scroll = self.scroll.min(self.selected);
    }

    pub(crate) fn ensure_selected_visible(&mut self, page_rows: usize) {
        let page = page_rows.max(1);
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if self.selected >= self.scroll + page {
            self.scroll = self.selected + 1 - page;
        }
    }

    pub(crate) fn move_selection(&mut self, delta: isize, page_rows: usize) {
        let len = self.visible.len();
        if len == 0 {
            self.selected = 0;
            self.scroll = 0;
            return;
        }
        let next = (self.selected as isize + delta).clamp(0, (len - 1) as isize) as usize;
        self.selected = next;
        self.ensure_selected_visible(page_rows);
    }

    pub(crate) fn dirty_count(&self) -> usize {
        self.snapshot.as_ref().map_or(0, |s| s.dirty_count())
    }
}

impl TerminalApp {
    pub(crate) fn trigger_git_scan(&mut self, refresh_github: bool) {
        if self.git.scanning {
            return;
        }
        self.git.scanning = true;
        let configured_roots = self.cfg.git_scan_roots.clone();
        let extra_cwds: Vec<PathBuf> = self
            .tabs
            .iter()
            .filter_map(|t| t.cwd_path())
            .collect();
        let cached_gh = self.git.github_cache.clone();
        let proxy = self.proxy.clone();

        std::thread::spawn(move || {
            let mut snap = scan_local_repos(&configured_roots, &extra_cwds, &cached_gh);
            let slugs: Vec<String> = snap
                .repos
                .iter()
                .filter_map(|r| r.github_slug.clone())
                .collect();
            let should_fetch_gh = refresh_github && snap.gh_available && !slugs.is_empty();
            snap.gh_loading = should_fetch_gh;
            let _ = proxy.send_event(UserEvent::GitUpdated(snap));

            if should_fetch_gh {
                let (gh_available, gh_authenticated, info) = enrich_github_info(slugs);
                let _ = proxy.send_event(UserEvent::GitGithubUpdated {
                    gh_available,
                    gh_authenticated,
                    info,
                });
            }
        });
        self.request_redraw();
    }

    pub(crate) fn git_open_selected_in_tab(&mut self) {
        let Some(path) = self.git.selected_repo().map(|r| r.path.clone()) else {
            return;
        };
        self.git.open = false;
        self.spawn_tab(Some(path));
    }

    pub(crate) fn git_init_selected(&mut self) {
        if self.git.action_running {
            return;
        }
        let Some((path, name, has_git)) = self
            .git
            .selected_repo()
            .map(|r| (r.path.clone(), r.name.clone(), r.has_git))
        else {
            return;
        };
        if has_git {
            return;
        }
        self.git.action_running = true;
        self.show_toast(format!("Initializing git in {name}..."));
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            let res = git_init(&path);
            let _ = proxy.send_event(UserEvent::GitActionFinished(res));
        });
    }

    pub(crate) fn git_fetch_selected(&mut self) {
        if self.git.action_running {
            return;
        }
        let Some((path, name, has_git)) = self
            .git
            .selected_repo()
            .map(|r| (r.path.clone(), r.name.clone(), r.has_git))
        else {
            return;
        };
        if !has_git {
            self.show_toast(format!("{name} is not a git repository yet"));
            return;
        }
        self.git.action_running = true;
        self.show_toast(format!("Fetching {name}..."));
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            let res = git_fetch(&path);
            let _ = proxy.send_event(UserEvent::GitActionFinished(res));
        });
    }

    pub(crate) fn git_pull_selected(&mut self) {
        if self.git.action_running {
            return;
        }
        let Some((path, name, has_git)) = self
            .git
            .selected_repo()
            .map(|r| (r.path.clone(), r.name.clone(), r.has_git))
        else {
            return;
        };
        if !has_git {
            self.show_toast(format!("{name} is not a git repository yet"));
            return;
        }
        self.git.action_running = true;
        self.show_toast(format!("Pulling {name}..."));
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            let res = git_pull(&path);
            let _ = proxy.send_event(UserEvent::GitActionFinished(res));
        });
    }

    pub(crate) fn git_fetch_all_repos(&mut self) {
        if self.git.action_running {
            return;
        }
        let paths: Vec<PathBuf> = self
            .git
            .snapshot
            .as_ref()
            .map(|s| {
                s.repos
                    .iter()
                    .filter(|r| r.has_git)
                    .map(|r| r.path.clone())
                    .collect()
            })
            .unwrap_or_default();
        if paths.is_empty() {
            return;
        }
        self.git.action_running = true;
        self.show_toast(format!("Fetching {} repos...", paths.len()));
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            let res = git_fetch_all(&paths);
            let _ = proxy.send_event(UserEvent::GitActionFinished(res));
        });
    }

    pub(crate) fn git_open_selected_on_github(&mut self) {
        if let Some(url) = self.git.selected_repo().and_then(|r| r.github_web_url()) {
            self.open_url(&url);
        } else {
            self.show_toast("No GitHub remote configured for this repo");
        }
    }

    pub(crate) fn handle_git_click(&mut self, px: f64, py: f64) -> bool {
        if let Some(r) = self.hit_zones.git_refresh_btn {
            if r.contains(px, py) {
                self.trigger_git_scan(true);
                self.show_toast("Refreshing Git & GitHub status...");
                return true;
            }
        }
        if let Some(r) = self.hit_zones.git_fetch_all_btn {
            if r.contains(px, py) {
                self.git_fetch_all_repos();
                return true;
            }
        }
        let filter_btns = self.hit_zones.git_filter_btns.clone();
        for (f, r) in filter_btns {
            if r.contains(px, py) {
                let keep = self.git.selected_repo().map(|repo| repo.path.clone());
                self.git.filter = f;
                self.git.scroll = 0;
                self.git.recompute_visible(keep.as_ref());
                self.request_redraw();
                return true;
            }
        }
        let sort_btns = self.hit_zones.git_sort_btns.clone();
        for (s, r) in sort_btns {
            if r.contains(px, py) {
                let keep = self.git.selected_repo().map(|repo| repo.path.clone());
                self.git.sort = s;
                self.git.scroll = 0;
                self.git.recompute_visible(keep.as_ref());
                self.request_redraw();
                return true;
            }
        }
        if let Some(r) = self.hit_zones.git_open_tab_btn {
            if r.contains(px, py) {
                self.git_open_selected_in_tab();
                return true;
            }
        }
        if let Some(r) = self.hit_zones.git_init_btn {
            if r.contains(px, py) {
                self.git_init_selected();
                return true;
            }
        }
        if let Some(r) = self.hit_zones.git_fetch_btn {
            if r.contains(px, py) {
                self.git_fetch_selected();
                return true;
            }
        }
        if let Some(r) = self.hit_zones.git_pull_btn {
            if r.contains(px, py) {
                self.git_pull_selected();
                return true;
            }
        }
        if let Some(r) = self.hit_zones.git_open_gh_btn {
            if r.contains(px, py) {
                self.git_open_selected_on_github();
                return true;
            }
        }
        if let Some(r) = self.hit_zones.git_ci_btn {
            if r.contains(px, py) {
                if let Some(url) = self
                    .git
                    .selected_repo()
                    .and_then(|repo| repo.github.as_ref())
                    .and_then(|gh| gh.ci_url.clone())
                {
                    self.open_url(&url);
                }
                return true;
            }
        }
        let pr_rows = self.hit_zones.git_pr_rows.clone();
        for (url, r) in pr_rows {
            if r.contains(px, py) {
                self.open_url(&url);
                return true;
            }
        }
        let rows = self.hit_zones.git_rows.clone();
        for (vis_idx, r) in rows {
            if r.contains(px, py) {
                let now = Instant::now();
                let is_double = self.git.last_row_click.is_some_and(|(last, t)| {
                    last == vis_idx && now.duration_since(t) < Duration::from_millis(380)
                });
                self.git.selected = vis_idx;
                self.git.last_row_click = Some((vis_idx, now));
                if is_double {
                    self.git.last_row_click = None;
                    self.git_open_selected_in_tab();
                } else {
                    self.request_redraw();
                }
                return true;
            }
        }
        false
    }

    pub(crate) fn handle_git_key(
        &mut self,
        key: &Key,
        physical_key: PhysicalKey,
        text: Option<&str>,
        event_loop: &ActiveEventLoop,
    ) {
        let ctrl = self.modifiers.control_key();
        let shift = self.modifiers.shift_key();
        let alt = self.modifiers.alt_key();
        let cmd = self.cmd_or_ctrl();

        if self.try_handle_global_tab_shortcut(key, physical_key) {
            return;
        }
        if self.super_held() && !matches!(key, Key::Character(_)) {
            return;
        }

        let page_rows = self.hit_zones.git_page_rows.max(1);

        match key {
            Key::Named(NamedKey::Escape) => {
                if !self.git.query.is_empty() {
                    self.git.query.clear();
                    self.git.recompute_visible(None);
                } else {
                    self.git.open = false;
                }
                self.request_redraw();
                return;
            }
            Key::Named(NamedKey::F2) => {
                self.cycle_theme();
                return;
            }
            Key::Named(NamedKey::Enter) => {
                self.git_open_selected_in_tab();
                return;
            }
            Key::Named(NamedKey::Tab) => {
                let keep = self.git.selected_repo().map(|r| r.path.clone());
                self.git.filter = self.git.filter.next();
                self.git.scroll = 0;
                self.git.recompute_visible(keep.as_ref());
                self.request_redraw();
                return;
            }
            Key::Named(NamedKey::ArrowUp) => {
                self.git.move_selection(-1, page_rows);
                self.request_redraw();
                return;
            }
            Key::Named(NamedKey::ArrowDown) => {
                self.git.move_selection(1, page_rows);
                self.request_redraw();
                return;
            }
            Key::Named(NamedKey::PageUp) => {
                self.git.move_selection(-(page_rows as isize), page_rows);
                self.request_redraw();
                return;
            }
            Key::Named(NamedKey::PageDown) => {
                self.git.move_selection(page_rows as isize, page_rows);
                self.request_redraw();
                return;
            }
            Key::Character(c)
                if self.tab_jump_mod()
                    && c.chars().next().is_some_and(|ch| ch.is_ascii_digit()) =>
            {
                if let Some(d) = c.chars().next().and_then(|ch| ch.to_digit(10)) {
                    if d >= 1 && (d as usize) <= self.tabs.len() {
                        self.git.open = false;
                        self.select_tab((d as usize) - 1);
                        return;
                    }
                }
            }
            Key::Character(c) if cmd && !alt => match c.to_ascii_lowercase().as_str() {
                "t" => {
                    self.git.open = false;
                    let cwd = self.tabs.get(self.active_tab).and_then(|t| t.cwd_path());
                    self.spawn_tab(cwd);
                    return;
                }
                "w" => {
                    self.close_tab(self.active_tab, event_loop);
                    return;
                }
                "k" if shift => {
                    self.cycle_theme();
                    return;
                }
                "r" if shift => {
                    self.reload_config();
                    return;
                }
                _ => {}
            },
            Key::Character(c) if alt && !ctrl && !self.super_held() => {
                match c.to_ascii_lowercase().as_str() {
                    "r" => {
                        self.trigger_git_scan(true);
                        self.show_toast("Refreshing Git & GitHub status...");
                        return;
                    }
                    "f" => {
                        self.git_fetch_selected();
                        return;
                    }
                    "p" => {
                        self.git_pull_selected();
                        return;
                    }
                    "o" => {
                        self.git_open_selected_on_github();
                        return;
                    }
                    "s" => {
                        let keep = self.git.selected_repo().map(|r| r.path.clone());
                        self.git.sort = self.git.sort.next();
                        self.git.scroll = 0;
                        self.git.recompute_visible(keep.as_ref());
                        self.request_redraw();
                        return;
                    }
                    _ => {}
                }
            }
            _ => {}
        }

        // Live filter input
        let super_held = self.super_held();
        match apply_text_input_key(&mut self.git.query, key, text, ctrl, alt, super_held) {
            TextInputOutcome::Edited => {
                self.git.selected = 0;
                self.git.scroll = 0;
                self.git.recompute_visible(None);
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
