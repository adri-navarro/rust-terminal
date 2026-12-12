//! Bounded context: Saved `.env` files list and lossless `.env` document editor.

pub mod domain;
pub mod infra;
pub mod ports;
pub mod service;

pub use domain::{
    EnvDocument, EnvEditorError, EnvFileEntry, EnvLine, EnvVar, QuoteStyle,
};
pub use infra::TomlEnvFileStore;
pub use ports::EnvFileRepository;
pub use service::EnvFileManager;
