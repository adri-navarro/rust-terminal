//! GUI bridge and lifecycle helpers connecting `TerminalApp` with `crate::panel`.

use crate::agents::{ApprovalDecision, PendingApproval, TabProbeInput};
use crate::commands::{CommandManager, expand_directory};
use crate::docker::DockerManager;
use crate::monitor::SystemMonitor;
use crate::panel::{
    ApprovalDto, PairingPayload, PanelBridge, PanelMode, PanelService, PanelSseEvent, TabDto,
    TomlShortcutStore, generate_token, start_panel_server,
};
use crate::servers::ServerManager;
use crate::ui::app::{TerminalApp, UserEvent};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use winit::event_loop::EventLoopProxy;

/// Live bridge between the background HTTP/SSE `PanelService` and `TerminalApp`.
pub(crate) struct GuiPanelBridge {
    proxy: EventLoopProxy<UserEvent>,
    tab_probes: Mutex<Vec<TabProbeInput>>,
    tabs: Mutex<Vec<TabDto>>,
    approvals: Mutex<Vec<PendingApproval>>,
}

impl GuiPanelBridge {
    pub(crate) fn new(proxy: EventLoopProxy<UserEvent>) -> Arc<Self> {
        Arc::new(Self {
            proxy,
            tab_probes: Mutex::new(Vec::new()),
            tabs: Mutex::new(Vec::new()),
            approvals: Mutex::new(Vec::new()),
        })
    }

    pub(crate) fn set_tab_probes(&self, probes: Vec<TabProbeInput>) {
        *self.tab_probes.lock().unwrap_or_else(|e| e.into_inner()) = probes;
    }

    pub(crate) fn set_tabs(&self, tabs: Vec<TabDto>) {
        *self.tabs.lock().unwrap_or_else(|e| e.into_inner()) = tabs;
    }

    pub(crate) fn push_approval(&self, req: PendingApproval) {
        let mut guard = self.approvals.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = guard.iter_mut().find(|a| a.id == req.id) {
            *existing = req;
        } else {
            guard.push(req);
        }
    }

    pub(crate) fn dismiss_approval(&self, id: &str) {
        let mut guard = self.approvals.lock().unwrap_or_else(|e| e.into_inner());
        guard.retain(|a| a.id != id);
    }
}

impl PanelBridge for GuiPanelBridge {
    fn mode(&self) -> PanelMode {
        PanelMode::Gui
    }

