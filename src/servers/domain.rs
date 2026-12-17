//! Pure domain model for saved SSH servers.
//!
//! Contains zero I/O, process spawning, or UI dependencies.

use crate::commands::expand_directory_with_home;
use serde::{Deserialize, Serialize};
use std::path::Path;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ServerError {
    #[error("Target cannot be empty")]
    EmptyTarget,
    #[error("Target cannot contain whitespace")]
    TargetHasWhitespace,
    #[error("Target cannot start with '-'")]
    TargetStartsWithDash,
    #[error("Port must be between 1 and 65535")]
    InvalidPort,
    #[error("Command cannot be empty")]
    EmptyCommand,
    #[error("Server not found (id={0})")]
    NotFound(u64),
    #[error("Server command not found (id={0})")]
    CommandNotFound(u64),
    #[error("Server storage error: {0}")]
    Storage(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerCommand {
    pub id: u64,
    #[serde(default)]
    pub name: String,
    pub command: String,
}

impl ServerCommand {
    /// Label shown in the UI: the trimmed name if set, otherwise the command.
    pub fn display_name(&self) -> &str {
        let name = self.name.trim();
        if name.is_empty() { &self.command } else { name }
    }

    pub fn validate(&self) -> Result<(), ServerError> {
        if self.command.trim().is_empty() {
            return Err(ServerError::EmptyCommand);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Server {
    pub id: u64,
    #[serde(default)]
    pub name: String,
    /// `user@host` or `host`.
    pub target: String,
    #[serde(default)]
    pub port: Option<u16>,
    #[serde(default)]
    pub identity_file: String,
    #[serde(default)]
    pub startup_command: String,
    #[serde(default)]
    pub commands: Vec<ServerCommand>,
}

impl Server {
    /// Label shown in the UI: the trimmed name if set, otherwise the target.
    pub fn display_name(&self) -> &str {
        let name = self.name.trim();
        if name.is_empty() { &self.target } else { name }
    }

    pub fn validate(&self) -> Result<(), ServerError> {
        if self.target.is_empty() {
            return Err(ServerError::EmptyTarget);
        }
        if self.target.chars().any(char::is_whitespace) {
            return Err(ServerError::TargetHasWhitespace);
        }
        if self.target.starts_with('-') {
            return Err(ServerError::TargetStartsWithDash);
        }
        if self.port == Some(0) {
            return Err(ServerError::InvalidPort);
        }
        Ok(())
    }
}

/// Builds the `ssh` argv for a server. `remote_cmd` is the clicked saved command;
/// the startup command (if any) runs before it, on its own line. With a remote
/// command the session is forced to a TTY and ends in an interactive login shell so
/// it stays open. `--` always precedes the target so a hand-edited target such as
/// `-oProxyCommand=...` can never be parsed as an ssh option. `home` expands `~` in
/// the identity path.
pub fn ssh_argv(server: &Server, remote_cmd: Option<&str>, home: Option<&Path>) -> Vec<String> {
    let mut argv = vec!["ssh".to_string()];
    if let Some(port) = server.port {
        argv.push("-p".to_string());
        argv.push(port.to_string());
    }
    let identity = server.identity_file.trim();
    if !identity.is_empty() {
        argv.push("-i".to_string());
        let expanded = expand_directory_with_home(identity, home);
        argv.push(expanded.to_string_lossy().into_owned());
    }

    let startup = server.startup_command.trim();
    let clicked = remote_cmd.map(str::trim).filter(|c| !c.is_empty());
    let remote = match (startup.is_empty(), clicked) {
        (true, None) => None,
        (false, None) => Some(startup.to_string()),
        (true, Some(cmd)) => Some(cmd.to_string()),
        (false, Some(cmd)) => Some(format!("{startup}\n{cmd}")),
    };

    if remote.is_some() {
        argv.push("-t".to_string());
    }
    argv.push("--".to_string());
    argv.push(server.target.clone());
    if let Some(remote) = remote {
        argv.push(format!("{remote}\nexec \"${{SHELL:-/bin/sh}}\" -l"));
    }
    argv
}

/// Safely single-quotes a string for POSIX `sh`.
pub fn shell_single_quote(s: &str) -> String {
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

/// Builds a non-interactive `ssh` argv for running a background inspection or file command.
/// Uses `BatchMode=yes` and `ConnectTimeout=10` so background tasks never block on prompts.
pub fn ssh_exec_argv(server: &Server, remote_script: &str, home: Option<&Path>) -> Vec<String> {
    let mut argv = vec![
        "ssh".to_string(),
        "-o".to_string(),
        "BatchMode=yes".to_string(),
        "-o".to_string(),
        "ConnectTimeout=10".to_string(),
    ];
    if let Some(port) = server.port {
        argv.push("-p".to_string());
        argv.push(port.to_string());
    }
    let identity = server.identity_file.trim();
    if !identity.is_empty() {
        argv.push("-i".to_string());
        let expanded = expand_directory_with_home(identity, home);
        argv.push(expanded.to_string_lossy().into_owned());
    }
    argv.push("--".to_string());
    argv.push(server.target.clone());
    argv.push(remote_script.to_string());
    argv
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContainerState {
    Healthy,
    Running,
    ExitedOk,
    ExitedError,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteContainer {
    pub name: String,
    pub status: String,
    pub project: String,
    pub working_dir: String,
}

impl RemoteContainer {
    pub fn state(&self) -> ContainerState {
        let lower = self.status.to_ascii_lowercase();
        if lower.starts_with("up ") || lower == "up" {
            if lower.contains("(unhealthy)") {
                ContainerState::ExitedError
            } else if lower.contains("(healthy)") {
                ContainerState::Healthy
            } else {
                ContainerState::Running
            }
        } else if lower.starts_with("exited (0)") {
            ContainerState::ExitedOk
        } else if lower.starts_with("exited") || lower.starts_with("restarting") || lower.starts_with("dead") {
            ContainerState::ExitedError
        } else {
            ContainerState::Other
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteStack {
    pub name: String,
    pub working_dir: String,
    pub config_files: Vec<String>,
    pub containers: Vec<RemoteContainer>,
    pub env_files: Vec<String>,
}

impl RemoteStack {
    pub fn running_count(&self) -> usize {
        self.containers
            .iter()
            .filter(|c| matches!(c.state(), ContainerState::Healthy | ContainerState::Running))
            .count()
    }

    pub fn exited_ok_count(&self) -> usize {
        self.containers
            .iter()
            .filter(|c| c.state() == ContainerState::ExitedOk)
            .count()
    }

    pub fn has_error(&self) -> bool {
        self.containers
            .iter()
            .any(|c| c.state() == ContainerState::ExitedError)
    }

    pub fn status_summary(&self) -> String {
        let up = self.running_count();
        let ok_exit = self.exited_ok_count();
        let total = self.containers.len();
        let err = self
            .containers
            .iter()
            .filter(|c| c.state() == ContainerState::ExitedError)
            .count();
        if err > 0 {
            format!("{up} up · {err} err")
        } else if ok_exit > 0 {
            format!("{up} up · {ok_exit} done")
        } else if total == 0 {
            "stopped".to_string()
        } else {
            format!("{up}/{total} up")
        }
    }

    fn compose_prefix(&self) -> String {
        let mut cmd = String::new();
        if !self.working_dir.is_empty() {
            cmd.push_str("cd ");
            cmd.push_str(&shell_single_quote(&self.working_dir));
            cmd.push_str(" && ");
        }
        cmd.push_str("docker compose");
        for f in &self.config_files {
            if !f.is_empty() {
                cmd.push_str(" -f ");
                cmd.push_str(&shell_single_quote(f));
            }
        }
        cmd
    }

    pub fn compose_up_cmd(&self) -> String {
        format!("{} up -d", self.compose_prefix())
    }

    pub fn compose_restart_cmd(&self) -> String {
        format!("{} restart", self.compose_prefix())
    }

    pub fn compose_down_cmd(&self) -> String {
        format!("{} down", self.compose_prefix())
    }

    pub fn compose_logs_cmd(&self) -> String {
        format!("{} logs -f --tail=100", self.compose_prefix())
    }

    pub fn compose_logs_tail_cmd(&self, tail: usize) -> String {
        format!(
            "{} logs --no-color --tail={}",
            self.compose_prefix(),
            tail.clamp(1, 200)
        )
    }

    pub fn shell_cmd(&self) -> String {
        if self.working_dir.is_empty() {
            String::new()
        } else {
            format!("cd {}", shell_single_quote(&self.working_dir))
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ServerInspection {
    pub stacks: Vec<RemoteStack>,
}

/// True for `.env`, `.env.production`, `.env.local`, etc.; false for templates and backups.
pub fn is_editable_env_filename(name: &str) -> bool {
    if !name.starts_with(".env") {
        return false;
    }
    let lower = name.to_ascii_lowercase();
    const IGNORED_SUFFIXES: &[&str] = &[
        ".example",
        ".sample",
        ".template",
        ".dist",
        ".bak",
        ".swp",
        ".tmp",
    ];
    if IGNORED_SUFFIXES.iter().any(|s| lower.ends_with(s)) {
        return false;
    }
    if lower.contains(".tmp.") || lower.contains(".bak-") {
        return false;
    }
    true
}

/// Basename of a remote path (POSIX `/`-separated).
pub fn remote_file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// Parses the delimited stdout returned by the single-connection VPS inspection script.
pub fn parse_inspection_output(stdout: &str) -> ServerInspection {
    use std::collections::BTreeMap;

    let mut section = "";
    let mut stacks_map: BTreeMap<String, RemoteStack> = BTreeMap::new();
    let mut dir_to_projects: BTreeMap<String, Vec<String>> = BTreeMap::new();

    for raw in stdout.lines() {
        let line = raw.trim_end_matches('\r');
        match line {
            "===PS===" => {
                section = "ps";
                continue;
            }
            "===ENVS===" => {
                section = "envs";
                continue;
            }
            _ => {}
        }
        if line.trim().is_empty() {
            continue;
        }
        match section {
            "ps" => {
                let parts: Vec<&str> = line.split('\t').collect();
                if parts.len() < 4 {
                    continue;
                }
                let cname = parts[0].trim();
                let status = parts[1].trim();
                let project = parts[2].trim();
                let working_dir = parts[3].trim();
                let config_raw = parts.get(4).map(|s| s.trim()).unwrap_or("");
                if project.is_empty() {
                    continue;
                }
                let entry = stacks_map.entry(project.to_string()).or_insert_with(|| {
                    let config_files: Vec<String> = config_raw
                        .split(',')
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(String::from)
                        .collect();
                    RemoteStack {
                        name: project.to_string(),
                        working_dir: working_dir.to_string(),
                        config_files,
                        containers: Vec::new(),
                        env_files: Vec::new(),
                    }
                });
                if entry.working_dir.is_empty() && !working_dir.is_empty() {
                    entry.working_dir = working_dir.to_string();
                }
                if entry.config_files.is_empty() && !config_raw.is_empty() {
                    entry.config_files = config_raw
                        .split(',')
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(String::from)
                        .collect();
                }
                entry.containers.push(RemoteContainer {
                    name: cname.to_string(),
                    status: status.to_string(),
                    project: project.to_string(),
                    working_dir: working_dir.to_string(),
                });
                if !working_dir.is_empty() {
                    let list = dir_to_projects.entry(working_dir.to_string()).or_default();
                    if !list.iter().any(|p| p == project) {
                        list.push(project.to_string());
                    }
                }
            }
            "envs" => {
                let path = line.trim();
                let fname = remote_file_name(path);
                if !is_editable_env_filename(fname) {
                    continue;
                }
                let parent = match path.rfind('/') {
                    Some(idx) if idx > 0 => &path[..idx],
                    _ => "",
                };
                if let Some(projects) = dir_to_projects.get(parent) {
                    for proj in projects {
                        if let Some(stack) = stacks_map.get_mut(proj) {
                            if !stack.env_files.iter().any(|p| p == path) {
                                stack.env_files.push(path.to_string());
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }

    let mut stacks: Vec<RemoteStack> = stacks_map.into_values().collect();
    for s in &mut stacks {
        s.containers.sort_by(|a, b| a.name.cmp(&b.name));
        s.env_files.sort();
    }
    ServerInspection { stacks }
}

#[cfg(test)]
mod inspection_tests {
    use super::*;

    #[test]
    fn editable_env_filename_filters_examples_and_backups() {
        assert!(is_editable_env_filename(".env"));
        assert!(is_editable_env_filename(".env.production"));
        assert!(is_editable_env_filename(".env.local"));
        assert!(!is_editable_env_filename(".env.example"));
        assert!(!is_editable_env_filename(".env.production.example"));
        assert!(!is_editable_env_filename(".env.bak"));
        assert!(!is_editable_env_filename(".env.tmp.abc123"));
        assert!(!is_editable_env_filename("compose.yaml"));
    }

    #[test]
    fn parses_vps_inspection_with_multiple_compose_files_and_env_production() {
        let stdout = "\
===PS===
mangaka-sharingan-api-1\tUp 20 minutes (healthy)\tmangaka-sharingan\t/home/adri/mangaka-sharingan-backend\t/home/adri/mangaka-sharingan-backend/compose.prod.yaml
mangaka-sharingan-migrate-1\tExited (0) 9 hours ago\tmangaka-sharingan\t/home/adri/mangaka-sharingan-backend\t/home/adri/mangaka-sharingan-backend/compose.prod.yaml
pollwalker\tUp 10 days (healthy)\tpoll-walker\t/home/adri/poll-walker\t/home/adri/poll-walker/docker-compose.yml
action-gateway-1\tUp 2 weeks\taction-gateway\t/home/adri/action-gateway\t/home/adri/action-gateway/compose.yml,/home/adri/action-gateway/compose.prod.yml
===ENVS===
/home/adri/mangaka-sharingan-backend/.env.production
/home/adri/mangaka-sharingan-backend/.env.production.example
/home/adri/poll-walker/.env
/home/adri/poll-walker/.env.example
";
        let insp = parse_inspection_output(stdout);
        assert_eq!(insp.stacks.len(), 3);

        let ag = &insp.stacks[0];
        assert_eq!(ag.name, "action-gateway");
        assert_eq!(ag.config_files.len(), 2);
        assert!(ag.compose_up_cmd().contains("-f '/home/adri/action-gateway/compose.yml' -f '/home/adri/action-gateway/compose.prod.yml' up -d"));

        let ms = &insp.stacks[1];
        assert_eq!(ms.name, "mangaka-sharingan");
        assert_eq!(ms.running_count(), 1);
        assert_eq!(ms.exited_ok_count(), 1);
        assert!(!ms.has_error());
        assert_eq!(ms.status_summary(), "1 up · 1 done");
        assert_eq!(ms.env_files, vec!["/home/adri/mangaka-sharingan-backend/.env.production"]);

        let pw = &insp.stacks[2];
        assert_eq!(pw.name, "poll-walker");
        assert_eq!(pw.env_files, vec!["/home/adri/poll-walker/.env"]);
    }

    #[test]
    fn shell_single_quote_escapes_embedded_quotes() {
        assert_eq!(shell_single_quote("/home/adri/my'dir"), "'/home/adri/my'\\''dir'");
    }
}
