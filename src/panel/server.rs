//! Lightweight HTTP/1.1 + SSE server for the Second Panel API (`v1`).
//!
//! Built directly on `std::net::TcpListener` with zero async runtime overhead.

use super::domain::{
    CommandInput, PairingPayload, PanelError, ShortcutInput, SystemOp, constant_time_eq,
    detect_lan_ip, parse_time_range,
};
use super::mdns::MdnsAdvertiser;
use super::service::PanelService;
use crate::monitor::ProcessSort;
use serde::Deserialize;
use serde_json::json;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;

const MAX_HEADER_LINE: usize = 8192;
const MAX_BODY_BYTES: usize = 64 * 1024;

pub struct PanelServerHandle {
    local_addr: SocketAddr,
    token: String,
    host: String,
    shutdown: Arc<AtomicBool>,
    accept_thread: Option<JoinHandle<()>>,
    mdns: Option<MdnsAdvertiser>,
}

impl PanelServerHandle {
    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    pub fn token(&self) -> &str {
        &self.token
    }

    pub fn pairing_payload(&self) -> PairingPayload {
        let ip = if self.local_addr.ip().is_unspecified() {
            detect_lan_ip()
        } else {
            self.local_addr.ip().to_string()
        };
        PairingPayload {
            v: super::domain::PROTOCOL_VERSION,
            host: self.host.clone(),
            url: format!("http://{ip}:{}", self.local_addr.port()),
            token: self.token.clone(),
        }
    }

    pub fn shutdown(&mut self) {
        self.shutdown.store(true, Ordering::Relaxed);
        if let Some(mut mdns) = self.mdns.take() {
            mdns.stop();
        }
        if let Some(handle) = self.accept_thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for PanelServerHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Starts the Second Panel HTTP/1.1 + SSE server on `bind:port`.
pub fn start_panel_server(
    bind: &str,
    port: u16,
    token: String,
    service: Arc<PanelService>,
    start_pollers: bool,
) -> Result<PanelServerHandle, String> {
    if token.trim().is_empty() {
        return Err("Panel server token cannot be empty".to_string());
    }

    let listener = TcpListener::bind((bind, port))
        .map_err(|e| format!("Failed to bind panel server on {bind}:{port}: {e}"))?;
    let local_addr = listener
        .local_addr()
        .map_err(|e| format!("Failed to read bound local addr: {e}"))?;
    listener
        .set_nonblocking(true)
        .map_err(|e| format!("Failed to configure listener: {e}"))?;

    let shutdown = Arc::new(AtomicBool::new(false));
    if start_pollers {
        service.start_background_pollers(Arc::clone(&shutdown));
    }

    let host = service.host().to_string();
    let token_arc = Arc::new(token.clone());
    let accept_shutdown = Arc::clone(&shutdown);
    let accept_service = Arc::clone(&service);

    let accept_thread = thread::Builder::new()
        .name("panel-http-accept".to_string())
        .spawn(move || {
            while !accept_shutdown.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _peer)) => {
                        let svc = Arc::clone(&accept_service);
                        let tok = Arc::clone(&token_arc);
                        let sd = Arc::clone(&accept_shutdown);
                        let _ = thread::Builder::new()
                            .name("panel-http-conn".to_string())
                            .spawn(move || handle_connection(stream, svc, tok, sd));
                    }
                    Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(40));
                    }
                    Err(e) => {
                        tracing::warn!(error = %e, "Panel accept error");
                        thread::sleep(Duration::from_millis(100));
                    }
                }
            }
        })
        .map_err(|e| format!("Failed to spawn panel accept thread: {e}"))?;

    let mdns = if start_pollers && !local_addr.ip().is_loopback() {
        MdnsAdvertiser::start(&host, local_addr.port())
    } else {
        None
    };

    Ok(PanelServerHandle {
        local_addr,
        token,
        host,
        shutdown,
        accept_thread: Some(accept_thread),
        mdns,
    })
}

