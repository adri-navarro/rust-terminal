//! Bounded context: Live AI agent detection and status tracking (in-terminal tabs + external processes).

pub mod approvals;
pub mod domain;
pub mod scanner;

pub use approvals::{
    ApprovalDecision, ApprovalEvent, ApprovalServer, PendingApproval, match_approval_to_agent,
};
pub use domain::{
    AgentEntry, AgentFilter, AgentSource, AgentStatus, TabProbeInput, detect_external_status,
    detect_tab_status, identify_agent_kind, shorten_cwd,
};
pub use scanner::{scan_agents, stop_agent_pid};
