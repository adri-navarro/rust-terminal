//! Local Unix-socket IPC server for live agent tool-approval prompts.
//!
//! External `PreToolUse` hooks connect to `$ITSADRI_APPROVAL_SOCK`, send a single
//! JSON line describing the pending tool call, and keep the connection open until
//! either:
//! - the user clicks Approve/Deny in the Agents sidebar (`allow\n` or `deny\n` is
//!   written back and the socket closes), or
//! - another channel (e.g. mobile ntfy) resolves the prompt first and the hook
//!   closes the socket (which emits `ApprovalEvent::Dismissed(id)` so the UI
//!   clears the card immediately).

use crate::agents::domain::{AgentEntry, AgentSource};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::Shutdown;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalDecision {
    Allow,
    Deny,
}

impl ApprovalDecision {
    pub fn as_wire(self) -> &'static str {
        match self {
            ApprovalDecision::Allow => "allow",
            ApprovalDecision::Deny => "deny",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ApprovalDecision::Allow => "Approved",
            ApprovalDecision::Deny => "Denied",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingApproval {
    pub id: String,
    pub tool: String,
    pub project: String,
    pub cwd: String,
    pub command: String,
    pub reason: String,
    /// Ancestor process PIDs of the hook script (nearest first) to match the exact agent card.
    pub ancestor_pids: Vec<u32>,
}

/// Finds the `AgentEntry` index that owns `approval`, preferring an exact ancestor-PID match
/// and falling back to an exact `cwd` match (preferring in-terminal tab agents).
pub fn match_approval_to_agent(
    approval: &PendingApproval,
    entries: &[AgentEntry],
) -> Option<usize> {
    if !approval.ancestor_pids.is_empty() {
        for &anc in &approval.ancestor_pids {
            if let Some(idx) = entries.iter().position(|e| e.pid == anc) {
                return Some(idx);
            }
        }
    }
    if !approval.cwd.is_empty() {
        let target = approval.cwd.trim_end_matches('/');
        if let Some(idx) = entries.iter().position(|e| {
            matches!(e.source, AgentSource::Tab { .. }) && e.cwd.trim_end_matches('/') == target
        }) {
            return Some(idx);
        }
        if let Some(idx) = entries
            .iter()
            .position(|e| e.cwd.trim_end_matches('/') == target)
        {
            return Some(idx);
        }
    }
    None
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApprovalEvent {
    Requested(PendingApproval),
    Dismissed(String),
}

pub struct ApprovalServer {
    socket_path: PathBuf,
    pending: Arc<Mutex<HashMap<String, UnixStream>>>,
}

impl ApprovalServer {
    /// Starts the approval listener on a private per-process Unix socket (`0600`).
    pub fn start<F>(on_event: F) -> Option<Self>
    where
        F: Fn(ApprovalEvent) + Send + Sync + 'static,
    {
        let path = PathBuf::from(format!("/tmp/itsadri-approvals-{}.sock", std::process::id()));
        Self::start_at(path, on_event)
    }

    pub fn start_at<F>(socket_path: PathBuf, on_event: F) -> Option<Self>
    where
        F: Fn(ApprovalEvent) + Send + Sync + 'static,
    {
        if socket_path.exists() {
            let _ = std::fs::remove_file(&socket_path);
        }
        let listener = UnixListener::bind(&socket_path).ok()?;
        let _ = std::fs::set_permissions(&socket_path, std::fs::Permissions::from_mode(0o600));

        let pending: Arc<Mutex<HashMap<String, UnixStream>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let pending_accept = Arc::clone(&pending);
        let on_event = Arc::new(on_event);

        thread::spawn(move || {
            for incoming in listener.incoming() {
                let Ok(stream) = incoming else {
                    break;
                };
                let pending_conn = Arc::clone(&pending_accept);
                let cb = Arc::clone(&on_event);
                thread::spawn(move || handle_client(stream, pending_conn, cb));
            }
        });

        Some(Self {
            socket_path,
            pending,
        })
    }

    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    /// Resolves a pending approval by writing `allow\n` or `deny\n` back to the hook.
    pub fn resolve(&self, id: &str, decision: ApprovalDecision) -> bool {
        let stream = self
            .pending
            .lock()
            .ok()
            .and_then(|mut map| map.remove(id));
        let Some(mut stream) = stream else {
            return false;
        };
        let line = format!("{}\n", decision.as_wire());
        let _ = stream.write_all(line.as_bytes());
        let _ = stream.flush();
        let _ = stream.shutdown(Shutdown::Both);
        true
    }
}

impl Drop for ApprovalServer {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.socket_path);
    }
}

fn handle_client<F>(
    stream: UnixStream,
    pending: Arc<Mutex<HashMap<String, UnixStream>>>,
    on_event: Arc<F>,
) where
    F: Fn(ApprovalEvent) + Send + Sync + 'static,
{
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let Ok(writer_stream) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    if reader.read_line(&mut line).unwrap_or(0) == 0 {
        return;
    }
    let Some(approval) = parse_approval_json_line(&line) else {
        return;
    };
    let id = approval.id.clone();

    if let Ok(mut map) = pending.lock() {
        map.insert(id.clone(), writer_stream);
    }
    on_event(ApprovalEvent::Requested(approval));

    // Block until either the client closes (e.g. approved via mobile ntfy / timeout)
    // or `resolve()` shuts down the socket from our side.
    let _ = reader.get_ref().set_read_timeout(None);
    let mut scratch = [0u8; 16];
    loop {
        match reader.read(&mut scratch) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
    }

    let was_still_pending = pending
        .lock()
        .ok()
        .and_then(|mut map| map.remove(&id))
        .is_some();
    if was_still_pending {
        on_event(ApprovalEvent::Dismissed(id));
    }
}

/// Parses a flat JSON object line into a `PendingApproval`.
pub fn parse_approval_json_line(line: &str) -> Option<PendingApproval> {
    let trimmed = line.trim();
    if !trimmed.starts_with('{') || !trimmed.ends_with('}') {
        return None;
    }
    let fields = parse_flat_json_strings(trimmed);
    let id = fields.get("id")?.trim().to_string();
    if id.is_empty() {
        return None;
    }
    let tool = fields
        .get("tool")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "run_command".to_string());
    let project = fields
        .get("project")
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    let cwd = fields
        .get("cwd")
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    let command = fields
        .get("command")
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    let reason = fields
        .get("reason")
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    let ancestor_pids = fields
        .get("ancestor_pids")
        .map(|s| {
            s.split(',')
                .filter_map(|tok| tok.trim().parse::<u32>().ok())
                .filter(|&p| p > 1)
                .collect()
        })
        .unwrap_or_default();

