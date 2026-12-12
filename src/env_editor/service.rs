//! Application service for managing saved `.env` file entries and reading/writing `.env` files.

use super::domain::{EnvDocument, EnvEditorError, EnvFileEntry};
use super::infra::TomlEnvFileStore;
use super::ports::EnvFileRepository;
use crate::commands::expand_directory;
use std::fs;
use std::path::PathBuf;

pub struct EnvFileManager {
    pub entries: Vec<EnvFileEntry>,
    pub load_error: Option<String>,
    repo: Box<dyn EnvFileRepository>,
    next_id: u64,
}

impl EnvFileManager {
    pub fn load() -> Self {
        Self::with_repo(Box::new(TomlEnvFileStore::new(TomlEnvFileStore::default_path())))
    }

    pub fn with_repo(repo: Box<dyn EnvFileRepository>) -> Self {
        let (entries, load_error) = match repo.load() {
            Ok(list) => (list, None),
            Err(err) => {
                tracing::warn!("env_files load failed: {err}");
                (Vec::new(), Some(err.to_string()))
            }
        };
        let next_id = entries.iter().map(|e| e.id).max().unwrap_or(0) + 1;
        Self {
            entries,
            load_error,
            repo,
            next_id,
        }
    }

    pub fn get(&self, id: u64) -> Option<&EnvFileEntry> {
        self.entries.iter().find(|e| e.id == id)
    }

    pub fn add(&mut self, name: String, path: String) -> Result<u64, EnvEditorError> {
        let entry = EnvFileEntry {
            id: self.next_id,
            name: name.trim().to_string(),
            path: path.trim().to_string(),
        };
        entry.validate()?;
        let id = entry.id;
        let mut next = self.entries.clone();
        next.push(entry);
        self.persist(&next)?;
        self.next_id += 1;
        self.entries = next;
        Ok(id)
    }

    pub fn update(&mut self, id: u64, name: String, path: String) -> Result<(), EnvEditorError> {
        let pos = self
            .entries
            .iter()
            .position(|e| e.id == id)
            .ok_or(EnvEditorError::NotFound(id))?;
        let updated = EnvFileEntry {
            id,
            name: name.trim().to_string(),
            path: path.trim().to_string(),
        };
        updated.validate()?;
        let mut next = self.entries.clone();
        next[pos] = updated;
        self.persist(&next)?;
        self.entries = next;
        Ok(())
    }

    pub fn remove(&mut self, id: u64) -> Result<(), EnvEditorError> {
        let pos = self
            .entries
            .iter()
            .position(|e| e.id == id)
            .ok_or(EnvEditorError::NotFound(id))?;
        let mut next = self.entries.clone();
        next.remove(pos);
        self.persist(&next)?;
        self.entries = next;
        Ok(())
    }

    /// Resolves `~` in an entry's path.
    pub fn resolve_path(raw: &str) -> PathBuf {
        expand_directory(raw.trim())
    }

    /// Reads and parses a `.env` file. Returns `(document, existed)`.
    /// If the file does not exist yet, returns `(EnvDocument::empty(), false)`.
    pub fn read_document(raw_path: &str) -> Result<(EnvDocument, bool), EnvEditorError> {
        let path = Self::resolve_path(raw_path);
        if !path.exists() {
            return Ok((EnvDocument::empty(), false));
        }
        let content = fs::read_to_string(&path)
            .map_err(|e| EnvEditorError::Io(format!("read {}: {e}", path.display())))?;
        Ok((EnvDocument::parse(&content), true))
    }

    /// Serializes and writes a `.env` document to disk, creating parent directories if needed.
    pub fn write_document(raw_path: &str, doc: &EnvDocument) -> Result<(), EnvEditorError> {
        let path = Self::resolve_path(raw_path);
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)
                    .map_err(|e| EnvEditorError::Io(format!("mkdir {}: {e}", parent.display())))?;
            }
        }
        let content = doc.serialize();
        fs::write(&path, content)
            .map_err(|e| EnvEditorError::Io(format!("write {}: {e}", path.display())))
    }

    fn persist(&mut self, next: &[EnvFileEntry]) -> Result<(), EnvEditorError> {
        if self.load_error.is_some() {
            let _ = self.repo.backup();
        }
        self.repo.save(next)?;
        self.load_error = None;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("itsadri-env-test-{tag}-{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn manager_crud_and_env_file_roundtrip() {
        let dir = temp_dir("crud");
        let store_path = dir.join("env_files.toml");
        let env_path = dir.join(".env");

        let mut mgr = EnvFileManager::with_repo(Box::new(TomlEnvFileStore::new(store_path.clone())));
        assert!(mgr.entries.is_empty());

        let id = mgr
            .add("My App".to_string(), env_path.to_string_lossy().into_owned())
            .unwrap();
        assert_eq!(mgr.entries.len(), 1);

        // Reading non-existent file returns empty doc with existed=false
        let (mut doc, existed) = EnvFileManager::read_document(&mgr.entries[0].path).unwrap();
        assert!(!existed);
        assert_eq!(doc.var_count(), 0);

        // Add vars and write
        doc.push_var("NODE_ENV".to_string(), "development".to_string());
        doc.push_var("TOKEN".to_string(), "abc 123".to_string());
        EnvFileManager::write_document(&mgr.entries[0].path, &doc).unwrap();

        // Reload from disk
        let (reloaded, existed2) = EnvFileManager::read_document(&mgr.entries[0].path).unwrap();
        assert!(existed2);
        assert_eq!(reloaded.var_count(), 2);
        assert_eq!(reloaded.var_at(0).unwrap().key, "NODE_ENV");
        assert_eq!(reloaded.var_at(1).unwrap().value, "abc 123");

        // Update and remove entry in TOML store
        mgr.update(id, "Renamed".to_string(), env_path.to_string_lossy().into_owned())
            .unwrap();
        let reloaded_mgr = EnvFileManager::with_repo(Box::new(TomlEnvFileStore::new(store_path)));
        assert_eq!(reloaded_mgr.entries[0].name, "Renamed");

        mgr.remove(id).unwrap();
        assert!(mgr.entries.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }
}
