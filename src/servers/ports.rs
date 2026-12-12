//! Hexagonal ports (traits) for the `servers` bounded context.

use std::path::PathBuf;

use super::domain::{Server, ServerError};

/// Persistence boundary for saved servers.
pub trait ServerRepository: Send + Sync {
    fn load(&self) -> Result<Vec<Server>, ServerError>;
    fn save(&self, servers: &[Server]) -> Result<(), ServerError>;
    /// Copies the stored file aside (never overwriting an earlier backup) so a
    /// subsequent `save` cannot destroy it. Returns the backup path, if one was made.
    fn backup(&self) -> Result<Option<PathBuf>, ServerError> {
        Ok(None)
    }
}
