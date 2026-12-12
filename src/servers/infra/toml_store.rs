//! TOML persistence adapter for `ServerRepository`.

use super::super::domain::{Server, ServerError};
use super::super::ports::ServerRepository;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Default, Serialize, Deserialize)]
struct ServersFile {
    #[serde(default)]
    servers: Vec<Server>,
}

pub struct TomlServerStore {
    path: PathBuf,
}

impl TomlServerStore {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn default_path() -> PathBuf {
        dirs::config_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("itsadri-terminal")
            .join("servers.toml")
    }
}

impl ServerRepository for TomlServerStore {
    fn load(&self) -> Result<Vec<Server>, ServerError> {
        if !self.path.exists() {
            return Ok(Vec::new());
        }
        let content = fs::read_to_string(&self.path)
            .map_err(|e| ServerError::Storage(format!("read {}: {e}", self.path.display())))?;
        let parsed = toml::from_str::<ServersFile>(&content)
            .map_err(|e| ServerError::Storage(format!("parse {}: {e}", self.path.display())))?;
        Ok(parsed.servers)
    }

    fn backup(&self) -> Result<Option<PathBuf>, ServerError> {
        if !self.path.exists() {
            return Ok(None);
        }
        let name = self.path.file_name().unwrap_or_default().to_string_lossy();
        let mut target = self.path.with_file_name(format!("{name}.bak"));
        let mut n = 0u32;
        while target.exists() {
            n += 1;
            target = self.path.with_file_name(format!("{name}.bak.{n}"));
        }
        fs::copy(&self.path, &target)
            .map_err(|e| ServerError::Storage(format!("backup {}: {e}", self.path.display())))?;
        Ok(Some(target))
    }

    fn save(&self, servers: &[Server]) -> Result<(), ServerError> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| ServerError::Storage(format!("mkdir {}: {e}", parent.display())))?;
        }
        let file = ServersFile {
            servers: servers.to_vec(),
        };
        let header = "# itsadri-terminal SSH servers\n# Managed via the Servers tab.\n\n";
        let body = toml::to_string_pretty(&file)
            .map_err(|e| ServerError::Storage(format!("serialize servers: {e}")))?;
        fs::write(&self.path, format!("{header}{body}"))
            .map_err(|e| ServerError::Storage(format!("write {}: {e}", self.path.display())))
    }
}
