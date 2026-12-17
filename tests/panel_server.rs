use itsadri_terminal::agents::{ApprovalDecision, PendingApproval};
use itsadri_terminal::commands::{CommandManager, SavedCommand};
use itsadri_terminal::commands::ports::{CommandRepository, ProcessRunner};
use itsadri_terminal::docker::{DockerError, DockerManager, DockerProjectStore, SavedComposeDir};
use itsadri_terminal::monitor::{MemoryInfo, ProcessInfo, RawSystemSample, SystemMonitor, SystemProbe};
use itsadri_terminal::panel::{
    PanelBridge, PanelError, PanelMode, PanelService, QrMatrix, Shortcut, ShortcutAction,
    ShortcutStore, SystemOp, TabDto, TomlShortcutStore, constant_time_eq, encode_tab_key,
    generate_token, start_panel_server,
};
use itsadri_terminal::servers::{Server, ServerError, ServerManager, ServerRepository};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

struct FakeProbe;
impl SystemProbe for FakeProbe {
    fn sample_raw(&mut self, _dt_secs: f64) -> RawSystemSample {
        RawSystemSample {
            cpu_total_pct: 37.5,
            cpu_cores_pct: vec![30.0, 45.0],
            load_avg: (1.2, 0.9, 0.7),
            uptime_secs: 4200,
            memory: MemoryInfo {
                total_bytes: 16 * 1024 * 1024 * 1024,
                used_bytes: 8 * 1024 * 1024 * 1024,
                used_pct: 50.0,
                ..MemoryInfo::default()
            },
            disks: Vec::new(),
            processes: vec![
                ProcessInfo {
                    pid: 100,
                    name: "alpha".into(),
                    state: 'R',
                    cpu_pct: 22.0,
                    mem_bytes: 1024,
                    mem_pct: 0.1,
                    threads: 2,
                },
                ProcessInfo {
                    pid: 200,
                    name: "beta-worker".into(),
                    state: 'S',
                    cpu_pct: 4.0,
                    mem_bytes: 4096,
                    mem_pct: 0.4,
                    threads: 4,
                },
            ],
            total_processes: 2,
            running_processes: 1,
        }
    }
}

struct EmptyCmdRepo;
impl CommandRepository for EmptyCmdRepo {
    fn load(&self) -> Result<Vec<SavedCommand>, itsadri_terminal::commands::CommandError> {
        Ok(Vec::new())
    }
    fn save(&self, _: &[SavedCommand]) -> Result<(), itsadri_terminal::commands::CommandError> {
        Ok(())
    }
}

struct NoopRunner;
impl ProcessRunner for NoopRunner {
    fn resolve_dir(&self, raw: &str) -> PathBuf {
        PathBuf::from(raw)
    }
    fn dir_exists(&self, _: &Path) -> bool {
        true
    }
    fn spawn(
        &self,
        _: u64,
        _: &str,
        _: &Path,
        _: bool,
        _: Arc<dyn Fn(itsadri_terminal::commands::CommandEvent) + Send + Sync>,
    ) -> Result<u32, itsadri_terminal::commands::CommandError> {
        Ok(9999)
    }
    fn terminate_group(&self, _: u32) {}
    fn signal_foreground_shutdown(&self, _: u32) {}
}

struct EmptyDockerStore;
impl DockerProjectStore for EmptyDockerStore {
    fn load(&self) -> Result<Vec<SavedComposeDir>, DockerError> {
        Ok(Vec::new())
    }
    fn save(&self, _: &[SavedComposeDir]) -> Result<(), DockerError> {
        Ok(())
    }
}

struct EmptyServerRepo;
impl ServerRepository for EmptyServerRepo {
    fn load(&self) -> Result<Vec<Server>, ServerError> {
        Ok(Vec::new())
    }
    fn save(&self, _: &[Server]) -> Result<(), ServerError> {
        Ok(())
    }
    fn backup(&self) -> Result<Option<PathBuf>, ServerError> {
        Ok(None)
    }
}

