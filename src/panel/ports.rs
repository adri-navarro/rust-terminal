//! Ports (traits) and storage adapters for the `panel` bounded context.

use super::domain::{PanelError, PanelMode, Shortcut, TabDto};
use crate::agents::{ApprovalDecision, PendingApproval, TabProbeInput};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

/// Bridge between `PanelService` and the host runtime (GUI window vs headless daemon).
pub trait PanelBridge: Send + Sync {
    fn mode(&self) -> PanelMode;

    fn tab_probes(&self) -> Vec<TabProbeInput> {
        Vec::new()
    }

    fn pending_approvals(&self) -> Vec<PendingApproval> {
        Vec::new()
    }

    fn resolve_approval(&self, _id: &str, _decision: ApprovalDecision) -> Result<(), String> {
        Err("Live agent approvals require GUI mode".to_string())
    }

    fn run_in_terminal(&self, _command: &str, _directory: Option<&str>) -> Result<(), String> {
        Err("Running commands inside a terminal tab requires GUI mode".to_string())
    }

    fn tabs(&self) -> Vec<TabDto> {
        Vec::new()
    }

    fn focus_tab(&self, _index: usize) -> Result<(), String> {
        Err("Focusing terminal tabs requires GUI mode".to_string())
    }

    fn send_tab_input(&self, _index: usize, _bytes: Vec<u8>) -> Result<(), String> {
        Err("Sending input to terminal tabs requires GUI mode".to_string())
    }
}

/// Default bridge used by `--panel-server` headless mode.
pub struct HeadlessBridge;

impl PanelBridge for HeadlessBridge {
    fn mode(&self) -> PanelMode {
        PanelMode::Headless
    }
}

pub trait ShortcutStore: Send + Sync {
    fn load(&self) -> Result<Vec<Shortcut>, PanelError>;
    fn save(&self, shortcuts: &[Shortcut]) -> Result<(), PanelError>;
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct ShortcutsFile {
    #[serde(default)]
    shortcuts: Vec<Shortcut>,
}

pub struct TomlShortcutStore {
    path: PathBuf,
}

impl TomlShortcutStore {
    pub fn default_path() -> PathBuf {
        dirs::config_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("itsadri-terminal")
            .join("panel_shortcuts.toml")
    }

    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn path(&self) -> &PathBuf {
        &self.path
    }
}

impl ShortcutStore for TomlShortcutStore {
    fn load(&self) -> Result<Vec<Shortcut>, PanelError> {
        if !self.path.exists() {
            return Ok(Vec::new());
        }
        let raw = fs::read_to_string(&self.path)
            .map_err(|e| PanelError::Internal(format!("Failed to read shortcuts: {e}")))?;
        let parsed: ShortcutsFile = toml::from_str(&raw)
            .map_err(|e| PanelError::Internal(format!("Failed to parse shortcuts: {e}")))?;
        Ok(parsed.shortcuts)
    }

    fn save(&self, shortcuts: &[Shortcut]) -> Result<(), PanelError> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| PanelError::Internal(format!("Failed to create config dir: {e}")))?;
        }
        let file = ShortcutsFile {
            shortcuts: shortcuts.to_vec(),
        };
        let toml_str = toml::to_string_pretty(&file)
            .map_err(|e| PanelError::Internal(format!("Failed to serialize shortcuts: {e}")))?;
        fs::write(&self.path, toml_str)
            .map_err(|e| PanelError::Internal(format!("Failed to write shortcuts: {e}")))?;
        Ok(())
    }
}
