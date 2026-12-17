//! Application service (`PanelService`) aggregating live host state, SSE fan-out, and actions.

use super::domain::{
    AgentDto, ApprovalDto, CommandDto, ComposeDirDto, ContainerDto, DockerDto, HealthDto,
    MonitorDto, PROTOCOL_VERSION, PanelError, PanelMode, PanelSnapshotDto, PanelSseEvent,
    ServerDto, ServerInspectionDto, Shortcut, ShortcutAction, ShortcutInput, UsageDto,
    detect_hostname, slugify_shortcut_id, unix_now,
};
use super::ports::{HeadlessBridge, PanelBridge, ShortcutStore, TomlShortcutStore};
use crate::agents::{ApprovalDecision, scan_agents};
use crate::commands::{CommandEvent, CommandManager, expand_directory};
use crate::docker::{ComposeAction, DockerEvent, DockerManager, RunningContainer, spawn_compose_job, spawn_ps_scan};
use crate::monitor::{
    ProcessSort, SystemMonitor, SystemSnapshot, filter_process_indices, send_process_signal,
    sort_processes,
};
use crate::servers::{ServerManager, inspect_server, ssh_exec_argv};
use crate::usage::{TimeRange, UsageReport, refresh_live_quotas_async, scan_local_usage};
use std::collections::HashMap;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

const DEFAULT_PROCESS_LIMIT: usize = 30;
const SSE_CHANNEL_CAPACITY: usize = 64;

pub struct PanelService {
    host: String,
    bridge: Arc<dyn PanelBridge>,
    shortcuts_store: Arc<dyn ShortcutStore>,
    monitor: Mutex<SystemMonitor>,
    commands: Mutex<CommandManager>,
    docker: Mutex<DockerManager>,
    servers: Mutex<ServerManager>,
    cached_usage: Mutex<Option<UsageReport>>,
    cached_monitor: Mutex<Option<SystemSnapshot>>,
    cached_agents: Mutex<Vec<AgentDto>>,
    cached_containers: Mutex<Vec<RunningContainer>>,
    cached_docker_error: Mutex<Option<String>>,
    cached_inspections: Mutex<HashMap<u64, ServerInspectionDto>>,
    subscribers: Mutex<Vec<mpsc::SyncSender<String>>>,
}

impl PanelService {
    pub fn new_headless() -> Arc<Self> {
        Self::new(
            Arc::new(HeadlessBridge),
            Arc::new(TomlShortcutStore::new(TomlShortcutStore::default_path())),
            SystemMonitor::new(),
            CommandManager::load(),
            DockerManager::load(),
            ServerManager::load(),
        )
    }

    pub fn new(
        bridge: Arc<dyn PanelBridge>,
        shortcuts_store: Arc<dyn ShortcutStore>,
        monitor: SystemMonitor,
        commands: CommandManager,
        docker: DockerManager,
        servers: ServerManager,
    ) -> Arc<Self> {
        Arc::new(Self {
            host: detect_hostname(),
            bridge,
            shortcuts_store,
            monitor: Mutex::new(monitor),
            commands: Mutex::new(commands),
            docker: Mutex::new(docker),
            servers: Mutex::new(servers),
            cached_usage: Mutex::new(None),
            cached_monitor: Mutex::new(None),
            cached_agents: Mutex::new(Vec::new()),
            cached_containers: Mutex::new(Vec::new()),
            cached_docker_error: Mutex::new(None),
            cached_inspections: Mutex::new(HashMap::new()),
            subscribers: Mutex::new(Vec::new()),
        })
    }

