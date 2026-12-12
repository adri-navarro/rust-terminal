//! Application service (`ServerManager`) for the `servers` bounded context.

use super::domain::{Server, ServerCommand, ServerError};
use super::infra::TomlServerStore;
use super::ports::ServerRepository;
use std::collections::HashSet;
use std::path::PathBuf;

pub struct ServerManager {
    pub entries: Vec<Server>,
    next_server_id: u64,
    next_command_id: u64,
    repo: Box<dyn ServerRepository>,
    /// Set when the stored file existed but could not be loaded (for the UI to surface).
    pub load_error: Option<String>,
    /// The unreadable file must be copied aside before the first save overwrites it.
    backup_pending: bool,
}

impl ServerManager {
    pub fn default_path() -> PathBuf {
        TomlServerStore::default_path()
    }

    pub fn load() -> Self {
        Self::with_path(Self::default_path())
    }

    pub fn with_path(config_path: PathBuf) -> Self {
        Self::with_repo(Box::new(TomlServerStore::new(config_path)))
    }

    /// Dependency-injected constructor for pure unit tests and custom adapters.
    pub fn with_repo(repo: Box<dyn ServerRepository>) -> Self {
        let (mut entries, load_error) = match repo.load() {
            Ok(list) => (list, None),
            Err(err) => {
                tracing::warn!(error = %err, "Failed to load saved servers; starting empty");
                (Vec::new(), Some(err.to_string()))
            }
        };
        let mut next_server_id = entries
            .iter()
            .map(|s| s.id)
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        let mut next_command_id = entries
            .iter()
            .flat_map(|s| s.commands.iter().map(|c| c.id))
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        // Hand-edited files may repeat ids: keep the first, renumber later ones in memory.
        let mut seen_servers = HashSet::new();
        let mut seen_commands = HashSet::new();
        for server in &mut entries {
            if !seen_servers.insert(server.id) {
                server.id = next_server_id;
                next_server_id = next_server_id.saturating_add(1);
                seen_servers.insert(server.id);
            }
            for cmd in &mut server.commands {
                if !seen_commands.insert(cmd.id) {
                    cmd.id = next_command_id;
                    next_command_id = next_command_id.saturating_add(1);
                    seen_commands.insert(cmd.id);
                }
            }
        }
        Self {
            entries,
            next_server_id,
            next_command_id,
            repo,
            backup_pending: load_error.is_some(),
            load_error,
        }
    }

    pub fn save(&mut self) -> Result<(), ServerError> {
        if self.backup_pending {
            match self.repo.backup() {
                Ok(path) => {
                    tracing::warn!(backup = ?path, "Backed up unreadable servers file before overwriting");
                    self.backup_pending = false;
                }
                Err(err) => {
                    // Never overwrite a file we could not preserve.
                    tracing::warn!(error = %err, "Could not back up unreadable servers file; not saving");
                    return Err(err);
                }
            }
        }
        self.repo.save(&self.entries)?;
        self.load_error = None;
        Ok(())
    }

    pub fn find_by_id(&self, id: u64) -> Option<&Server> {
        self.entries.iter().find(|s| s.id == id)
    }

    fn server_mut(&mut self, id: u64) -> Result<&mut Server, ServerError> {
        self.entries
            .iter_mut()
            .find(|s| s.id == id)
            .ok_or(ServerError::NotFound(id))
    }

    /// Validates, stores and persists a new server; returns its id.
    pub fn add_server(
        &mut self,
        name: String,
        target: String,
        port: Option<u16>,
        identity_file: String,
        startup_command: String,
    ) -> Result<u64, ServerError> {
        let server = Server {
            id: self.next_server_id,
            name: name.trim().to_string(),
            target: target.trim().to_string(),
            port,
            identity_file: identity_file.trim().to_string(),
            startup_command: startup_command.trim().to_string(),
            commands: Vec::new(),
        };
        server.validate()?;
        self.next_server_id = self.next_server_id.saturating_add(1);
        let id = server.id;
        let snapshot = self.entries.clone();
        self.entries.push(server);
        self.persist(snapshot, "added server")?;
        Ok(id)
    }

    /// Replaces the editable fields of a server; its commands are kept.
    pub fn update_server(
        &mut self,
        id: u64,
        name: String,
        target: String,
        port: Option<u16>,
        identity_file: String,
        startup_command: String,
    ) -> Result<(), ServerError> {
        let snapshot = self.entries.clone();
        let server = self.server_mut(id)?;
        let updated = Server {
            id,
            name: name.trim().to_string(),
            target: target.trim().to_string(),
            port,
            identity_file: identity_file.trim().to_string(),
            startup_command: startup_command.trim().to_string(),
            commands: std::mem::take(&mut server.commands),
        };
        if let Err(err) = updated.validate() {
            server.commands = updated.commands;
            return Err(err);
        }
        *server = updated;
        self.persist(snapshot, "updated server")
    }

    pub fn delete_server(&mut self, id: u64) -> Result<(), ServerError> {
        let snapshot = self.entries.clone();
        self.entries.retain(|s| s.id != id);
        if self.entries.len() == snapshot.len() {
            return Err(ServerError::NotFound(id));
        }
        self.persist(snapshot, "removed server")
    }

    pub fn add_command(
        &mut self,
        server_id: u64,
        name: String,
        command: String,
    ) -> Result<u64, ServerError> {
        let cmd = ServerCommand {
            id: self.next_command_id,
            name: name.trim().to_string(),
            command: command.trim().to_string(),
        };
        cmd.validate()?;
        let id = cmd.id;
        let snapshot = self.entries.clone();
        self.server_mut(server_id)?.commands.push(cmd);
        self.next_command_id = self.next_command_id.saturating_add(1);
        self.persist(snapshot, "added server command")?;
        Ok(id)
    }

    pub fn update_command(
        &mut self,
        server_id: u64,
        command_id: u64,
        name: String,
        command: String,
    ) -> Result<(), ServerError> {
        let updated = ServerCommand {
            id: command_id,
            name: name.trim().to_string(),
            command: command.trim().to_string(),
        };
        updated.validate()?;
        let snapshot = self.entries.clone();
        let slot = self
            .server_mut(server_id)?
            .commands
            .iter_mut()
            .find(|c| c.id == command_id)
            .ok_or(ServerError::CommandNotFound(command_id))?;
        *slot = updated;
        self.persist(snapshot, "updated server command")
    }

    pub fn delete_command(&mut self, server_id: u64, command_id: u64) -> Result<(), ServerError> {
        let snapshot = self.entries.clone();
        let server = self.server_mut(server_id)?;
        let before = server.commands.len();
        server.commands.retain(|c| c.id != command_id);
        if server.commands.len() == before {
            return Err(ServerError::CommandNotFound(command_id));
        }
        self.persist(snapshot, "removed server command")
    }

    /// Saves; on failure restores `snapshot` so memory never diverges from disk, and
    /// returns the error for the caller (the form) to show.
    fn persist(&mut self, snapshot: Vec<Server>, what: &str) -> Result<(), ServerError> {
        match self.save() {
            Ok(()) => Ok(()),
            Err(err) => {
                tracing::warn!(error = %err, "Failed to persist {what}");
                self.entries = snapshot;
                Err(err)
            }
        }
    }
}
