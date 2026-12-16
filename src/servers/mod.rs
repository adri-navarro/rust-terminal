//! Bounded context: Saved SSH servers, their saved commands, and remote VPS inspection / `.env` I/O.

pub mod domain;
pub mod infra;
pub mod ports;
pub mod service;

pub use domain::{
    ContainerState, RemoteContainer, RemoteStack, Server, ServerCommand, ServerError,
    ServerInspection, is_editable_env_filename, parse_inspection_output, remote_file_name,
    shell_single_quote, ssh_argv, ssh_exec_argv,
};
pub use infra::{TomlServerStore, inspect_server, read_remote_env, write_remote_env};
pub use ports::ServerRepository;
pub use service::ServerManager;