    pub fn mode(&self) -> PanelMode {
        self.bridge.mode()
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    pub fn health(&self) -> HealthDto {
        HealthDto {
            ok: true,
            protocol: PROTOCOL_VERSION,
            version: env!("CARGO_PKG_VERSION").to_string(),
            host: self.host.clone(),
            mode: self.bridge.mode(),
        }
    }

    pub fn subscribe_sse(&self) -> mpsc::Receiver<String> {
        let (tx, rx) = mpsc::sync_channel(SSE_CHANNEL_CAPACITY);
        let mut subs = self.subscribers.lock().unwrap_or_else(|e| e.into_inner());
        subs.push(tx);
        rx
    }

    pub fn has_subscribers(&self) -> bool {
        let subs = self.subscribers.lock().unwrap_or_else(|e| e.into_inner());
        !subs.is_empty()
    }

    pub fn broadcast_event(&self, event: &PanelSseEvent) {
        let frame = event.to_sse_frame();
        let mut subs = self.subscribers.lock().unwrap_or_else(|e| e.into_inner());
        subs.retain(|tx| match tx.try_send(frame.clone()) {
            Ok(()) => true,
            Err(mpsc::TrySendError::Full(_)) => true,
            Err(mpsc::TrySendError::Disconnected(_)) => false,
        });
    }

    /// Starts background polling loops (monitor/agents 2s, docker 5s, usage/ping 15s).
    pub fn start_background_pollers(self: &Arc<Self>, shutdown: Arc<AtomicBool>) {
        let svc = Arc::clone(self);
        thread::Builder::new()
            .name("panel-poller".to_string())
            .spawn(move || {
                // Initial warm-up so the first `/snapshot` is fast.
                svc.poll_monitor();
                svc.poll_agents();
                svc.poll_docker_async();
                svc.poll_usage();

                let mut last_2s = Instant::now();
                let mut last_5s = Instant::now();
                let mut last_15s = Instant::now();

                while !shutdown.load(Ordering::Relaxed) {
                    thread::sleep(Duration::from_millis(250));
                    if shutdown.load(Ordering::Relaxed) {
                        break;
                    }

                    let now = Instant::now();
                    if now.duration_since(last_2s) >= Duration::from_secs(2) {
                        last_2s = now;
                        if svc.has_subscribers() {
                            let mon = svc.poll_monitor();
                            svc.broadcast_event(&PanelSseEvent::Monitor(mon));
                            let agents = svc.poll_agents();
                            svc.broadcast_event(&PanelSseEvent::Agents(agents));
                        }
                    }

                    if now.duration_since(last_5s) >= Duration::from_secs(5) {
                        last_5s = now;
                        if svc.has_subscribers() {
                            svc.poll_docker_async();
                        }
                    }

                    if now.duration_since(last_15s) >= Duration::from_secs(15) {
                        last_15s = now;
                        if svc.has_subscribers() {
                            let usage = svc.poll_usage();
                            svc.broadcast_event(&PanelSseEvent::Usage(usage));
                            svc.broadcast_event(&PanelSseEvent::Ping);
                        }
                    }
                }
            })
            .ok();
    }

    pub fn poll_monitor(&self) -> MonitorDto {
        let snap = {
            let mut mon = self.monitor.lock().unwrap_or_else(|e| e.into_inner());
            mon.sample(ProcessSort::Cpu)
        };
        let dto = MonitorDto::from_snapshot(&snap, DEFAULT_PROCESS_LIMIT);
        *self.cached_monitor.lock().unwrap_or_else(|e| e.into_inner()) = Some(snap);
        dto
    }

    pub fn poll_agents(&self) -> Vec<AgentDto> {
        let tabs = self.bridge.tab_probes();
        let entries = scan_agents(&tabs);
        let dtos: Vec<AgentDto> = entries.iter().map(AgentDto::from).collect();
        *self.cached_agents.lock().unwrap_or_else(|e| e.into_inner()) = dtos.clone();
        dtos
    }

    pub fn poll_usage(&self) -> UsageDto {
        let report = scan_local_usage();
        let dto = UsageDto::from_report(&report, TimeRange::FiveHours);
        *self.cached_usage.lock().unwrap_or_else(|e| e.into_inner()) = Some(report);
        dto
    }

    pub fn poll_docker_async(self: &Arc<Self>) {
        let svc = Arc::clone(self);
        spawn_ps_scan(move |res| {
            match res {
                Ok(containers) => {
                    {
                        let mut docker = svc.docker.lock().unwrap_or_else(|e| e.into_inner());
                        docker.sync_statuses_from_containers(&containers);
                    }
                    *svc.cached_containers.lock().unwrap_or_else(|e| e.into_inner()) = containers;
                    *svc.cached_docker_error
                        .lock()
                        .unwrap_or_else(|e| e.into_inner()) = None;
                }
                Err(err) => {
                    *svc.cached_docker_error
                        .lock()
                        .unwrap_or_else(|e| e.into_inner()) = Some(err);
                }
            }
            if svc.has_subscribers() {
                let dto = svc.docker_dto();
                svc.broadcast_event(&PanelSseEvent::Docker(dto));
            }
        });
    }

    pub fn snapshot(&self, range: TimeRange) -> PanelSnapshotDto {
        let usage = {
            let guard = self.cached_usage.lock().unwrap_or_else(|e| e.into_inner());
            guard.as_ref().map(|r| UsageDto::from_report(r, range))
        };
        let monitor = {
            let guard = self.cached_monitor.lock().unwrap_or_else(|e| e.into_inner());
            guard
                .as_ref()
                .map(|s| MonitorDto::from_snapshot(s, DEFAULT_PROCESS_LIMIT))
        };
        let agents = self
            .cached_agents
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let approvals = self
            .bridge
            .pending_approvals()
            .iter()
            .map(ApprovalDto::from)
            .collect();
        let commands = self.commands_dto();
        let shortcuts = self.shortcuts_store.load().unwrap_or_default();
        let docker = self.docker_dto();
        let servers = self.servers_dto();

        PanelSnapshotDto {
            protocol: PROTOCOL_VERSION,
            host: self.host.clone(),
            mode: self.bridge.mode(),
            generated_at: unix_now(),
            usage,
            monitor,
            agents,
            approvals,
            commands,
            shortcuts,
            docker,
            servers,
        }
    }

    pub fn usage(&self, range: TimeRange) -> UsageDto {
        let existing = {
            let guard = self.cached_usage.lock().unwrap_or_else(|e| e.into_inner());
            guard.as_ref().map(|r| UsageDto::from_report(r, range))
        };
        if let Some(dto) = existing {
            return dto;
        }
        let report = scan_local_usage();
        let dto = UsageDto::from_report(&report, range);
        *self.cached_usage.lock().unwrap_or_else(|e| e.into_inner()) = Some(report);
        dto
    }

    pub fn refresh_usage(self: &Arc<Self>, range: TimeRange) -> UsageDto {
        let svc = Arc::clone(self);
        refresh_live_quotas_async(move || {
            let updated = svc.poll_usage();
            svc.broadcast_event(&PanelSseEvent::Usage(updated));
        });
        let report = scan_local_usage();
        let dto = UsageDto::from_report(&report, range);
        *self.cached_usage.lock().unwrap_or_else(|e| e.into_inner()) = Some(report);
        self.broadcast_event(&PanelSseEvent::Usage(dto.clone()));
        dto
    }

    pub fn monitor(&self, sort: ProcessSort, limit: usize, query: &str) -> MonitorDto {
        let mut snap = {
            let guard = self.cached_monitor.lock().unwrap_or_else(|e| e.into_inner());
            guard.clone()
        }
        .unwrap_or_else(|| {
            let mut mon = self.monitor.lock().unwrap_or_else(|e| e.into_inner());
            mon.sample(sort)
        });

        sort_processes(&mut snap.processes, sort);
        if !query.trim().is_empty() {
            let indices = filter_process_indices(&snap.processes, query);
            snap.processes = indices.into_iter().map(|i| snap.processes[i].clone()).collect();
        }
        MonitorDto::from_snapshot(&snap, limit.clamp(1, 200))
    }

    pub fn signal_process(&self, pid: i32, signal: &str) -> Result<(), PanelError> {
        let sig = match signal.to_ascii_lowercase().as_str() {
            "term" | "sigterm" => libc::SIGTERM,
            "kill" | "sigkill" => libc::SIGKILL,
            other => {
                return Err(PanelError::BadRequest(format!(
                    "Unsupported signal '{other}'; expected 'term' or 'kill'"
                )));
            }
        };
        send_process_signal(pid, sig).map_err(|e| PanelError::BadRequest(e.to_string()))
    }

    pub fn resolve_approval(&self, id: &str, decision: &str) -> Result<(), PanelError> {
        let parsed = match decision.to_ascii_lowercase().as_str() {
            "allow" | "approve" => ApprovalDecision::Allow,
            "deny" | "reject" => ApprovalDecision::Deny,
            other => {
                return Err(PanelError::BadRequest(format!(
                    "Unsupported decision '{other}'; expected 'allow' or 'deny'"
                )));
            }
        };
        self.bridge
            .resolve_approval(id, parsed)
            .map_err(PanelError::Unavailable)?;
        self.broadcast_event(&PanelSseEvent::ApprovalDismissed(id.to_string()));
        Ok(())
    }

    pub fn stop_agent(&self, pid: u32) -> Result<(), PanelError> {
        let pid_i32 = i32::try_from(pid)
            .map_err(|_| PanelError::BadRequest(format!("Invalid PID {pid}")))?;
        send_process_signal(pid_i32, libc::SIGTERM)
            .map_err(|e| PanelError::BadRequest(e.to_string()))
    }

    pub fn commands_dto(&self) -> Vec<CommandDto> {
        let cmds = self.commands.lock().unwrap_or_else(|e| e.into_inner());
        cmds.entries.iter().map(CommandDto::from).collect()
    }

    pub fn start_command(self: &Arc<Self>, id: u64) -> Result<(), PanelError> {
        let svc = Arc::clone(self);
        let on_event: Arc<dyn Fn(CommandEvent) + Send + Sync> = Arc::new(move |ev| {
            let dto = {
                let mut cmds = svc.commands.lock().unwrap_or_else(|e| e.into_inner());
                cmds.apply_event(ev);
                cmds.entries.iter().map(CommandDto::from).collect()
            };
            svc.broadcast_event(&PanelSseEvent::Commands(dto));
        });

        let result = {
            let mut cmds = self.commands.lock().unwrap_or_else(|e| e.into_inner());
            cmds.start(id, on_event)
        };
        match result {
            Ok(()) => {
                self.broadcast_event(&PanelSseEvent::Commands(self.commands_dto()));
                Ok(())
            }
            Err(e) => Err(map_command_error(e)),
        }
    }

    pub fn stop_command(self: &Arc<Self>, id: u64) -> Result<String, PanelError> {
        let svc = Arc::clone(self);
        let on_event: Arc<dyn Fn(CommandEvent) + Send + Sync> = Arc::new(move |ev| {
            let dto = {
                let mut cmds = svc.commands.lock().unwrap_or_else(|e| e.into_inner());
                cmds.apply_event(ev);
                cmds.entries.iter().map(CommandDto::from).collect()
            };
            svc.broadcast_event(&PanelSseEvent::Commands(dto));
        });

        let result = {
            let mut cmds = self.commands.lock().unwrap_or_else(|e| e.into_inner());
            cmds.stop(id, on_event)
        };
        match result {
            Ok(msg) => {
                self.broadcast_event(&PanelSseEvent::Commands(self.commands_dto()));
                Ok(msg)
            }
            Err(e) => Err(map_command_error(e)),
        }
    }

    pub fn list_shortcuts(&self) -> Result<Vec<Shortcut>, PanelError> {
        self.shortcuts_store.load()
    }

    pub fn create_shortcut(&self, input: ShortcutInput) -> Result<Shortcut, PanelError> {
        let mut shortcuts = self.shortcuts_store.load()?;
        let base_id = input
            .id
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(slugify_shortcut_id)
            .unwrap_or_else(|| slugify_shortcut_id(&input.label));

        let mut candidate = base_id.clone();
        let mut suffix = 2usize;
        while shortcuts.iter().any(|s| s.id == candidate) {
            candidate = format!("{base_id}-{suffix}");
            suffix += 1;
        }

        let shortcut = Shortcut {
            id: candidate,
            label: input.label.trim().to_string(),
            group: input.group.trim().to_string(),
            icon: input.icon.trim().to_string(),
            color: input.color.trim().to_string(),
            action: input.action,
        };
        shortcut.validate()?;
        shortcuts.push(shortcut.clone());
        self.shortcuts_store.save(&shortcuts)?;
        self.broadcast_event(&PanelSseEvent::Shortcuts(shortcuts));
        Ok(shortcut)
    }

    pub fn update_shortcut(&self, id: &str, input: ShortcutInput) -> Result<Shortcut, PanelError> {
        let mut shortcuts = self.shortcuts_store.load()?;
        let Some(existing) = shortcuts.iter_mut().find(|s| s.id == id) else {
            return Err(PanelError::NotFound(format!("Shortcut '{id}' not found")));
        };
        let updated = Shortcut {
            id: id.to_string(),
            label: input.label.trim().to_string(),
            group: input.group.trim().to_string(),
            icon: input.icon.trim().to_string(),
            color: input.color.trim().to_string(),
            action: input.action,
        };
        updated.validate()?;
        *existing = updated.clone();
        self.shortcuts_store.save(&shortcuts)?;
        self.broadcast_event(&PanelSseEvent::Shortcuts(shortcuts));
        Ok(updated)
    }

    pub fn delete_shortcut(&self, id: &str) -> Result<(), PanelError> {
        let mut shortcuts = self.shortcuts_store.load()?;
        let before = shortcuts.len();
        shortcuts.retain(|s| s.id != id);
        if shortcuts.len() == before {
            return Err(PanelError::NotFound(format!("Shortcut '{id}' not found")));
        }
        self.shortcuts_store.save(&shortcuts)?;
        self.broadcast_event(&PanelSseEvent::Shortcuts(shortcuts));
        Ok(())
    }

    pub fn reorder_shortcuts(&self, ids: &[String]) -> Result<Vec<Shortcut>, PanelError> {
        let mut shortcuts = self.shortcuts_store.load()?;
        let mut reordered = Vec::with_capacity(shortcuts.len());
        for id in ids {
            if let Some(pos) = shortcuts.iter().position(|s| &s.id == id) {
                reordered.push(shortcuts.remove(pos));
            }
        }
        // Keep any remaining shortcuts not listed in `ids` at the end in their original order.
        reordered.extend(shortcuts);
        self.shortcuts_store.save(&reordered)?;
        self.broadcast_event(&PanelSseEvent::Shortcuts(reordered.clone()));
        Ok(reordered)
    }

    pub fn trigger_shortcut(&self, id: &str) -> Result<String, PanelError> {
        let shortcuts = self.shortcuts_store.load()?;
        let shortcut = shortcuts
            .into_iter()
            .find(|s| s.id == id)
            .ok_or_else(|| PanelError::NotFound(format!("Shortcut '{id}' not found")))?;

        execute_shortcut(&shortcut, self.bridge.as_ref())
    }

    pub fn docker_dto(&self) -> DockerDto {
        let compose_dirs = {
            let docker = self.docker.lock().unwrap_or_else(|e| e.into_inner());
            docker.entries.iter().map(ComposeDirDto::from).collect()
        };
        let containers = self
            .cached_containers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(ContainerDto::from)
            .collect();
        let error = self
            .cached_docker_error
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        DockerDto {
            compose_dirs,
            containers,
            error,
        }
    }

    pub fn docker_compose_action(
        self: &Arc<Self>,
        id: u64,
        action_str: &str,
    ) -> Result<String, PanelError> {
        let action = match action_str.to_ascii_lowercase().as_str() {
            "up" => ComposeAction::Up,
            "down" => ComposeAction::Down,
            "restart" => ComposeAction::Restart,
            "rebuild" => ComposeAction::Rebuild,
            other => {
                return Err(PanelError::BadRequest(format!(
                    "Unsupported docker action '{other}'; expected up|down|restart|rebuild"
                )));
            }
        };

        let dir_path = {
            let mut docker = self.docker.lock().unwrap_or_else(|e| e.into_inner());
            let entry = docker
                .find_by_id_mut(id)
                .ok_or_else(|| PanelError::NotFound(format!("Compose directory id={id}")))?;
            entry.jobs_running += 1;
            expand_directory(&entry.directory)
        };

        let svc = Arc::clone(self);
        let on_event: Arc<dyn Fn(DockerEvent) + Send + Sync> = Arc::new(move |ev| {
            {
                let mut docker = svc.docker.lock().unwrap_or_else(|e| e.into_inner());
                docker.apply_event(ev);
            }
            svc.broadcast_event(&PanelSseEvent::Docker(svc.docker_dto()));
        });

        let label = action.label().to_string();
        spawn_compose_job(id, action, label.clone(), dir_path, on_event);
        self.broadcast_event(&PanelSseEvent::Docker(self.docker_dto()));
        Ok(format!("Started {label}"))
    }

    pub fn servers_dto(&self) -> Vec<ServerDto> {
        let servers = self.servers.lock().unwrap_or_else(|e| e.into_inner());
        let inspections = self
            .cached_inspections
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        servers
            .entries
            .iter()
            .map(|s| ServerDto::from_server(s, &inspections))
            .collect()
    }

    pub fn inspect_server(&self, id: u64) -> Result<ServerInspectionDto, PanelError> {
        let server = {
            let servers = self.servers.lock().unwrap_or_else(|e| e.into_inner());
            servers
                .find_by_id(id)
                .cloned()
                .ok_or_else(|| PanelError::NotFound(format!("Server id={id}")))?
        };
        let inspection = inspect_server(&server).map_err(PanelError::Internal)?;
        let dto = ServerInspectionDto::from(&inspection);
        self.cached_inspections
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id, dto.clone());
        self.broadcast_event(&PanelSseEvent::Servers(self.servers_dto()));
        Ok(dto)
    }