    Some(PendingApproval {
        id,
        tool,
        project,
        cwd,
        command,
        reason,
        ancestor_pids,
    })
}

fn parse_flat_json_strings(input: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let bytes = input.as_bytes();
    let mut i = 0;

    let skip_ws = |idx: &mut usize| {
        while *idx < bytes.len() && bytes[*idx].is_ascii_whitespace() {
            *idx += 1;
        }
    };

    skip_ws(&mut i);
    if i >= bytes.len() || bytes[i] != b'{' {
        return out;
    }
    i += 1;

    while i < bytes.len() {
        skip_ws(&mut i);
        if i >= bytes.len() || bytes[i] == b'}' {
            break;
        }
        if bytes[i] == b',' {
            i += 1;
            continue;
        }
        let Some(key) = read_json_string(input, &mut i) else {
            break;
        };
        skip_ws(&mut i);
        if i >= bytes.len() || bytes[i] != b':' {
            break;
        }
        i += 1;
        skip_ws(&mut i);
        if i < bytes.len() && bytes[i] == b'"' {
            if let Some(val) = read_json_string(input, &mut i) {
                out.insert(key, val);
            } else {
                break;
            }
        } else {
            // Skip non-string primitive value until next ',' or '}'
            while i < bytes.len() && bytes[i] != b',' && bytes[i] != b'}' {
                i += 1;
            }
        }
    }

    out
}

