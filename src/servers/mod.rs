//! Bounded context: Saved SSH servers and their saved commands.

pub mod domain;
pub mod infra;
pub mod ports;
pub mod service;

pub use domain::{Server, ServerCommand, ServerError, ssh_argv};
pub use infra::TomlServerStore;
pub use ports::ServerRepository;
pub use service::ServerManager;