    pub fn run_server_command(&self, server_id: u64, cmd_id: u64) -> Result<String, PanelError> {
        let (server, cmd) = {
            let servers = self.servers.lock().unwrap_or_else(|e| e.into_inner());
            let server = servers
                .find_by_id(server_id)
                .cloned()
                .ok_or_else(|| PanelError::NotFound(format!("Server id={server_id}")))?;
            let cmd = server
                .commands
                .iter()
                .find(|c| c.id == cmd_id)
                .cloned()
                .ok_or_else(|| PanelError::NotFound(format!("Server command id={cmd_id}")))?;
            (server, cmd)
        };

        let home = dirs::home_dir();
        let argv = ssh_exec_argv(&server, &cmd.command, home.as_deref());
        let (bin, args) = argv
            .split_first()
            .ok_or_else(|| PanelError::Internal("Empty ssh command".to_string()))?;

        Command::new(bin)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| PanelError::Internal(format!("Failed to launch ssh command: {e}")))?;

        Ok(format!(
            "Triggered '{}' on {}",
            cmd.display_name(),
            server.display_name()
        ))
    }
}

fn map_command_error(err: crate::commands::CommandError) -> PanelError {
    use crate::commands::CommandError;
    match err {
        CommandError::NotFound(id) => PanelError::NotFound(format!("Command id={id}")),
        CommandError::AlreadyRunning(id) => {
            PanelError::Conflict(format!("Command id={id} is already running"))
        }
        CommandError::NotRunning(id) => {
            PanelError::Conflict(format!("Command id={id} is not running"))
        }
        other => PanelError::BadRequest(other.to_string()),
    }
}

