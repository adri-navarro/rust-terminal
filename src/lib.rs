pub mod agents;
pub mod commands;
pub mod config;
pub mod docker;
pub mod env_editor;
pub mod git;
pub mod history;
pub mod markdown;
pub mod monitor;
pub mod panel;
pub mod servers;
pub mod shell;
pub mod telemetry;
pub mod terminal;
pub mod ui;
pub mod usage;

pub use shell::completer;

#[cfg(test)]
mod tests;
