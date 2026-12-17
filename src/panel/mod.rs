//! Bounded context: Local HTTP/1.1 + SSE Second Panel server for companion tablet clients.

pub mod daemon;
pub mod domain;
pub mod mdns;
pub mod ports;
pub mod qr;
pub mod server;
pub mod service;
pub mod system;

pub use daemon::{
    LAUNCHD_LABEL, SYSTEMD_UNIT_NAME, install_panel_service, render_launchd_plist,
    render_systemd_unit, uninstall_panel_service,
};
pub use domain::{
    AgentDto, AgentUsageDto, ApprovalDto, CommandDto, CommandInput, ComposeDirDto, ContainerDto,
    DiskDto, DockerDto, GitDto, GitRepoDto, HealthDto, MemoryDto, ModelUsageDto, MonitorDto,
    NowPlayingDto, PROTOCOL_VERSION, PairingPayload, PanelError, PanelMode, PanelSnapshotDto,
    PanelSseEvent, ProcessDto, RemoteContainerDto, RemoteStackDto, ServerCommandDto, ServerDto,
    ServerInspectionDto, Shortcut, ShortcutAction, ShortcutInput, SystemOp, SystemStateDto,
    TabDto, TokenStatsDto, UsageDto, WindowQuotaDto, constant_time_eq, detect_hostname,
    detect_lan_ip, encode_tab_key, generate_token, parse_time_range, slugify_shortcut_id,
};
pub use mdns::{MDNS_SERVICE_TYPE, MdnsAdvertiser};
pub use ports::{HeadlessBridge, PanelBridge, ShortcutStore, TomlShortcutStore};
pub use qr::QrMatrix;
pub use server::{PanelServerHandle, start_panel_server};
pub use service::PanelService;
