//! Pure domain types, wire DTOs (v1), shortcuts, and security helpers for the Second Panel server.

use crate::agents::{AgentEntry, AgentSource, AgentStatus, PendingApproval};
use crate::commands::ManagedCommand;
use crate::docker::{ComposeDir, RunningContainer};
use crate::git::{GitSnapshot, RepoInfo};
use crate::monitor::{DiskInfo, MemoryInfo, ProcessInfo, SystemSnapshot};
use crate::servers::{RemoteContainer, RemoteStack, Server, ServerCommand, ServerInspection};
use crate::usage::{AgentUsage, ModelUsage, TimeRange, TokenStats, UsageReport, WindowQuota};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::net::UdpSocket;
use std::time::{SystemTime, UNIX_EPOCH};
use thiserror::Error;

pub const PROTOCOL_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PanelMode {
    Gui,
    Headless,
}

#[derive(Debug, Error)]
pub enum PanelError {
    #[error("Unauthorized")]
    Unauthorized,
    #[error("Not found: {0}")]
    NotFound(String),
    #[error("Bad request: {0}")]
    BadRequest(String),
    #[error("Conflict: {0}")]
    Conflict(String),
    #[error("Action unavailable in current mode: {0}")]
    Unavailable(String),
    #[error("Internal error: {0}")]
    Internal(String),
}

