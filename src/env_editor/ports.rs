//! Port trait for persisting the list of saved `.env` files.

use super::domain::{EnvEditorError, EnvFileEntry};
use std::path::PathBuf;

pub trait EnvFileRepository {
    fn load(&self) -> Result<Vec<EnvFileEntry>, EnvEditorError>;
    fn save(&self, entries: &[EnvFileEntry]) -> Result<(), EnvEditorError>;
    /// Copies an unreadable file aside so a subsequent save cannot silently lose it.
    fn backup(&self) -> Result<Option<PathBuf>, EnvEditorError>;
}