fn read_json_string(input: &str, idx: &mut usize) -> Option<String> {
    let bytes = input.as_bytes();
    if *idx >= bytes.len() || bytes[*idx] != b'"' {
        return None;
    }
    *idx += 1;
    let mut out = String::new();
    let mut chars = input[*idx..].char_indices();
    while let Some((rel, ch)) = chars.next() {
        match ch {
            '"' => {
                *idx += rel + 1;
                return Some(out);
            }
            '\\' => {
                let (_, esc) = chars.next()?;
                match esc {
                    '"' => out.push('"'),
                    '\\' => out.push('\\'),
                    '/' => out.push('/'),
                    'n' => out.push('\n'),
                    'r' => out.push('\r'),
                    't' => out.push('\t'),
                    'b' => out.push('\u{0008}'),
                    'f' => out.push('\u{000C}'),
                    'u' => {
                        let mut hex = String::with_capacity(4);
                        for _ in 0..4 {
                            hex.push(chars.next()?.1);
                        }
                        if let Ok(code) = u32::from_str_radix(&hex, 16) {
                            if let Some(c) = char::from_u32(code) {
                                out.push(c);
                            }
                        }
                    }
                    other => out.push(other),
                }
            }
            other => out.push(other),
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn parses_valid_json_approval_with_escapes() {
        let line = r#"{"id":"req-1","tool":"run_command","project":"rust-terminal","cwd":"/tmp/a","command":"echo \"hello\\nworld\"","reason":"BypassSandbox=true","ancestor_pids":"4200,4100,1"}"#;
        let parsed = parse_approval_json_line(line).expect("should parse");
        assert_eq!(parsed.id, "req-1");
        assert_eq!(parsed.tool, "run_command");
        assert_eq!(parsed.project, "rust-terminal");
        assert_eq!(parsed.command, "echo \"hello\\nworld\"");
        assert_eq!(parsed.reason, "BypassSandbox=true");
        assert_eq!(parsed.ancestor_pids, vec![4200, 4100]);
    }

    #[test]
    fn matches_approval_by_ancestor_pid_then_cwd() {
        use crate::agents::domain::AgentStatus;
        let entries = vec![
            AgentEntry {
                pid: 100,
                kind: "Antigravity",
                name: "Antigravity".into(),
                status: AgentStatus::Working,
                cwd: "/work/a".into(),
                source: AgentSource::Tab {
                    tab_index: 0,
                    tab_title: "a".into(),
                },
            },
            AgentEntry {
                pid: 200,
                kind: "Claude",
                name: "Claude".into(),
                status: AgentStatus::Working,
                cwd: "/work/a".into(),
                source: AgentSource::Tab {
                    tab_index: 1,
                    tab_title: "a".into(),
                },
            },
        ];

        // Exact PID match picks entry 1 even though both share /work/a
        let by_pid = PendingApproval {
            id: "1".into(),
            tool: "run_command".into(),
            project: "a".into(),
            cwd: "/work/a".into(),
            command: "ssh -V".into(),
            reason: "".into(),
            ancestor_pids: vec![999, 200],
        };
        assert_eq!(match_approval_to_agent(&by_pid, &entries), Some(1));

        // Fallback to cwd when PIDs don't match
        let by_cwd = PendingApproval {
            id: "2".into(),
            tool: "run_command".into(),
            project: "a".into(),
            cwd: "/work/a/".into(),
            command: "ssh -V".into(),
            reason: "".into(),
            ancestor_pids: vec![555],
        };
        assert_eq!(match_approval_to_agent(&by_cwd, &entries), Some(0));

        // Unmatched returns None
        let unmatched = PendingApproval {
            id: "3".into(),
            tool: "run_command".into(),
            project: "other".into(),
            cwd: "/work/other".into(),
            command: "ssh -V".into(),
            reason: "".into(),
            ancestor_pids: vec![],
        };
        assert_eq!(match_approval_to_agent(&unmatched, &entries), None);
    }

    #[test]
    fn rejects_missing_id_or_invalid_json() {
        assert!(parse_approval_json_line("").is_none());
        assert!(parse_approval_json_line("{}").is_none());
        assert!(parse_approval_json_line(r#"{"id":""}"#).is_none());
    }

    #[test]
    fn unix_socket_resolves_and_dismisses_on_disconnect() {
        let sock = PathBuf::from(format!(
            "/tmp/itsadri-approvals-test-{}.sock",
            std::process::id()
        ));
        let (tx, rx) = mpsc::channel();
        let server = ApprovalServer::start_at(sock.clone(), move |ev| {
            let _ = tx.send(ev);
        })
        .expect("server should start");

        // 1. Resolve from server side (user clicks Approve in UI)
        {
            let mut client = UnixStream::connect(&sock).expect("connect");
            client
                .write_all(
                    br#"{"id":"a1","tool":"run_command","project":"demo","command":"git push"}"#,
                )
                .unwrap();
            client.write_all(b"\n").unwrap();
            client.flush().unwrap();

            let ev = rx.recv_timeout(Duration::from_secs(2)).expect("requested");
            assert!(matches!(ev, ApprovalEvent::Requested(ref p) if p.id == "a1"));

            assert!(server.resolve("a1", ApprovalDecision::Allow));
            let mut reply = String::new();
            client.read_to_string(&mut reply).unwrap();
            assert_eq!(reply.trim(), "allow");
        }

        // 2. Dismiss when client disconnects (user approved on phone via ntfy)
        {
            let mut client = UnixStream::connect(&sock).expect("connect");
            client
                .write_all(
                    br#"{"id":"a2","tool":"run_command","project":"demo","command":"rm -rf tmp"}"#,
                )
                .unwrap();
            client.write_all(b"\n").unwrap();
            client.flush().unwrap();

            let ev = rx.recv_timeout(Duration::from_secs(2)).expect("requested");
            assert!(matches!(ev, ApprovalEvent::Requested(ref p) if p.id == "a2"));
            drop(client);

            let ev = rx.recv_timeout(Duration::from_secs(2)).expect("dismissed");
            assert_eq!(ev, ApprovalEvent::Dismissed("a2".to_string()));
        }

        drop(server);
        assert!(!sock.exists());
    }
}