struct HttpRequest {
    method: String,
    path: String,
    query: HashMap<String, String>,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

fn handle_connection(
    mut stream: TcpStream,
    service: Arc<PanelService>,
    expected_token: Arc<String>,
    shutdown: Arc<AtomicBool>,
) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));

    let req = match read_request(&stream) {
        Ok(Some(r)) => r,
        Ok(None) => return,
        Err(msg) => {
            let _ = write_json_response(&mut stream, 400, "Bad Request", &json!({ "error": msg }));
            return;
        }
    };

    // Unauthenticated health probe
    if req.method == "GET" && req.path == "/api/v1/health" {
        let health = service.health();
        let _ = write_json_response(&mut stream, 200, "OK", &health);
        return;
    }

    // Bearer auth required for all other routes
    if !is_authorized(&req, &expected_token) {
        let _ = write_json_response(
            &mut stream,
            401,
            "Unauthorized",
            &json!({ "error": "Missing or invalid Bearer token" }),
        );
        return;
    }

    // SSE stream
    if req.method == "GET" && req.path == "/api/v1/events" {
        handle_sse_stream(&mut stream, service, shutdown);
        return;
    }

    match dispatch_route(&req, &service) {
        Ok(value) => {
            let _ = write_json_response(&mut stream, 200, "OK", &value);
        }
        Err(err) => {
            let (code, reason) = err.http_status();
            let _ = write_json_response(&mut stream, code, reason, &json!({ "error": err.to_string() }));
        }
    }
}

