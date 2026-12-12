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