struct MemShortcutStore(Mutex<Vec<Shortcut>>);
impl ShortcutStore for MemShortcutStore {
    fn load(&self) -> Result<Vec<Shortcut>, PanelError> {
        Ok(self.0.lock().unwrap().clone())
    }
    fn save(&self, items: &[Shortcut]) -> Result<(), PanelError> {
        *self.0.lock().unwrap() = items.to_vec();
        Ok(())
    }
}

struct TestBridge {
    approvals: Mutex<Vec<PendingApproval>>,
    resolved: Mutex<Vec<(String, ApprovalDecision)>>,
    terminal_runs: Mutex<Vec<(String, Option<String>)>>,
    tabs: Mutex<Vec<TabDto>>,
    focused_tabs: Mutex<Vec<usize>>,
    tab_inputs: Mutex<Vec<(usize, Vec<u8>)>>,
}

impl TestBridge {
    fn new() -> Self {
        Self {
            approvals: Mutex::new(vec![PendingApproval {
                id: "apr-1".into(),
                tool: "run_command".into(),
                project: "rust-terminal".into(),
                cwd: "/tmp/proj".into(),
                command: "cargo test".into(),
                reason: "Run tests".into(),
                ancestor_pids: vec![],
            }]),
            resolved: Mutex::new(Vec::new()),
            terminal_runs: Mutex::new(Vec::new()),
            tabs: Mutex::new(vec![
                TabDto {
                    index: 0,
                    title: "rust-terminal".into(),
                    cwd: "/tmp/proj".into(),
                    active: true,
                    has_bell: false,
                    shell_pid: Some(4242),
                    last_output_elapsed_secs: 1,
                    tail_lines: vec![
                        "line 1".into(),
                        "line 2".into(),
                        "test result: ok".into(),
                    ],
                    agent_status: None,
                    agent_name: None,
                },
                TabDto {
                    index: 1,
                    title: "server-logs".into(),
                    cwd: "/tmp/srv".into(),
                    active: false,
                    has_bell: true,
                    shell_pid: Some(4243),
                    last_output_elapsed_secs: 12,
                    tail_lines: vec!["listening on :8080".into()],
                    agent_status: None,
                    agent_name: None,
                },
            ]),
            focused_tabs: Mutex::new(Vec::new()),
            tab_inputs: Mutex::new(Vec::new()),
        }
    }
}

impl PanelBridge for TestBridge {
    fn mode(&self) -> PanelMode {
        PanelMode::Gui
    }

    fn pending_approvals(&self) -> Vec<PendingApproval> {
        self.approvals.lock().unwrap().clone()
    }

    fn resolve_approval(&self, id: &str, decision: ApprovalDecision) -> Result<(), String> {
        self.resolved
            .lock()
            .unwrap()
            .push((id.to_string(), decision));
        Ok(())
    }

    fn run_in_terminal(&self, command: &str, directory: Option<&str>) -> Result<(), String> {
        self.terminal_runs
            .lock()
            .unwrap()
            .push((command.to_string(), directory.map(str::to_string)));
        Ok(())
    }

    fn tabs(&self) -> Vec<TabDto> {
        self.tabs.lock().unwrap().clone()
    }

    fn focus_tab(&self, index: usize) -> Result<(), String> {
        if index >= self.tabs.lock().unwrap().len() {
            return Err(format!("Tab {index} out of range"));
        }
        self.focused_tabs.lock().unwrap().push(index);
        Ok(())
    }

    fn send_tab_input(&self, index: usize, bytes: Vec<u8>) -> Result<(), String> {
        if index >= self.tabs.lock().unwrap().len() {
            return Err(format!("Tab {index} out of range"));
        }
        self.tab_inputs.lock().unwrap().push((index, bytes));
        Ok(())
    }
}

