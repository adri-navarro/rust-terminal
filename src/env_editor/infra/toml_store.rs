//! TOML persistence adapter for `EnvFileRepository`.

use super::super::domain::{EnvEditorError, EnvFileEntry};
use super::super::ports::EnvFileRepository;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Default, Serialize, Deserialize)]
struct EnvFilesToml {
    #[serde(default)]
    files: Vec<EnvFileEntry>,
}

pub struct TomlEnvFileStore {
    path: PathBuf,
}

impl TomlEnvFileStore {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn default_path() -> PathBuf {
        dirs::config_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("itsadri-terminal")
            .join("env_files.toml")
    }
}

impl EnvFileRepository for TomlEnvFileStore {
    fn load(&self) -> Result<Vec<EnvFileEntry>, EnvEditorError> {
        if !self.path.exists() {
            return Ok(Vec::new());
        }
        let content = fs::read_to_string(&self.path)
            .map_err(|e| EnvEditorError::Storage(format!("read {}: {e}", self.path.display())))?;
        let parsed = toml::from_str::<EnvFilesToml>(&content)
            .map_err(|e| EnvEditorError::Storage(format!("parse {}: {e}", self.path.display())))?;
        Ok(parsed.files)
    }

    fn backup(&self) -> Result<Option<PathBuf>, EnvEditorError> {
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
            .map_err(|e| EnvEditorError::Storage(format!("backup {}: {e}", self.path.display())))?;
        Ok(Some(target))
    }

    fn save(&self, entries: &[EnvFileEntry]) -> Result<(), EnvEditorError> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| EnvEditorError::Storage(format!("mkdir {}: {e}", parent.display())))?;
        }
        let file = EnvFilesToml {
            files: entries.to_vec(),
        };
        let header = "# itsadri-terminal .env files\n# Managed via the Env Editor tab.\n\n";
        let body = toml::to_string_pretty(&file)
            .map_err(|e| EnvEditorError::Storage(format!("serialize env files: {e}")))?;
        fs::write(&self.path, format!("{header}{body}"))
            .map_err(|e| EnvEditorError::Storage(format!("write {}: {e}", self.path.display())))
    }
}