impl PanelError {
    pub fn http_status(&self) -> (u16, &'static str) {
        match self {
            Self::Unauthorized => (401, "Unauthorized"),
            Self::NotFound(_) => (404, "Not Found"),
            Self::BadRequest(_) => (400, "Bad Request"),
            Self::Conflict(_) => (409, "Conflict"),
            Self::Unavailable(_) => (501, "Not Implemented"),
            Self::Internal(_) => (500, "Internal Server Error"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SystemOp {
    VolumeUp,
    VolumeDown,
    VolumeMute,
    VolumeSet,
    BrightnessUp,
    BrightnessDown,
    MediaPlayPause,
    MediaNext,
    MediaPrev,
    LockScreen,
    SleepDisplay,
    ToggleDnd,
    PasteText,
    Keystroke,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ShortcutAction {
    OpenApp {
        app: String,
    },
    OpenUrl {
        url: String,
    },
    RunCommand {
        command: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        directory: Option<String>,
        #[serde(default)]
        in_terminal: bool,
    },
    System {
        op: SystemOp,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value: Option<i32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shortcut {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub group: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub icon: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub color: String,
    pub action: ShortcutAction,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShortcutInput {
    #[serde(default)]
    pub id: Option<String>,
    pub label: String,
    #[serde(default)]
    pub group: String,
    #[serde(default)]
    pub icon: String,
    #[serde(default)]
    pub color: String,
    pub action: ShortcutAction,
}

impl Shortcut {
    pub fn validate(&self) -> Result<(), PanelError> {
        if self.id.trim().is_empty() {
            return Err(PanelError::BadRequest("Shortcut id cannot be empty".into()));
        }
        if self.label.trim().is_empty() {
            return Err(PanelError::BadRequest(
                "Shortcut label cannot be empty".into(),
            ));
        }
        match &self.action {
            ShortcutAction::OpenApp { app } if app.trim().is_empty() => {
                Err(PanelError::BadRequest("App name cannot be empty".into()))
            }
            ShortcutAction::OpenUrl { url }
                if !(url.trim().starts_with("http://") || url.trim().starts_with("https://")) =>
            {
                Err(PanelError::BadRequest(
                    "URL must start with http:// or https://".into(),
                ))
            }
            ShortcutAction::RunCommand { command, .. } if command.trim().is_empty() => {
                Err(PanelError::BadRequest("Command cannot be empty".into()))
            }
            ShortcutAction::System {
                op: SystemOp::VolumeSet,
                value,
                ..
            } => match value {
                Some(v) if (0..=100).contains(v) => Ok(()),
                _ => Err(PanelError::BadRequest(
                    "volume_set requires 'value' between 0 and 100".into(),
                )),
            },
            ShortcutAction::System {
                op: SystemOp::PasteText,
                text,
                ..
            } if text.as_deref().unwrap_or("").is_empty() => Err(PanelError::BadRequest(
                "paste_text requires non-empty 'text'".into(),
            )),
            ShortcutAction::System {
                op: SystemOp::Keystroke,
                text,
                ..
            } => {
                let raw = text.as_deref().unwrap_or("").trim();
                super::system::parse_keystroke(raw).map(|_| ())
            }
            _ => Ok(()),
        }
    }
}

pub fn slugify_shortcut_id(raw: &str) -> String {
    let mut slug = String::new();
    let mut prev_dash = false;
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !slug.is_empty() {
            slug.push('-');
            prev_dash = true;
        }
    }
    let trimmed = slug.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "shortcut".to_string()
    } else {
        trimmed
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairingPayload {
    pub v: u32,
    pub host: String,
    pub url: String,
    pub token: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HealthDto {
    pub ok: bool,
    pub protocol: u32,
    pub version: String,
    pub host: String,
    pub mode: PanelMode,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TokenStatsDto {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub reasoning_tokens: u64,
    pub total_tokens: u64,
    pub cache_hit_pct: f64,
    pub requests: u64,
    pub sessions: u64,
    pub estimated_cost_usd: f64,
}

impl From<&TokenStats> for TokenStatsDto {
    fn from(s: &TokenStats) -> Self {
        Self {
            input_tokens: s.input_tokens,
            output_tokens: s.output_tokens,
            cache_read_tokens: s.cache_read_tokens,
            cache_write_tokens: s.cache_write_tokens,
            reasoning_tokens: s.reasoning_tokens,
            total_tokens: s.total_tokens(),
            cache_hit_pct: s.cache_hit_pct(),
            requests: s.requests,
            sessions: s.sessions,
            estimated_cost_usd: s.estimated_cost_usd,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WindowQuotaDto {
    pub used_tokens: u64,
    pub requests: u64,
    pub reset_in_secs: Option<u64>,
    pub live_used_pct: Option<f64>,
    pub live_remaining_pct: Option<f64>,
}

impl From<&WindowQuota> for WindowQuotaDto {
    fn from(q: &WindowQuota) -> Self {
        Self {
            used_tokens: q.used_tokens,
            requests: q.requests,
            reset_in_secs: q.reset_in_secs,
            live_used_pct: q.live_used_pct,
            live_remaining_pct: q.live_remaining_pct(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentUsageDto {
    pub id: String,
    pub name: String,
    pub detected: bool,
    pub stats: TokenStatsDto,
    pub top_model: Option<String>,
    pub last_active: Option<u64>,
    pub quota_5h: WindowQuotaDto,
    pub quota_weekly: WindowQuotaDto,
}

impl From<&AgentUsage> for AgentUsageDto {
    fn from(a: &AgentUsage) -> Self {
        Self {
            id: a.id.to_string(),
            name: a.name.to_string(),
            detected: a.detected,
            stats: TokenStatsDto::from(&a.stats),
            top_model: a.top_model.clone(),
            last_active: a.last_active,
            quota_5h: WindowQuotaDto::from(&a.quota_5h),
            quota_weekly: WindowQuotaDto::from(&a.quota_weekly),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelUsageDto {
    pub model: String,
    pub agent_id: String,
    pub agent_name: String,
    pub stats: TokenStatsDto,
}

impl From<&ModelUsage> for ModelUsageDto {
    fn from(m: &ModelUsage) -> Self {
        Self {
            model: m.model.clone(),
            agent_id: m.agent_id.to_string(),
            agent_name: m.agent_name.to_string(),
            stats: TokenStatsDto::from(&m.stats),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UsageDto {
    pub range: String,
    pub generated_at: u64,
    pub scan_duration_ms: u64,
    pub files_scanned: usize,
    pub total: TokenStatsDto,
    pub agents: Vec<AgentUsageDto>,
    pub models: Vec<ModelUsageDto>,
}

impl UsageDto {
    pub fn from_report(report: &UsageReport, range: TimeRange) -> Self {
        let snap = report.snapshot(range);
        Self {
            range: range.label().to_string(),
            generated_at: report.generated_at,
            scan_duration_ms: report.scan_duration_ms,
            files_scanned: report.files_scanned,
            total: TokenStatsDto::from(&snap.total),
            agents: snap.agents.iter().map(AgentUsageDto::from).collect(),
            models: snap.models.iter().take(12).map(ModelUsageDto::from).collect(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryDto {
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub free_bytes: u64,
    pub available_bytes: u64,
    pub cached_bytes: u64,
    pub swap_total_bytes: u64,
    pub swap_used_bytes: u64,
    pub used_pct: f32,
}

impl From<&MemoryInfo> for MemoryDto {
    fn from(m: &MemoryInfo) -> Self {
        Self {
            total_bytes: m.total_bytes,
            used_bytes: m.used_bytes,
            free_bytes: m.free_bytes,
            available_bytes: m.available_bytes,
            cached_bytes: m.cached_bytes,
            swap_total_bytes: m.swap_total_bytes,
            swap_used_bytes: m.swap_used_bytes,
            used_pct: m.used_pct,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiskDto {
    pub mount: String,
    pub fs_type: String,
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub free_bytes: u64,
    pub used_pct: f32,
}

impl From<&DiskInfo> for DiskDto {
    fn from(d: &DiskInfo) -> Self {
        Self {
            mount: d.mount.clone(),
            fs_type: d.fs_type.clone(),
            total_bytes: d.total_bytes,
            used_bytes: d.used_bytes,
            free_bytes: d.free_bytes,
            used_pct: d.used_pct,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProcessDto {
    pub pid: i32,
    pub name: String,
    pub state: String,
    pub cpu_pct: f32,
    pub mem_bytes: u64,
    pub mem_pct: f32,
    pub threads: u32,
}

impl From<&ProcessInfo> for ProcessDto {
    fn from(p: &ProcessInfo) -> Self {
        Self {
            pid: p.pid,
            name: p.name.clone(),
            state: p.state.to_string(),
            cpu_pct: p.cpu_pct,
            mem_bytes: p.mem_bytes,
            mem_pct: p.mem_pct,
            threads: p.threads,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MonitorDto {
    pub cpu_total_pct: f32,
    pub cpu_cores_pct: Vec<f32>,
    pub cpu_history: Vec<f32>,
    pub load_avg: [f32; 3],
    pub uptime_secs: u64,
    pub memory: MemoryDto,
    pub disks: Vec<DiskDto>,
    pub processes: Vec<ProcessDto>,
    pub total_processes: usize,
    pub running_processes: usize,
}

impl MonitorDto {
    pub fn from_snapshot(snap: &SystemSnapshot, limit: usize) -> Self {
        Self {
            cpu_total_pct: snap.cpu_total_pct,
            cpu_cores_pct: snap.cpu_cores_pct.clone(),
            cpu_history: snap.cpu_history.clone(),
            load_avg: [snap.load_avg.0, snap.load_avg.1, snap.load_avg.2],
            uptime_secs: snap.uptime_secs,
            memory: MemoryDto::from(&snap.memory),
            disks: snap.disks.iter().map(DiskDto::from).collect(),
            processes: snap
                .processes
                .iter()
                .take(limit)
                .map(ProcessDto::from)
                .collect(),
            total_processes: snap.total_processes,
            running_processes: snap.running_processes,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentDto {
    pub pid: u32,
    pub kind: String,
    pub name: String,
    pub status: String,
    pub cwd: String,
    pub source: String,
    pub tab_index: Option<usize>,
    pub tab_title: Option<String>,
    #[serde(default)]
    pub tail_lines: Vec<String>,
}

impl From<&AgentEntry> for AgentDto {
    fn from(e: &AgentEntry) -> Self {
        let status = match e.status {
            AgentStatus::Waiting => "waiting",
            AgentStatus::Done => "done",
            AgentStatus::Working => "working",
        };
        let (source, tab_index, tab_title) = match &e.source {
            AgentSource::Tab {
                tab_index,
                tab_title,
            } => ("tab", Some(*tab_index), Some(tab_title.clone())),
            AgentSource::External => ("external", None, None),
        };
        Self {
            pid: e.pid,
            kind: e.kind.to_string(),
            name: e.name.clone(),
            status: status.to_string(),
            cwd: e.cwd.clone(),
            source: source.to_string(),
            tab_index,
            tab_title,
            tail_lines: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NowPlayingDto {
    pub app: String,
    pub title: String,
    pub artist: String,
    pub playing: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemStateDto {
    pub volume_pct: Option<u8>,
    pub muted: Option<bool>,
    pub battery_pct: Option<u8>,
    pub battery_charging: Option<bool>,
    pub now_playing: Option<NowPlayingDto>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TabDto {
    pub index: usize,
    pub title: String,
    pub cwd: String,
    pub active: bool,
    pub has_bell: bool,
    pub shell_pid: Option<u32>,
    pub last_output_elapsed_secs: u64,
    #[serde(default)]
    pub tail_lines: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_name: Option<String>,
}

/// Encodes a named quick-key action into terminal PTY bytes.
pub fn encode_tab_key(key: &str) -> Result<Vec<u8>, PanelError> {
    match key.trim().to_ascii_lowercase().as_str() {
        "ctrl_c" | "ctrl+c" | "sigint" => Ok(vec![0x03]),
        "ctrl_d" | "ctrl+d" | "eof" => Ok(vec![0x04]),
        "ctrl_z" | "ctrl+z" => Ok(vec![0x1a]),
        "ctrl_l" | "ctrl+l" => Ok(vec![0x0c]),
        "enter" | "return" => Ok(vec![b'\r']),
        "escape" | "esc" => Ok(vec![0x1b]),
        "tab" => Ok(vec![b'\t']),
        "up" => Ok(b"\x1b[A".to_vec()),
        "down" => Ok(b"\x1b[B".to_vec()),
        "right" => Ok(b"\x1b[C".to_vec()),
        "left" => Ok(b"\x1b[D".to_vec()),
        "y_enter" => Ok(b"y\r".to_vec()),
        "n_enter" => Ok(b"n\r".to_vec()),
        other => Err(PanelError::BadRequest(format!(
            "Unsupported tab key '{other}'; expected ctrl_c|ctrl_d|ctrl_z|ctrl_l|enter|escape|tab|up|down|left|right|y_enter|n_enter"
        ))),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApprovalDto {
    pub id: String,
    pub tool: String,
    pub project: String,
    pub cwd: String,
    pub command: String,
    pub reason: String,
}

impl From<&PendingApproval> for ApprovalDto {
    fn from(a: &PendingApproval) -> Self {
        Self {
            id: a.id.clone(),
            tool: a.tool.clone(),
            project: a.project.clone(),
            cwd: a.cwd.clone(),
            command: a.command.clone(),
            reason: a.reason.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandInput {
    #[serde(default)]
    pub name: String,
    pub command: String,
    #[serde(default)]
    pub directory: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitRepoDto {
    pub name: String,
    pub path: String,
    pub has_git: bool,
    pub branch: String,
    pub detached: bool,
    pub staged: usize,
    pub modified: usize,
    pub untracked: usize,
    pub dirty: bool,
    pub ahead: usize,
    pub behind: usize,
    pub stash_count: usize,
    pub last_commit_epoch: i64,
    pub last_commit_hash: String,
    pub last_commit_subject: String,
    pub github_slug: Option<String>,
}

impl From<&RepoInfo> for GitRepoDto {
    fn from(r: &RepoInfo) -> Self {
        Self {
            name: r.name.clone(),
            path: r.path.to_string_lossy().into_owned(),
            has_git: r.has_git,
            branch: r.branch.clone(),
            detached: r.detached,
            staged: r.staged,
            modified: r.modified,
            untracked: r.untracked,
            dirty: r.is_dirty(),
            ahead: r.ahead,
            behind: r.behind,
            stash_count: r.stash_count,
            last_commit_epoch: r.last_commit_epoch,
            last_commit_hash: r.last_commit_hash.clone(),
            last_commit_subject: r.last_commit_subject.clone(),
            github_slug: r.github_slug.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitDto {
    pub roots: Vec<String>,
    pub repos: Vec<GitRepoDto>,
    pub dirty_count: usize,
    pub unpushed_count: usize,
    pub scanned_at_epoch: i64,
}

impl From<&GitSnapshot> for GitDto {
    fn from(s: &GitSnapshot) -> Self {
        Self {
            roots: s
                .roots
                .iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect(),
            repos: s.repos.iter().map(GitRepoDto::from).collect(),
            dirty_count: s.dirty_count(),
            unpushed_count: s.unpushed_count(),
            scanned_at_epoch: s.scanned_at_epoch,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommandDto {
    pub id: u64,
    pub name: String,
    pub display_name: String,
    pub command: String,
    pub directory: String,
    pub status: String,
    pub active: bool,
    pub can_stop: bool,
    pub pid: Option<u32>,
    pub uptime_secs: Option<u64>,
    pub last_error: Option<String>,
    pub tail_logs: Vec<String>,
}

impl From<&ManagedCommand> for CommandDto {
    fn from(c: &ManagedCommand) -> Self {
        let tail_start = c.logs.len().saturating_sub(20);
        Self {
            id: c.id,
            name: c.name.clone(),
            display_name: c.display_name().to_string(),
            command: c.command.clone(),
            directory: c.directory.clone(),
            status: c.status.label(),
            active: c.status.is_active(),
            can_stop: c.status.can_stop(),
            pid: c.pid,
            uptime_secs: c.uptime_secs(),
            last_error: c.last_error.clone(),
            tail_logs: c.logs.iter().skip(tail_start).cloned().collect(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ComposeDirDto {
    pub id: u64,
    pub directory: String,
    pub status: String,
    pub jobs_running: usize,
    pub tail_logs: Vec<String>,
}

impl From<&ComposeDir> for ComposeDirDto {
    fn from(d: &ComposeDir) -> Self {
        let tail_start = d.logs.len().saturating_sub(20);
        Self {
            id: d.id,
            directory: d.directory.clone(),
            status: d.status.label().to_string(),
            jobs_running: d.jobs_running,
            tail_logs: d.logs.iter().skip(tail_start).cloned().collect(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContainerDto {
    pub id: String,
    pub name: String,
    pub image: String,
    pub status: String,
    pub ports: String,
    pub project: String,
    pub working_dir: String,
    pub can_rebuild: bool,
}

impl From<&RunningContainer> for ContainerDto {
    fn from(c: &RunningContainer) -> Self {
        Self {
            id: c.id.clone(),
            name: c.name.clone(),
            image: c.image.clone(),
            status: c.status.clone(),
            ports: c.ports.clone(),
            project: c.project.clone(),
            working_dir: c.working_dir.clone(),
            can_rebuild: c.can_rebuild(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DockerDto {
    pub compose_dirs: Vec<ComposeDirDto>,
    pub containers: Vec<ContainerDto>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerCommandDto {
    pub id: u64,
    pub name: String,
    pub display_name: String,
    pub command: String,
}

impl From<&ServerCommand> for ServerCommandDto {
    fn from(c: &ServerCommand) -> Self {
        Self {
            id: c.id,
            name: c.name.clone(),
            display_name: c.display_name().to_string(),
            command: c.command.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemoteContainerDto {
    pub name: String,
    pub status: String,
    pub state: String,
}

impl From<&RemoteContainer> for RemoteContainerDto {
    fn from(c: &RemoteContainer) -> Self {
        let state = format!("{:?}", c.state()).to_ascii_lowercase();
        Self {
            name: c.name.clone(),
            status: c.status.clone(),
            state,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemoteStackDto {
    pub name: String,
    pub working_dir: String,
    pub summary: String,
    pub running_count: usize,
    pub has_error: bool,
    pub containers: Vec<RemoteContainerDto>,
}

impl From<&RemoteStack> for RemoteStackDto {
    fn from(s: &RemoteStack) -> Self {
        Self {
            name: s.name.clone(),
            working_dir: s.working_dir.clone(),
            summary: s.status_summary(),
            running_count: s.running_count(),
            has_error: s.has_error(),
            containers: s.containers.iter().map(RemoteContainerDto::from).collect(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerInspectionDto {
    pub stacks: Vec<RemoteStackDto>,
}

impl From<&ServerInspection> for ServerInspectionDto {
    fn from(i: &ServerInspection) -> Self {
        Self {
            stacks: i.stacks.iter().map(RemoteStackDto::from).collect(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerDto {
    pub id: u64,
    pub name: String,
    pub display_name: String,
    pub target: String,
    pub port: Option<u16>,
    pub commands: Vec<ServerCommandDto>,
    pub inspection: Option<ServerInspectionDto>,
}

impl ServerDto {
    pub fn from_server(s: &Server, inspections: &HashMap<u64, ServerInspectionDto>) -> Self {
        Self {
            id: s.id,
            name: s.name.clone(),
            display_name: s.display_name().to_string(),
            target: s.target.clone(),
            port: s.port,
            commands: s.commands.iter().map(ServerCommandDto::from).collect(),
            inspection: inspections.get(&s.id).cloned(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PanelSnapshotDto {
    pub protocol: u32,
    pub host: String,
    pub mode: PanelMode,
    pub generated_at: u64,
    pub usage: Option<UsageDto>,
    pub monitor: Option<MonitorDto>,
    pub system: Option<SystemStateDto>,
    pub tabs: Vec<TabDto>,
    pub agents: Vec<AgentDto>,
    pub approvals: Vec<ApprovalDto>,
    pub commands: Vec<CommandDto>,
    pub shortcuts: Vec<Shortcut>,
    pub docker: DockerDto,
    pub servers: Vec<ServerDto>,
    pub git: Option<GitDto>,
}

#[derive(Debug, Clone)]
pub enum PanelSseEvent {
    Monitor(MonitorDto),
    System(SystemStateDto),
    Tabs(Vec<TabDto>),
    Agents(Vec<AgentDto>),
    Usage(UsageDto),
    ApprovalRequested(ApprovalDto),
    ApprovalDismissed(String),
    Commands(Vec<CommandDto>),
    Shortcuts(Vec<Shortcut>),
    Docker(DockerDto),
    Servers(Vec<ServerDto>),
    Git(GitDto),
    Ping,
}

impl PanelSseEvent {
    pub fn event_name(&self) -> &'static str {
        match self {
            Self::Monitor(_) => "monitor",
            Self::System(_) => "system",
            Self::Tabs(_) => "tabs",
            Self::Agents(_) => "agents",
            Self::Usage(_) => "usage",
            Self::ApprovalRequested(_) => "approval_requested",
            Self::ApprovalDismissed(_) => "approval_dismissed",
            Self::Commands(_) => "commands",
            Self::Shortcuts(_) => "shortcuts",
            Self::Docker(_) => "docker",
            Self::Servers(_) => "servers",
            Self::Git(_) => "git",
            Self::Ping => "ping",
        }
    }

    pub fn to_sse_frame(&self) -> String {
        let data = match self {
            Self::Monitor(v) => serde_json::to_string(v).unwrap_or_else(|_| "{}".into()),
            Self::System(v) => serde_json::to_string(v).unwrap_or_else(|_| "{}".into()),
            Self::Tabs(v) => serde_json::to_string(v).unwrap_or_else(|_| "[]".into()),
            Self::Agents(v) => serde_json::to_string(v).unwrap_or_else(|_| "[]".into()),
            Self::Usage(v) => serde_json::to_string(v).unwrap_or_else(|_| "{}".into()),
            Self::ApprovalRequested(v) => serde_json::to_string(v).unwrap_or_else(|_| "{}".into()),
            Self::ApprovalDismissed(id) => serde_json::json!({ "id": id }).to_string(),
            Self::Commands(v) => serde_json::to_string(v).unwrap_or_else(|_| "[]".into()),
            Self::Shortcuts(v) => serde_json::to_string(v).unwrap_or_else(|_| "[]".into()),
            Self::Docker(v) => serde_json::to_string(v).unwrap_or_else(|_| "{}".into()),
            Self::Servers(v) => serde_json::to_string(v).unwrap_or_else(|_| "[]".into()),
            Self::Git(v) => serde_json::to_string(v).unwrap_or_else(|_| "{}".into()),
            Self::Ping => serde_json::json!({ "ts": unix_now() }).to_string(),
        };
        format!("event: {}\ndata: {data}\n\n", self.event_name())
    }
}

pub fn parse_time_range(raw: Option<&str>) -> TimeRange {
    match raw.unwrap_or("5h").to_ascii_lowercase().as_str() {
        "24h" | "today" | "1d" => TimeRange::Today,
        "7d" | "week" => TimeRange::Week,
        "30d" | "month" => TimeRange::Month,
        "all" => TimeRange::All,
        _ => TimeRange::FiveHours,
    }
}

/// Constant-time byte comparison to prevent timing leaks on bearer tokens.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Generates a 32-byte (64 hex chars) cryptographically random token from `/dev/urandom`.
pub fn generate_token() -> String {
    let mut bytes = [0u8; 32];
    let ok = std::fs::File::open("/dev/urandom")
        .and_then(|mut f| std::io::Read::read_exact(&mut f, &mut bytes))
        .is_ok();
    if !ok {
        // Fallback mixing timestamp + PID if `/dev/urandom` is unavailable.
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let pid = std::process::id() as u128;
        let mut state = nanos ^ (pid << 64) ^ 0x9e37_79b9_7f4a_7c15_u128;
        for chunk in bytes.chunks_mut(8) {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            chunk.copy_from_slice(&(state as u64).to_le_bytes());
        }
    }
    let mut out = String::with_capacity(64);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

/// Detects the machine's primary LAN IPv4 address without sending any packets.
pub fn detect_lan_ip() -> String {
    if let Ok(sock) = UdpSocket::bind("0.0.0.0:0")
        && sock.connect("1.1.1.1:80").is_ok()
        && let Ok(addr) = sock.local_addr()
    {
        return addr.ip().to_string();
    }
    "127.0.0.1".to_string()
}

/// Returns the local machine hostname.
pub fn detect_hostname() -> String {
    let mut buf = [0u8; 256];
    // SAFETY: `buf` is valid writable memory of length `buf.len()`.
    let rc = unsafe { libc::gethostname(buf.as_mut_ptr() as *mut libc::c_char, buf.len()) };
    if rc == 0 {
        let len = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        if let Ok(s) = std::str::from_utf8(&buf[..len]) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
    }
    std::env::var("HOSTNAME").unwrap_or_else(|_| "localhost".to_string())
}

pub fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}