fn handle_sse_stream(
    stream: &mut TcpStream,
    service: Arc<PanelService>,
    shutdown: Arc<AtomicBool>,
) {
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    let headers = concat!(
        "HTTP/1.1 200 OK\r\n",
        "Content-Type: text/event-stream\r\n",
        "Cache-Control: no-cache\r\n",
        "Connection: keep-alive\r\n",
        "\r\n",
        ": connected\n\n"
    );
    if stream.write_all(headers.as_bytes()).is_err() || stream.flush().is_err() {
        return;
    }

    let rx = service.subscribe_sse();
    while !shutdown.load(Ordering::Relaxed) {
        match rx.recv_timeout(Duration::from_secs(1)) {
            Ok(frame) => {
                if stream.write_all(frame.as_bytes()).is_err() || stream.flush().is_err() {
                    break;
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
}

fn dispatch_route(
    req: &HttpRequest,
    service: &Arc<PanelService>,
) -> Result<serde_json::Value, PanelError> {
    let segments: Vec<&str> = req.path.trim_matches('/').split('/').collect();
    match (req.method.as_str(), segments.as_slice()) {
        ("GET", ["api", "v1", "snapshot"]) => {
            let range = parse_time_range(req.query.get("range").map(String::as_str));
            Ok(serde_json::to_value(service.snapshot(range))
                .map_err(|e| PanelError::Internal(e.to_string()))?)
        }
        ("GET", ["api", "v1", "usage"]) => {
            let range = parse_time_range(req.query.get("range").map(String::as_str));
            Ok(serde_json::to_value(service.usage(range))
                .map_err(|e| PanelError::Internal(e.to_string()))?)
        }
        ("GET", ["api", "v1", "monitor"]) => {
            let sort = match req
                .query
                .get("sort")
                .map(|s| s.to_ascii_lowercase())
                .as_deref()
            {
                Some("mem" | "memory") => ProcessSort::Memory,
                Some("pid") => ProcessSort::Pid,
                Some("name") => ProcessSort::Name,
                _ => ProcessSort::Cpu,
            };
            let limit = req
                .query
                .get("limit")
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(30);
            let q = req.query.get("q").map(String::as_str).unwrap_or("");
            Ok(serde_json::to_value(service.monitor(sort, limit, q))
                .map_err(|e| PanelError::Internal(e.to_string()))?)
        }
        ("POST", ["api", "v1", "usage", "refresh"]) => {
            let range = parse_time_range(req.query.get("range").map(String::as_str));
            Ok(serde_json::to_value(service.refresh_usage(range))
                .map_err(|e| PanelError::Internal(e.to_string()))?)
        }
        ("POST", ["api", "v1", "monitor", "processes", pid_str, "signal"]) => {
            #[derive(Deserialize)]
            struct SignalBody {
                signal: String,
            }
            let pid = pid_str
                .parse::<i32>()
                .map_err(|_| PanelError::BadRequest(format!("Invalid pid '{pid_str}'")))?;
            let body: SignalBody = parse_json_body(&req.body)?;
            service.signal_process(pid, &body.signal)?;
            Ok(json!({ "ok": true, "pid": pid, "signal": body.signal }))
        }
        ("POST", ["api", "v1", "agents", "approvals", id]) => {
            #[derive(Deserialize)]
            struct DecisionBody {
                decision: String,
            }
            let body: DecisionBody = parse_json_body(&req.body)?;
            service.resolve_approval(id, &body.decision)?;
            Ok(json!({ "ok": true, "id": id, "decision": body.decision }))
        }
        ("POST", ["api", "v1", "agents", pid_str, "stop"]) => {
            let pid = pid_str
                .parse::<u32>()
                .map_err(|_| PanelError::BadRequest(format!("Invalid agent pid '{pid_str}'")))?;
            service.stop_agent(pid)?;
            Ok(json!({ "ok": true, "pid": pid }))
        }
        ("GET", ["api", "v1", "commands"]) => {
            Ok(serde_json::to_value(service.commands_dto())
                .map_err(|e| PanelError::Internal(e.to_string()))?)
        }
        ("POST", ["api", "v1", "commands"]) => {
            let body: CommandInput = parse_json_body(&req.body)?;
            let created = service.create_command(body)?;
            Ok(serde_json::to_value(created).map_err(|e| PanelError::Internal(e.to_string()))?)
        }
        ("PUT", ["api", "v1", "commands", id_str]) => {
            let id = parse_u64(id_str, "command id")?;
            let body: CommandInput = parse_json_body(&req.body)?;
            let updated = service.update_command(id, body)?;
            Ok(serde_json::to_value(updated).map_err(|e| PanelError::Internal(e.to_string()))?)
        }
        ("DELETE", ["api", "v1", "commands", id_str]) => {
            let id = parse_u64(id_str, "command id")?;
            service.delete_command(id)?;
            Ok(json!({ "ok": true, "id": id }))
        }
        ("POST", ["api", "v1", "commands", id_str, "start"]) => {
            let id = parse_u64(id_str, "command id")?;
            service.start_command(id)?;
            Ok(json!({ "ok": true, "id": id }))
        }
        ("POST", ["api", "v1", "commands", id_str, "stop"]) => {
            let id = parse_u64(id_str, "command id")?;
            let message = service.stop_command(id)?;
            Ok(json!({ "ok": true, "id": id, "message": message }))
        }
        ("GET", ["api", "v1", "shortcuts"]) => {
            let list = service.list_shortcuts()?;
            Ok(serde_json::to_value(list).map_err(|e| PanelError::Internal(e.to_string()))?)
        }
        ("POST", ["api", "v1", "shortcuts"]) => {
            let body: ShortcutInput = parse_json_body(&req.body)?;
            let created = service.create_shortcut(body)?;
            Ok(serde_json::to_value(created).map_err(|e| PanelError::Internal(e.to_string()))?)
        }
        ("POST", ["api", "v1", "shortcuts", "reorder"]) => {
            #[derive(Deserialize)]
            struct ReorderBody {
                ids: Vec<String>,
            }
            let body: ReorderBody = parse_json_body(&req.body)?;
            let list = service.reorder_shortcuts(&body.ids)?;
            Ok(serde_json::to_value(list).map_err(|e| PanelError::Internal(e.to_string()))?)
        }
        ("PUT", ["api", "v1", "shortcuts", id]) => {
            let decoded = percent_decode(id);
            let body: ShortcutInput = parse_json_body(&req.body)?;
            let updated = service.update_shortcut(&decoded, body)?;
            Ok(serde_json::to_value(updated).map_err(|e| PanelError::Internal(e.to_string()))?)
        }
        ("DELETE", ["api", "v1", "shortcuts", id]) => {
            let decoded = percent_decode(id);
            service.delete_shortcut(&decoded)?;
            Ok(json!({ "ok": true, "id": decoded }))
        }
        ("POST", ["api", "v1", "shortcuts", id, "trigger"]) => {
            let decoded = percent_decode(id);
            let message = service.trigger_shortcut(&decoded)?;
            Ok(json!({ "ok": true, "id": decoded, "message": message }))
        }
        ("GET", ["api", "v1", "system"]) => {
            Ok(serde_json::to_value(service.system_state())
                .map_err(|e| PanelError::Internal(e.to_string()))?)
        }
        ("POST", ["api", "v1", "system", "action"]) => {
            #[derive(Deserialize)]
            struct SystemActionBody {
                op: SystemOp,
                #[serde(default)]
                value: Option<i32>,
                #[serde(default)]
                text: Option<String>,
            }
            let body: SystemActionBody = parse_json_body(&req.body)?;
            let (message, state) =
                service.execute_system_action(&body.op, body.value, body.text.as_deref())?;
            Ok(json!({ "ok": true, "message": message, "state": state }))
        }
        ("GET", ["api", "v1", "tabs"]) => {
            Ok(serde_json::to_value(service.tabs())
                .map_err(|e| PanelError::Internal(e.to_string()))?)
        }
        ("GET", ["api", "v1", "tabs", idx_str, "tail"]) => {
            let idx = idx_str
                .parse::<usize>()
                .map_err(|_| PanelError::BadRequest(format!("Invalid tab index '{idx_str}'")))?;
            let lines = req
                .query
                .get("lines")
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(40);
            let tail = service.tab_tail(idx, lines)?;
            Ok(json!({ "index": idx, "lines": tail }))
        }
        ("POST", ["api", "v1", "tabs", idx_str, "focus"]) => {
            let idx = idx_str
                .parse::<usize>()
                .map_err(|_| PanelError::BadRequest(format!("Invalid tab index '{idx_str}'")))?;
            service.focus_tab(idx)?;
            Ok(json!({ "ok": true, "index": idx }))
        }
        ("POST", ["api", "v1", "tabs", idx_str, "input"]) => {
            #[derive(Deserialize)]
            struct TabInputBody {
                #[serde(default)]
                key: Option<String>,
                #[serde(default)]
                text: Option<String>,
                #[serde(default)]
                enter: bool,
            }
            let idx = idx_str
                .parse::<usize>()
                .map_err(|_| PanelError::BadRequest(format!("Invalid tab index '{idx_str}'")))?;
            let body: TabInputBody = parse_json_body(&req.body)?;
            let message =
                service.send_tab_input(idx, body.key.as_deref(), body.text.as_deref(), body.enter)?;
            Ok(json!({ "ok": true, "index": idx, "message": message }))
        }
        ("GET", ["api", "v1", "docker", "containers", id, "logs"]) => {
            let decoded = percent_decode(id);
            let tail = req
                .query
                .get("tail")
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(50);
            let lines = service.docker_container_logs(&decoded, tail)?;
            Ok(json!({ "id": decoded, "lines": lines }))
        }
        ("POST", ["api", "v1", "docker", "compose", id_str, "action"]) => {
            #[derive(Deserialize)]
            struct DockerActionBody {
                action: String,
            }
            let id = parse_u64(id_str, "compose id")?;
            let body: DockerActionBody = parse_json_body(&req.body)?;
            let message = service.docker_compose_action(id, &body.action)?;
            Ok(json!({ "ok": true, "id": id, "message": message }))
        }
        ("GET", ["api", "v1", "git"]) => {
            Ok(serde_json::to_value(service.git_snapshot())
                .map_err(|e| PanelError::Internal(e.to_string()))?)
        }
        ("POST", ["api", "v1", "git", "refresh"]) => {
            Ok(serde_json::to_value(service.refresh_git())
                .map_err(|e| PanelError::Internal(e.to_string()))?)
        }
        ("POST", ["api", "v1", "git", "action"]) => {
            #[derive(Deserialize)]
            struct GitActionBody {
                path: String,
                action: String,
            }
            let body: GitActionBody = parse_json_body(&req.body)?;
            let message = service.git_repo_action(&body.path, &body.action)?;
            Ok(json!({ "ok": true, "path": body.path, "action": body.action, "message": message }))
        }
        ("POST", ["api", "v1", "servers", id_str, "inspect"]) => {
            let id = parse_u64(id_str, "server id")?;
            let inspection = service.inspect_server(id)?;
            Ok(serde_json::to_value(inspection)
                .map_err(|e| PanelError::Internal(e.to_string()))?)
        }
        ("POST", ["api", "v1", "servers", id_str, "stacks", stack, "action"]) => {
            #[derive(Deserialize)]
            struct StackActionBody {
                action: String,
            }
            let id = parse_u64(id_str, "server id")?;
            let decoded_stack = percent_decode(stack);
            let body: StackActionBody = parse_json_body(&req.body)?;
            let message = service.server_stack_action(id, &decoded_stack, &body.action)?;
            Ok(json!({ "ok": true, "server_id": id, "stack": decoded_stack, "message": message }))
        }
        ("GET", ["api", "v1", "servers", id_str, "stacks", stack, "logs"]) => {
            let id = parse_u64(id_str, "server id")?;
            let decoded_stack = percent_decode(stack);
            let tail = req
                .query
                .get("tail")
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(50);
            let lines = service.server_stack_logs(id, &decoded_stack, tail)?;
            Ok(json!({ "server_id": id, "stack": decoded_stack, "lines": lines }))
        }
        ("POST", ["api", "v1", "servers", id_str, "commands", cmd_id_str, "run"]) => {
            let id = parse_u64(id_str, "server id")?;
            let cmd_id = parse_u64(cmd_id_str, "server command id")?;
            let message = service.run_server_command(id, cmd_id)?;
            Ok(json!({ "ok": true, "message": message }))
        }
        _ => Err(PanelError::NotFound(format!("{} {}", req.method, req.path))),
    }
}

fn parse_u64(raw: &str, label: &str) -> Result<u64, PanelError> {
    raw.parse::<u64>()
        .map_err(|_| PanelError::BadRequest(format!("Invalid {label} '{raw}'")))
}

fn parse_json_body<T: for<'de> Deserialize<'de>>(body: &[u8]) -> Result<T, PanelError> {
    serde_json::from_slice(body)
        .map_err(|e| PanelError::BadRequest(format!("Invalid JSON body: {e}")))
}

fn is_authorized(req: &HttpRequest, expected_token: &str) -> bool {
    let Some(auth) = req.headers.get("authorization") else {
        return false;
    };
    let Some(token) = auth.strip_prefix("Bearer ").or_else(|| auth.strip_prefix("bearer ")) else {
        return false;
    };
    constant_time_eq(token.trim().as_bytes(), expected_token.as_bytes())
}

fn read_request(stream: &TcpStream) -> Result<Option<HttpRequest>, String> {
    let mut reader = BufReader::new(stream);
    let mut request_line = String::new();
    let n = reader
        .read_line(&mut request_line)
        .map_err(|e| format!("Failed to read request line: {e}"))?;
    if n == 0 {
        return Ok(None);
    }
    if request_line.len() > MAX_HEADER_LINE {
        return Err("Request line too long".to_string());
    }

    let mut parts = request_line.trim_end_matches(['\r', '\n']).split_whitespace();
    let method = parts
        .next()
        .ok_or_else(|| "Missing HTTP method".to_string())?
        .to_string();
    let target = parts
        .next()
        .ok_or_else(|| "Missing HTTP target".to_string())?;
    let (path, query) = split_target(target);

    let mut headers = HashMap::new();
    loop {
        let mut line = String::new();
        let read = reader
            .read_line(&mut line)
            .map_err(|e| format!("Failed to read header: {e}"))?;
        if read == 0 {
            break;
        }
        if line.len() > MAX_HEADER_LINE {
            return Err("Header line too long".to_string());
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        if let Some((name, value)) = trimmed.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_string());
        }
    }

    let content_len = headers
        .get("content-length")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(0);
    if content_len > MAX_BODY_BYTES {
        return Err("Request body too large".to_string());
    }

    let mut body = vec![0u8; content_len];
    if content_len > 0 {
        reader
            .read_exact(&mut body)
            .map_err(|e| format!("Failed to read request body: {e}"))?;
    }

    Ok(Some(HttpRequest {
        method,
        path,
        query,
        headers,
        body,
    }))
}

fn split_target(target: &str) -> (String, HashMap<String, String>) {
    let mut query = HashMap::new();
    let Some((path, qs)) = target.split_once('?') else {
        return (target.to_string(), query);
    };
    for pair in qs.split('&') {
        if pair.is_empty() {
            continue;
        }
        if let Some((k, v)) = pair.split_once('=') {
            query.insert(percent_decode(k), percent_decode(v));
        } else {
            query.insert(percent_decode(pair), String::new());
        }
    }
    (path.to_string(), query)
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3])
                    && let Ok(val) = u8::from_str_radix(hex, 16)
                {
                    out.push(val);
                    i += 3;
                    continue;
                }
                out.push(bytes[i]);
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn write_json_response<T: serde::Serialize>(
    stream: &mut TcpStream,
    status: u16,
    reason: &str,
    payload: &T,
) -> std::io::Result<()> {
    let body = serde_json::to_vec(payload).unwrap_or_else(|_| b"{}".to_vec());
    let header = format!(
        "HTTP/1.1 {status} {reason}\r\n\
         Content-Type: application/json; charset=utf-8\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\
         \r\n",
        body.len()
    );
    stream.write_all(header.as_bytes())?;
    stream.write_all(&body)?;
    stream.flush()
}
