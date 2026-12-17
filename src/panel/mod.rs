//! Bounded context: Local HTTP/1.1 + SSE Second Panel server for companion tablet clients.

pub mod domain;
pub mod ports;
pub mod server;
pub mod service;

pub use domain::{
    AgentDto, AgentUsageDto, ApprovalDto, CommandDto, ComposeDirDto, ContainerDto, DiskDto,
    DockerDto, HealthDto, MemoryDto, ModelUsageDto, MonitorDto, PROTOCOL_VERSION, PairingPayload,
    PanelError, PanelMode, PanelSnapshotDto, PanelSseEvent, ProcessDto, RemoteContainerDto,
    RemoteStackDto, ServerCommandDto, ServerDto, ServerInspectionDto, Shortcut, ShortcutAction,
    TokenStatsDto, UsageDto, WindowQuotaDto, constant_time_eq, detect_hostname, detect_lan_ip,
    generate_token, parse_time_range,
};
pub use ports::{HeadlessBridge, PanelBridge, ShortcutStore, TomlShortcutStore};
pub use server::{PanelServerHandle, start_panel_server};
pub use service::PanelService;