fn http_request(
    addr: SocketAddr,
    method: &str,
    path: &str,
    token: Option<&str>,
    body: Option<&str>,
) -> (u16, serde_json::Value) {
    let mut stream = TcpStream::connect(addr).expect("connect");
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let payload = body.unwrap_or("");
    let auth_hdr = token
        .map(|t| format!("Authorization: Bearer {t}\r\n"))
        .unwrap_or_default();
    let req = format!(
        "{method} {path} HTTP/1.1\r\nHost: localhost\r\n{auth_hdr}Content-Length: {}\r\n\r\n{payload}",
        payload.len()
    );
    stream.write_all(req.as_bytes()).unwrap();
    stream.flush().unwrap();

    let mut raw = String::new();
    stream.read_to_string(&mut raw).unwrap();
    let (head, body_str) = raw.split_once("\r\n\r\n").expect("valid http response");
    let status: u16 = head
        .lines()
        .next()
        .unwrap()
        .split_whitespace()
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    let json: serde_json::Value = serde_json::from_str(body_str).expect("json body");
    (status, json)
}

#[test]
fn panel_server_endpoints_auth_actions_and_sse() {
    let bridge = Arc::new(TestBridge::new());
    let shortcuts = vec![Shortcut {
        id: "run-tests".into(),
        label: "Run Tests".into(),
        group: "Dev".into(),
        icon: "terminal".into(),
        color: "purple".into(),
        action: ShortcutAction::RunCommand {
            command: "cargo test".into(),
            directory: Some("~/StudioProjects/rust-terminal".into()),
            in_terminal: true,
        },
    }];

    let service = PanelService::new(
        bridge.clone(),
        Arc::new(MemShortcutStore(Mutex::new(shortcuts))),
        SystemMonitor::with_probe(Box::new(FakeProbe)),
        CommandManager::with_ports(Box::new(EmptyCmdRepo), Box::new(NoopRunner)),
        DockerManager::with_store(Box::new(EmptyDockerStore)),
        ServerManager::with_repo(Box::new(EmptyServerRepo)),
    );
    service.poll_monitor();

    let token = generate_token();
    assert_eq!(token.len(), 64);
    assert!(constant_time_eq(token.as_bytes(), token.as_bytes()));
    assert!(!constant_time_eq(token.as_bytes(), b"wrong"));

    let mut handle = start_panel_server("127.0.0.1", 0, token.clone(), service, false)
        .expect("start panel server");
    let addr = handle.local_addr();

    // 1. Health works without auth
    let (status, body) = http_request(addr, "GET", "/api/v1/health", None, None);
    assert_eq!(status, 200);
    assert_eq!(body["ok"], true);
    assert_eq!(body["protocol"], 1);
    assert_eq!(body["mode"], "gui");

    // 2. Snapshot requires Bearer token
    let (status, _) = http_request(addr, "GET", "/api/v1/snapshot", None, None);
    assert_eq!(status, 401);
    let (status, _) = http_request(addr, "GET", "/api/v1/snapshot", Some("bad-token"), None);
    assert_eq!(status, 401);

    // 3. Snapshot with valid token
    let (status, snap) = http_request(addr, "GET", "/api/v1/snapshot", Some(&token), None);
    assert_eq!(status, 200);
    assert_eq!(snap["protocol"], 1);
    assert_eq!(snap["shortcuts"].as_array().unwrap().len(), 1);
    assert_eq!(snap["approvals"][0]["id"], "apr-1");

    // 4. Filtered monitor endpoint
    let (status, mon) = http_request(
        addr,
        "GET",
        "/api/v1/monitor?sort=mem&limit=5&q=beta",
        Some(&token),
        None,
    );
    assert_eq!(status, 200);
    let procs = mon["processes"].as_array().unwrap();
    assert_eq!(procs.len(), 1);
    assert_eq!(procs[0]["name"], "beta-worker");

    // 5. Protected PID guard
    let (status, _) = http_request(
        addr,
        "POST",
        "/api/v1/monitor/processes/1/signal",
        Some(&token),
        Some(r#"{"signal":"term"}"#),
    );
    assert_eq!(status, 400);

    // 6. Shortcut trigger invokes bridge.run_in_terminal
    let (status, res) = http_request(
        addr,
        "POST",
        "/api/v1/shortcuts/run-tests/trigger",
        Some(&token),
        Some("{}"),
    );
    assert_eq!(status, 200);
    assert_eq!(res["ok"], true);
    assert_eq!(bridge.terminal_runs.lock().unwrap().len(), 1);

    let (status, _) = http_request(
        addr,
        "POST",
        "/api/v1/shortcuts/missing/trigger",
        Some(&token),
        Some("{}"),
    );
    assert_eq!(status, 404);

    // 7. Connect SSE client, resolve approval, and verify live SSE push
    let mut sse_stream = TcpStream::connect(addr).expect("sse connect");
    sse_stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let sse_req = format!(
        "GET /api/v1/events HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\n\r\n"
    );
    sse_stream.write_all(sse_req.as_bytes()).unwrap();
    sse_stream.flush().unwrap();

    let mut reader = BufReader::new(sse_stream);
    let mut line = String::new();
    // Read until `: connected`
    loop {
        line.clear();
        let n = reader.read_line(&mut line).unwrap();
        assert!(n > 0, "SSE closed unexpectedly");
        if line.trim() == ": connected" {
            break;
        }
    }

    // Trigger approval resolution via HTTP POST
    let (status, _) = http_request(
        addr,
        "POST",
        "/api/v1/agents/approvals/apr-1",
        Some(&token),
        Some(r#"{"decision":"allow"}"#),
    );
    assert_eq!(status, 200);
    assert_eq!(
        *bridge.resolved.lock().unwrap(),
        vec![("apr-1".to_string(), ApprovalDecision::Allow)]
    );

    // Verify SSE client receives `event: approval_dismissed`
    let mut saw_event = false;
    let mut saw_data = false;
    for _ in 0..8 {
        line.clear();
        reader.read_line(&mut line).unwrap();
        let trimmed = line.trim();
        if trimmed == "event: approval_dismissed" {
            saw_event = true;
        }
        if trimmed.contains("\"apr-1\"") {
            saw_data = true;
            break;
        }
    }
    assert!(saw_event && saw_data, "expected approval_dismissed SSE frame");

    // 8. Shortcuts CRUD (POST, GET, PUT, reorder, DELETE) + validation
    let (status, created) = http_request(
        addr,
        "POST",
        "/api/v1/shortcuts",
        Some(&token),
        Some(r#"{"label":"Spotify","group":"Apps","icon":"music","action":{"type":"open_app","app":"Spotify"}}"#),
    );
    assert_eq!(status, 200);
    assert_eq!(created["id"], "spotify");

    // Validation rejects invalid URL scheme
    let (status, _) = http_request(
        addr,
        "POST",
        "/api/v1/shortcuts",
        Some(&token),
        Some(r#"{"label":"Bad","action":{"type":"open_url","url":"javascript:alert(1)"}}"#),
    );
    assert_eq!(status, 400);

    // Update shortcut
    let (status, updated) = http_request(
        addr,
        "PUT",
        "/api/v1/shortcuts/spotify",
        Some(&token),
        Some(r#"{"label":"Spotify Music","group":"Media","icon":"music","action":{"type":"open_app","app":"Spotify"}}"#),
    );
    assert_eq!(status, 200);
    assert_eq!(updated["label"], "Spotify Music");

    // Reorder puts spotify before run-tests
    let (status, reordered) = http_request(
        addr,
        "POST",
        "/api/v1/shortcuts/reorder",
        Some(&token),
        Some(r#"{"ids":["spotify","run-tests"]}"#),
    );
    assert_eq!(status, 200);
    assert_eq!(reordered[0]["id"], "spotify");
    assert_eq!(reordered[1]["id"], "run-tests");

    // Delete shortcut
    let (status, _) = http_request(addr, "DELETE", "/api/v1/shortcuts/spotify", Some(&token), None);
    assert_eq!(status, 200);
    let (status, list) = http_request(addr, "GET", "/api/v1/shortcuts", Some(&token), None);
    assert_eq!(status, 200);
    assert_eq!(list.as_array().unwrap().len(), 1);

    // 9. System shortcuts validation & system endpoints
    let (status, sys_sc) = http_request(
        addr,
        "POST",
        "/api/v1/shortcuts",
        Some(&token),
        Some(r#"{"label":"Mute","group":"System","icon":"volume-x","action":{"type":"system","op":"volume_mute"}}"#),
    );
    assert_eq!(status, 200);
    assert_eq!(sys_sc["id"], "mute");
    assert_eq!(sys_sc["action"]["type"], "system");
    assert_eq!(sys_sc["action"]["op"], "volume_mute");

    // Reject volume_set out of range and unsafe keystroke
    let (status, _) = http_request(
        addr,
        "POST",
        "/api/v1/shortcuts",
        Some(&token),
        Some(r#"{"label":"BadVol","action":{"type":"system","op":"volume_set","value":150}}"#),
    );
    assert_eq!(status, 400);
    let (status, _) = http_request(
        addr,
        "POST",
        "/api/v1/system/action",
        Some(&token),
        Some(r#"{"op":"keystroke","text":"cmd+;rm -rf"}"#),
    );
    assert_eq!(status, 400);

    let (status, sys_state) = http_request(addr, "GET", "/api/v1/system", Some(&token), None);
    assert_eq!(status, 200);
    assert!(sys_state.is_object());

    // 10. Terminal tabs list, tail preview, focus, and quick input
    let (status, tabs) = http_request(addr, "GET", "/api/v1/tabs", Some(&token), None);
    assert_eq!(status, 200);
    assert_eq!(tabs.as_array().unwrap().len(), 2);
    assert_eq!(tabs[0]["title"], "rust-terminal");
    assert_eq!(tabs[1]["has_bell"], true);

    let (status, tail) = http_request(addr, "GET", "/api/v1/tabs/0/tail?lines=2", Some(&token), None);
    assert_eq!(status, 200);
    assert_eq!(tail["lines"].as_array().unwrap().len(), 2);
    assert_eq!(tail["lines"][1], "test result: ok");

    let (status, _) = http_request(addr, "POST", "/api/v1/tabs/1/focus", Some(&token), Some("{}"));
    assert_eq!(status, 200);
    assert_eq!(*bridge.focused_tabs.lock().unwrap(), vec![1]);

    let (status, _) = http_request(
        addr,
        "POST",
        "/api/v1/tabs/0/input",
        Some(&token),
        Some(r#"{"key":"ctrl_c"}"#),
    );
    assert_eq!(status, 200);
    let (status, _) = http_request(
        addr,
        "POST",
        "/api/v1/tabs/0/input",
        Some(&token),
        Some(r#"{"text":"yes","enter":true}"#),
    );
    assert_eq!(status, 200);
    assert_eq!(
        *bridge.tab_inputs.lock().unwrap(),
        vec![(0, vec![0x03]), (0, b"yes\r".to_vec())]
    );

    // Invalid tab key returns 400
    let (status, _) = http_request(
        addr,
        "POST",
        "/api/v1/tabs/0/input",
        Some(&token),
        Some(r#"{"key":"bogus_key"}"#),
    );
    assert_eq!(status, 400);

    // 11. Docker container logs validates container ID against flags/injection
    let (status, _) = http_request(
        addr,
        "GET",
        "/api/v1/docker/containers/--help/logs",
        Some(&token),
        None,
    );
    assert_eq!(status, 400);

    // 12. Commands CRUD (POST, GET, PUT, DELETE) + validation
    let (status, created_cmd) = http_request(
        addr,
        "POST",
        "/api/v1/commands",
        Some(&token),
        Some(r#"{"name":"Dev Server","command":"npm run dev","directory":"~/app"}"#),
    );
    assert_eq!(status, 200);
    let cmd_id = created_cmd["id"].as_u64().unwrap();
    assert_eq!(created_cmd["name"], "Dev Server");
    assert_eq!(created_cmd["command"], "npm run dev");

    let (status, _) = http_request(
        addr,
        "POST",
        "/api/v1/commands",
        Some(&token),
        Some(r#"{"name":"Empty","command":"   "}"#),
    );
    assert_eq!(status, 400);

    let (status, updated_cmd) = http_request(
        addr,
        "PUT",
        &format!("/api/v1/commands/{cmd_id}"),
        Some(&token),
        Some(r#"{"name":"API Dev","command":"cargo run","directory":"~/api"}"#),
    );
    assert_eq!(status, 200);
    assert_eq!(updated_cmd["name"], "API Dev");
    assert_eq!(updated_cmd["command"], "cargo run");

    let (status, cmd_list) = http_request(addr, "GET", "/api/v1/commands", Some(&token), None);
    assert_eq!(status, 200);
    assert_eq!(cmd_list.as_array().unwrap().len(), 1);

    let (status, _) = http_request(
        addr,
        "DELETE",
        &format!("/api/v1/commands/{cmd_id}"),
        Some(&token),
        None,
    );
    assert_eq!(status, 200);
    let (status, cmd_list) = http_request(addr, "GET", "/api/v1/commands", Some(&token), None);
    assert_eq!(status, 200);
    assert!(cmd_list.as_array().unwrap().is_empty());

    // 13. Git endpoints (unscanned path rejected with 404)
    let (status, git_dto) = http_request(addr, "GET", "/api/v1/git", Some(&token), None);
    assert_eq!(status, 200);
    assert!(git_dto["repos"].is_array());
    let (status, _) = http_request(
        addr,
        "POST",
        "/api/v1/git/action",
        Some(&token),
        Some(r#"{"path":"/etc","action":"fetch"}"#),
    );
    assert_eq!(status, 404);

    // 14. Remote VPS stack endpoints return 404 for unknown server
    let (status, _) = http_request(
        addr,
        "POST",
        "/api/v1/servers/999/stacks/web/action",
        Some(&token),
        Some(r#"{"action":"restart"}"#),
    );
    assert_eq!(status, 404);
    let (status, _) = http_request(
        addr,
        "GET",
        "/api/v1/servers/999/stacks/web/logs?tail=20",
        Some(&token),
        None,
    );
    assert_eq!(status, 404);

    handle.shutdown();
}

#[test]
fn git_open_terminal_and_remote_stack_commands() {
    use itsadri_terminal::servers::RemoteStack;

    // Verify RemoteStack compose helpers quote paths safely
    let stack = RemoteStack {
        name: "my-app".into(),
        working_dir: "/srv/my app".into(),
        config_files: vec!["docker-compose.yml".into(), "docker-compose.prod.yml".into()],
        containers: Vec::new(),
        env_files: Vec::new(),
    };
    assert_eq!(
        stack.compose_restart_cmd(),
        "cd '/srv/my app' && docker compose -f 'docker-compose.yml' -f 'docker-compose.prod.yml' restart"
    );
    assert_eq!(
        stack.compose_down_cmd(),
        "cd '/srv/my app' && docker compose -f 'docker-compose.yml' -f 'docker-compose.prod.yml' down"
    );
    assert_eq!(
        stack.compose_logs_tail_cmd(500),
        "cd '/srv/my app' && docker compose -f 'docker-compose.yml' -f 'docker-compose.prod.yml' logs --no-color --tail=200"
    );

    // Verify git scan + open_terminal action against a temporary directory
    let root = std::env::temp_dir().join(format!("itsadri-panel-git-{}", std::process::id()));
    let repo_dir = root.join("demo-repo");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&repo_dir).expect("create repo dir");
    let init_status = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(&repo_dir)
        .status()
        .expect("run git init");
    assert!(init_status.success(), "git init failed");

    let bridge = Arc::new(TestBridge::new());
    let service = PanelService::new(
        bridge.clone(),
        Arc::new(MemShortcutStore(Mutex::new(Vec::new()))),
        SystemMonitor::with_probe(Box::new(FakeProbe)),
        CommandManager::with_ports(Box::new(EmptyCmdRepo), Box::new(NoopRunner)),
        DockerManager::with_store(Box::new(EmptyDockerStore)),
        ServerManager::with_repo(Box::new(EmptyServerRepo)),
    );
    service.set_git_scan_roots(vec![root.to_string_lossy().into_owned()]);
    let git = service.refresh_git();
    assert_eq!(git.repos.len(), 1);
    let scanned_path = git.repos[0].path.clone();

    service
        .git_repo_action(&scanned_path, "open_terminal")
        .expect("open_terminal on scanned repo");
    assert_eq!(
        *bridge.terminal_runs.lock().unwrap(),
        vec![(String::new(), Some(scanned_path))]
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn encode_tab_key_and_system_shortcut_toml_roundtrip() {
    assert_eq!(encode_tab_key("ctrl_c").unwrap(), vec![0x03]);
    assert_eq!(encode_tab_key("y_enter").unwrap(), b"y\r".to_vec());
    assert!(encode_tab_key("nope").is_err());

    let dir = std::env::temp_dir().join(format!("itsadri-panel-sys-{}", std::process::id()));
    let path = dir.join("panel_shortcuts.toml");
    let store = TomlShortcutStore::new(path);
    let items = vec![Shortcut {
        id: "vol-50".into(),
        label: "Volume 50%".into(),
        group: "System".into(),
        icon: "volume-2".into(),
        color: "blue".into(),
        action: ShortcutAction::System {
            op: SystemOp::VolumeSet,
            value: Some(50),
            text: None,
        },
    }];
    store.save(&items).expect("save system shortcut");
    assert_eq!(store.load().expect("load system shortcut"), items);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn qr_matrix_encodes_pairing_payload_and_renders_unicode() {
    let payload = r#"{"v":1,"host":"MacBook","url":"http://192.168.1.42:7842","token":"abc123"}"#;
    let qr = QrMatrix::encode(payload).expect("encode qr");
    assert!(qr.size >= 25);
    // Quiet zone border is light
    assert!(!qr.is_dark(0, 0));
    assert!(qr.modules.iter().any(|&m| m));
    let unicode = qr.render_unicode();
    assert!(unicode.contains('█'));
    assert!(unicode.lines().count() >= 12);
}

#[test]
fn toml_shortcut_store_roundtrip() {
    let dir = std::env::temp_dir().join(format!("itsadri-panel-test-{}", std::process::id()));
    let path = dir.join("panel_shortcuts.toml");
    let store = TomlShortcutStore::new(path.clone());

    let items = vec![
        Shortcut {
            id: "spotify".into(),
            label: "Spotify".into(),
            group: "Apps".into(),
            icon: "music".into(),
            color: "green".into(),
            action: ShortcutAction::OpenApp {
                app: "Spotify".into(),
            },
        },
        Shortcut {
            id: "gh".into(),
            label: "GitHub".into(),
            group: "Web".into(),
            icon: "globe".into(),
            color: String::new(),
            action: ShortcutAction::OpenUrl {
                url: "https://github.com".into(),
            },
        },
    ];
    store.save(&items).expect("save shortcuts");
    let loaded = store.load().expect("load shortcuts");
    assert_eq!(loaded, items);

    let _ = std::fs::remove_dir_all(&dir);
}