    fn tab_probes(&self) -> Vec<TabProbeInput> {
        self.tab_probes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn pending_approvals(&self) -> Vec<PendingApproval> {
        self.approvals
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn resolve_approval(&self, id: &str, decision: ApprovalDecision) -> Result<(), String> {
        {
            let mut guard = self.approvals.lock().unwrap_or_else(|e| e.into_inner());
            let before = guard.len();
            guard.retain(|a| a.id != id);
            if guard.len() == before {
                return Err(format!("Pending approval '{id}' not found"));
            }
        }
        self.proxy
            .send_event(UserEvent::PanelResolveApproval {
                id: id.to_string(),
                decision,
            })
            .map_err(|_| "GUI event loop closed".to_string())
    }

    fn run_in_terminal(&self, command: &str, directory: Option<&str>) -> Result<(), String> {
        self.proxy
            .send_event(UserEvent::PanelRunInTerminal {
                command: command.to_string(),
                directory: directory.map(str::to_string),
            })
            .map_err(|_| "GUI event loop closed".to_string())
    }

    fn tabs(&self) -> Vec<TabDto> {
        self.tabs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn focus_tab(&self, index: usize) -> Result<(), String> {
        let count = self.tabs.lock().unwrap_or_else(|e| e.into_inner()).len();
        if index >= count {
            return Err(format!("Tab index {index} out of range (open tabs: {count})"));
        }
        self.proxy
            .send_event(UserEvent::PanelFocusTab { index })
            .map_err(|_| "GUI event loop closed".to_string())
    }

    fn send_tab_input(&self, index: usize, bytes: Vec<u8>) -> Result<(), String> {
        let count = self.tabs.lock().unwrap_or_else(|e| e.into_inner()).len();
        if index >= count {
            return Err(format!("Tab index {index} out of range (open tabs: {count})"));
        }
        self.proxy
            .send_event(UserEvent::PanelSendTabInput { index, bytes })
            .map_err(|_| "GUI event loop closed".to_string())
    }
}

impl TerminalApp {
    /// Starts or stops the embedded Second Panel server to match `self.cfg.panel.enabled`.
    pub(crate) fn sync_panel_server(&mut self) {
        if !self.cfg.panel.enabled {
            self.panel_server = None;
            self.panel_service = None;
            self.panel_error = None;
            return;
        }

        if self.cfg.panel.token.trim().is_empty() {
            self.cfg.panel.token = generate_token();
            let _ = self.cfg.save();
        }

        if self.panel_server.is_some() {
            return;
        }

        let service = PanelService::new(
            self.panel_bridge.clone(),
            Arc::new(TomlShortcutStore::new(TomlShortcutStore::default_path())),
            SystemMonitor::new(),
            CommandManager::load(),
            DockerManager::load(),
            ServerManager::load(),
        );
        service.set_git_scan_roots(self.cfg.git_scan_roots.clone());

        match start_panel_server(
            &self.cfg.panel.bind,
            self.cfg.panel.port,
            self.cfg.panel.token.clone(),
            Arc::clone(&service),
            true,
        ) {
            Ok(handle) => {
                tracing::info!(addr = %handle.local_addr(), "Embedded Second Panel server started");
                self.panel_service = Some(service);
                self.panel_server = Some(handle);
                self.panel_error = None;
            }
            Err(err) => {
                tracing::warn!(error = %err, "Failed to start embedded Second Panel server");
                self.panel_service = None;
                self.panel_server = None;
                self.panel_error = Some(err);
            }
        }
    }

    pub(crate) fn toggle_panel_server(&mut self) {
        self.cfg.panel.enabled = !self.cfg.panel.enabled;
        let _ = self.cfg.save();
        self.sync_panel_server();
        if self.cfg.panel.enabled {
            if let Some(ref handle) = self.panel_server {
                let url = handle.pairing_payload().url;
                self.show_toast(format!("Second Panel enabled ({url})"));
            } else if let Some(ref err) = self.panel_error {
                self.show_toast(format!("Second Panel error: {err}"));
            }
        } else {
            self.show_toast("Second Panel disabled".to_string());
        }
        self.request_redraw();
    }

    pub(crate) fn regenerate_panel_token(&mut self) {
        self.cfg.panel.token = generate_token();
        let _ = self.cfg.save();
        // Restart server if currently running so the new token takes effect immediately.
        if self.panel_server.is_some() {
            self.panel_server = None;
            self.panel_service = None;
            self.sync_panel_server();
        }
        self.show_toast("Second Panel token regenerated".to_string());
        self.request_redraw();
    }

    pub(crate) fn panel_pairing_payload(&self) -> Option<PairingPayload> {
        self.panel_server
            .as_ref()
            .map(crate::panel::PanelServerHandle::pairing_payload)
    }

    pub(crate) fn copy_panel_url(&mut self) {
        if let Some(payload) = self.panel_pairing_payload() {
            if self.set_clipboard_text(&payload.url) {
                self.show_toast(format!("Copied URL: {}", payload.url));
            }
        } else {
            self.show_toast("Enable Second Panel first".to_string());
        }
    }

    pub(crate) fn copy_panel_token(&mut self) {
        if self.cfg.panel.token.trim().is_empty() {
            self.show_toast("No Second Panel token yet".to_string());
            return;
        }
        let tok = self.cfg.panel.token.clone();
        if self.set_clipboard_text(&tok) {
            self.show_toast("Copied Second Panel token".to_string());
        }
    }

    pub(crate) fn copy_panel_pairing_json(&mut self) {
        if let Some(payload) = self.panel_pairing_payload() {
            if let Ok(json) = serde_json::to_string(&payload)
                && self.set_clipboard_text(&json)
            {
                self.show_toast("Copied pairing JSON for tablet".to_string());
            }
        } else {
            self.show_toast("Enable Second Panel first".to_string());
        }
    }

    pub(crate) fn notify_panel_approval_requested(&self, req: &PendingApproval) {
        self.panel_bridge.push_approval(req.clone());
        if let Some(ref svc) = self.panel_service {
            svc.broadcast_event(&PanelSseEvent::ApprovalRequested(ApprovalDto::from(req)));
        }
    }

    pub(crate) fn notify_panel_approval_dismissed(&self, id: &str) {
        self.panel_bridge.dismiss_approval(id);
        if let Some(ref svc) = self.panel_service {
            svc.broadcast_event(&PanelSseEvent::ApprovalDismissed(id.to_string()));
        }
    }

    pub(crate) fn resolve_approval_from_panel(&mut self, id: String, decision: ApprovalDecision) {
        self.agents_sidebar.dismiss_approval(&id);
        if let Some(ref srv) = self.approval_server {
            srv.resolve(&id, decision);
        }
        self.show_toast(format!("Panel: {}", decision.label()));
        self.request_redraw();
    }

    pub(crate) fn run_panel_command_in_tab(&mut self, command: &str, directory: Option<&str>) {
        let cwd = directory
            .filter(|d| !d.trim().is_empty())
            .map(expand_directory)
            .or_else(|| self.tabs.get(self.active_tab).and_then(|t| t.cwd_path()));
        if !self.spawn_tab(cwd) {
            return;
        }
        if !command.trim().is_empty()
            && let Some(tab) = self.tabs.get_mut(self.active_tab)
        {
            let line = format!("{command}\r");
            tab.write_bytes(line.as_bytes());
        }
        self.last_input = Instant::now();
        self.cursor_blink_on = true;
        let short: String = command.chars().take(48).collect();
        let toast = if short.trim().is_empty() {
            "Panel: opened terminal".to_string()
        } else {
            format!("Panel: {short}")
        };
        self.show_toast(toast);
        self.request_redraw();
    }

    pub(crate) fn focus_tab_from_panel(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        self.palette.open = false;
        self.usage.open = false;
        self.monitor.open = false;
        self.commands.open = false;
        self.servers.open = false;
        self.settings.close();
        self.docker.open = false;
        self.git.open = false;
        self.markdown.open = false;
        self.select_tab(index);
        if let Some(ref w) = self.window {
            w.focus_window();
        }
        self.request_redraw();
    }

    pub(crate) fn send_tab_input_from_panel(&mut self, index: usize, bytes: Vec<u8>) {
        if let Some(tab) = self.tabs.get_mut(index) {
            tab.write_bytes(&bytes);
            self.last_input = Instant::now();
            self.cursor_blink_on = true;
            self.request_redraw();
        }
    }
}