fn execute_shortcut(shortcut: &Shortcut, bridge: &dyn PanelBridge) -> Result<String, PanelError> {
    match &shortcut.action {
        ShortcutAction::OpenApp { app } => {
            let app = app.trim();
            if app.is_empty() {
                return Err(PanelError::BadRequest("App name cannot be empty".into()));
            }
            #[cfg(target_os = "macos")]
            let mut cmd = {
                let mut c = Command::new("open");
                c.arg("-a").arg(app);
                c
            };
            #[cfg(not(target_os = "macos"))]
            let mut cmd = Command::new(app);

            cmd.stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|e| PanelError::Internal(format!("Failed to open app '{app}': {e}")))?;
            Ok(format!("Opened {app}"))
        }
        ShortcutAction::OpenUrl { url } => {
            let url = url.trim();
            if !(url.starts_with("http://") || url.starts_with("https://")) {
                return Err(PanelError::BadRequest(
                    "URL must start with http:// or https://".into(),
                ));
            }
            #[cfg(target_os = "macos")]
            let opener = "open";
            #[cfg(not(target_os = "macos"))]
            let opener = "xdg-open";

            Command::new(opener)
                .arg(url)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|e| PanelError::Internal(format!("Failed to open URL: {e}")))?;
            Ok(format!("Opened {url}"))
        }
        ShortcutAction::RunCommand {
            command,
            directory,
            in_terminal,
        } => {
            let trimmed = command.trim();
            if trimmed.is_empty() {
                return Err(PanelError::BadRequest("Command cannot be empty".into()));
            }
            if *in_terminal {
                if let Ok(()) = bridge.run_in_terminal(trimmed, directory.as_deref()) {
                    return Ok(format!("Running '{}' in terminal", shortcut.label));
                }
            }
            let mut cmd = Command::new("sh");
            cmd.arg("-lc").arg(trimmed);
            if let Some(dir) = directory.as_deref().filter(|d| !d.trim().is_empty()) {
                cmd.current_dir(expand_directory(dir));
            }
            cmd.stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|e| PanelError::Internal(format!("Failed to spawn command: {e}")))?;
            Ok(format!("Started '{}'", shortcut.label))
        }
    }
}
