//! Cross-platform process scanner for live AI agents (macOS `ps` + `lsof`, Linux `/proc`).

use super::domain::{
    AgentEntry, AgentSource, TabProbeInput, detect_external_status,
    detect_tab_status, identify_agent_kind,
};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone)]
struct ProcRow {
    pid: u32,
    ppid: u32,
    cpu_pct: f32,
    state: char,
    args: String,
}

/// Scans running AI agents across open terminal tabs and external processes on the machine.
pub fn scan_agents(tabs: &[TabProbeInput]) -> Vec<AgentEntry> {
    let procs = read_process_table();
    if procs.is_empty() {
        return Vec::new();
    }

    let mut by_pid: HashMap<u32, &ProcRow> = HashMap::with_capacity(procs.len());
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    for p in &procs {
        by_pid.insert(p.pid, p);
        children.entry(p.ppid).or_default().push(p.pid);
    }

    let tab_by_shell_pid: HashMap<u32, &TabProbeInput> = tabs
        .iter()
        .filter_map(|t| t.shell_pid.map(|pid| (pid, t)))
        .collect();

    // First pass: find all processes that look like CLI AI agents.
    let mut candidate_pids: Vec<(u32, &'static str)> = Vec::new();
    let mut candidate_set: HashSet<u32> = HashSet::new();
    for p in &procs {
        if let Some(kind) = identify_agent_kind(&p.args) {
            candidate_pids.push((p.pid, kind));
            candidate_set.insert(p.pid);
        }
    }

    // Filter out child processes whose ancestor is already a detected agent (avoid duplicates).
    let mut primary_agents: Vec<(u32, &'static str)> = Vec::new();
    for (pid, kind) in candidate_pids {
        if has_ancestor_in(pid, &by_pid, &candidate_set) {
            continue;
        }
        primary_agents.push((pid, kind));
    }

    if primary_agents.is_empty() {
        return Vec::new();
    }

    // Batch-resolve CWDs for only the detected agent PIDs.
    let pids_only: Vec<u32> = primary_agents.iter().map(|(pid, _)| *pid).collect();
    let cwd_map = read_cwds_for_pids(&pids_only);

    let mut entries: Vec<AgentEntry> = Vec::with_capacity(primary_agents.len());
    for (pid, kind) in primary_agents {
        let Some(proc_row) = by_pid.get(&pid) else {
            continue;
        };
        let desc_active = has_active_descendant(pid, &by_pid, &children);
        let proc_cwd = cwd_map.get(&pid).cloned().unwrap_or_default();

        // Check if this agent is running inside one of our terminal tabs.
        let matched_tab = find_ancestor_tab(pid, &by_pid, &tab_by_shell_pid);

        if let Some(tab) = matched_tab {
            let cpu_active = proc_row.state == 'R' || proc_row.cpu_pct >= 2.0 || desc_active;
            let status = detect_tab_status(
                tab.has_bell,
                tab.last_output_elapsed_secs,
                &tab.screen_tail,
                tab.last_notification.as_deref(),
                cpu_active,
            );
            let cwd = if !proc_cwd.is_empty() {
                proc_cwd
            } else {
                tab.cwd.clone()
            };
            entries.push(AgentEntry {
                pid,
                kind,
                name: kind.to_string(),
                status,
                cwd,
                source: AgentSource::Tab {
                    tab_index: tab.tab_index,
                    tab_title: tab.title.clone(),
                },
            });
        } else {
            let status = detect_external_status(proc_row.cpu_pct, proc_row.state, desc_active);
            entries.push(AgentEntry {
                pid,
                kind,
                name: kind.to_string(),
                status,
                cwd: proc_cwd,
                source: AgentSource::External,
            });
        }
    }

    // Sort: Waiting first (needs human attention), then Working; in-app tabs before external.
    entries.sort_by(|a, b| {
        let src_rank = |s: &AgentSource| match s {
            AgentSource::Tab { tab_index, .. } => (0u8, *tab_index),
            AgentSource::External => (1u8, usize::MAX),
        };
        a.status
            .cmp(&b.status)
            .then_with(|| src_rank(&a.source).cmp(&src_rank(&b.source)))
            .then_with(|| a.kind.cmp(b.kind))
            .then_with(|| a.cwd.cmp(&b.cwd))
            .then_with(|| a.pid.cmp(&b.pid))
    });

    entries
}

fn has_ancestor_in(
    pid: u32,
    by_pid: &HashMap<u32, &ProcRow>,
    set: &HashSet<u32>,
) -> bool {
    let mut cur = pid;
    for _ in 0..32 {
        let Some(row) = by_pid.get(&cur) else {
            break;
        };
        let ppid = row.ppid;
        if ppid == 0 || ppid == cur {
            break;
        }
        if set.contains(&ppid) {
            return true;
        }
        cur = ppid;
    }
    false
}

fn find_ancestor_tab<'a>(
    pid: u32,
    by_pid: &HashMap<u32, &ProcRow>,
    tab_by_shell_pid: &HashMap<u32, &'a TabProbeInput>,
) -> Option<&'a TabProbeInput> {
    if let Some(t) = tab_by_shell_pid.get(&pid) {
        return Some(*t);
    }
    let mut cur = pid;
    for _ in 0..32 {
        let Some(row) = by_pid.get(&cur) else {
            break;
        };
        let ppid = row.ppid;
        if ppid == 0 || ppid == cur {
            break;
        }
        if let Some(t) = tab_by_shell_pid.get(&ppid) {
            return Some(*t);
        }
        cur = ppid;
    }
    None
}

fn has_active_descendant(
    root_pid: u32,
    by_pid: &HashMap<u32, &ProcRow>,
    children: &HashMap<u32, Vec<u32>>,
) -> bool {
    let mut stack: Vec<u32> = children.get(&root_pid).cloned().unwrap_or_default();
    let mut visited = 0usize;
    while let Some(cid) = stack.pop() {
        visited += 1;
        if visited > 64 {
            break;
        }
        if let Some(row) = by_pid.get(&cid) {
            if row.state == 'R' || row.cpu_pct >= 1.5 {
                return true;
            }
        }
        if let Some(grand) = children.get(&cid) {
            stack.extend_from_slice(grand);
        }
    }
    false
}

#[cfg(target_os = "macos")]
fn read_process_table() -> Vec<ProcRow> {
    use std::process::Command;
    let Ok(out) = Command::new("/bin/ps")
        .args(["-axo", "pid=,ppid=,pcpu=,stat=,args="])
        .env("LC_ALL", "C")
        .output()
    else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&out.stdout);
    text.lines().filter_map(parse_ps_row).collect()
}

#[cfg(target_os = "macos")]
fn read_cwds_for_pids(pids: &[u32]) -> HashMap<u32, String> {
    use std::process::Command;
    let mut map = HashMap::new();
    if pids.is_empty() {
        return map;
    }
    let pid_list = pids
        .iter()
        .map(|p| p.to_string())
        .collect::<Vec<_>>()
        .join(",");
    let Ok(out) = Command::new("/usr/sbin/lsof")
        .args(["-a", "-d", "cwd", "-Fn", "-p", &pid_list])
        .env("LC_ALL", "C")
        .output()
    else {
        return map;
    };
    let text = String::from_utf8_lossy(&out.stdout);
    parse_lsof_cwd_output(&text, &mut map);
    map
}

#[cfg(target_os = "linux")]
fn read_process_table() -> Vec<ProcRow> {
    use std::fs;
    let Ok(entries) = fs::read_dir("/proc") else {
        return Vec::new();
    };
    let mut rows = Vec::new();
    for entry in entries.flatten() {
        let fname = entry.file_name();
        let Some(pid_str) = fname.to_str() else {
            continue;
        };
        let Ok(pid) = pid_str.parse::<u32>() else {
            continue;
        };
        let path = entry.path();
        let Ok(stat_text) = fs::read_to_string(path.join("stat")) else {
            continue;
        };
        let Some(close_p) = stat_text.rfind(')') else {
            continue;
        };
        if close_p + 2 >= stat_text.len() {
            continue;
        }
        let fields: Vec<&str> = stat_text[close_p + 2..].split_whitespace().collect();
        if fields.len() < 4 {
            continue;
        }
        let state = fields[0].chars().next().unwrap_or('?');
        let ppid = fields[1].parse::<u32>().unwrap_or(0);
        let cmdline = fs::read(path.join("cmdline")).unwrap_or_default();
        let args = if cmdline.is_empty() {
            String::new()
        } else {
            cmdline
                .split(|&b| b == 0)
                .filter(|s| !s.is_empty())
                .map(|s| String::from_utf8_lossy(s).into_owned())
                .collect::<Vec<_>>()
                .join(" ")
        };
        if args.is_empty() {
            continue;
        }
        rows.push(ProcRow {
            pid,
            ppid,
            cpu_pct: if state == 'R' { 10.0 } else { 0.0 },
            state,
            args,
        });
    }
    rows
}

#[cfg(target_os = "linux")]
fn read_cwds_for_pids(pids: &[u32]) -> HashMap<u32, String> {
    let mut map = HashMap::new();
    for &pid in pids {
        if let Ok(path) = std::fs::read_link(format!("/proc/{pid}/cwd")) {
            map.insert(pid, path.to_string_lossy().into_owned());
        }
    }
    map
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn read_process_table() -> Vec<ProcRow> {
    Vec::new()
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn read_cwds_for_pids(_pids: &[u32]) -> HashMap<u32, String> {
    HashMap::new()
}

#[allow(dead_code)]
fn next_tok(s: &str) -> Option<(&str, &str)> {
    let s = s.trim_start();
    if s.is_empty() {
        return None;
    }
    let end = s.find(char::is_whitespace).unwrap_or(s.len());
    Some((&s[..end], &s[end..]))
}

#[allow(dead_code)]
fn parse_ps_row(line: &str) -> Option<ProcRow> {
    let (pid_s, rest) = next_tok(line)?;
    let (ppid_s, rest) = next_tok(rest)?;
    let (cpu_s, rest) = next_tok(rest)?;
    let (stat_s, rest) = next_tok(rest)?;
    let args = rest.trim();
    if args.is_empty() {
        return None;
    }
    Some(ProcRow {
        pid: pid_s.parse().ok()?,
        ppid: ppid_s.parse().ok()?,
        cpu_pct: cpu_s.replace(',', ".").parse().unwrap_or(0.0),
        state: stat_s.chars().next().unwrap_or('?'),
        args: args.to_string(),
    })
}

#[allow(dead_code)]
fn parse_lsof_cwd_output(text: &str, out: &mut HashMap<u32, String>) {
    let mut current_pid: Option<u32> = None;
    for line in text.lines() {
        if let Some(pid_s) = line.strip_prefix('p') {
            current_pid = pid_s.trim().parse::<u32>().ok();
        } else if let Some(path) = line.strip_prefix('n') {
            if let Some(pid) = current_pid {
                let path = path.trim();
                if !path.is_empty() {
                    out.insert(pid, path.to_string());
                }
            }
        }
    }
}

/// Gracefully stops an agent process by PID (`SIGTERM`, escalating to `SIGKILL` after ~1.5s).
///
/// Refuses to signal PIDs `<= 1` or the terminal's own PID. Treats already-exited
/// processes (`ESRCH`) as success.
pub fn stop_agent_pid(pid: u32) -> Result<(), String> {
    if pid <= 1 || pid == std::process::id() || pid > i32::MAX as u32 {
        return Err(format!("Refusing to stop protected PID {pid}"));
    }

    #[cfg(unix)]
    {
        use std::thread;
        use std::time::Duration;

        let raw_pid = pid as i32;
        let res = unsafe { libc::kill(raw_pid, libc::SIGTERM) };
        if res != 0 {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::ESRCH) {
                return Ok(());
            }
            return Err(format!("SIGTERM failed for PID {pid}: {err}"));
        }

        // Wait up to ~1.5s for graceful exit before escalating to SIGKILL.
        for _ in 0..20 {
            thread::sleep(Duration::from_millis(75));
            let alive = unsafe { libc::kill(raw_pid, 0) };
            if alive != 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH) {
                return Ok(());
            }
        }

        let res = unsafe { libc::kill(raw_pid, libc::SIGKILL) };
        if res != 0 {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::ESRCH) {
                return Ok(());
            }
            return Err(format!("SIGKILL failed for PID {pid}: {err}"));
        }

        for _ in 0..5 {
            thread::sleep(Duration::from_millis(50));
            let alive = unsafe { libc::kill(raw_pid, 0) };
            if alive != 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH) {
                break;
            }
        }

        Ok(())
    }

    #[cfg(not(unix))]
    {
        Err("Stopping agents is not supported on this platform".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stop_agent_pid_rejects_protected_pids() {
        assert!(stop_agent_pid(0).is_err());
        assert!(stop_agent_pid(1).is_err());
        assert!(stop_agent_pid(std::process::id()).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn stop_agent_pid_terminates_spawned_child() {
        let mut child = std::process::Command::new("/bin/sleep")
            .arg("30")
            .spawn()
            .expect("spawn sleep");
        let pid = child.id();
        assert!(stop_agent_pid(pid).is_ok());
        let status = child.wait().expect("wait child");
        assert!(!status.success());
    }

    #[test]
    fn parses_ps_row_with_args() {
        let row = parse_ps_row("  1234   500   3.4 S+   node /opt/homebrew/bin/claude --resume")
            .unwrap();
        assert_eq!(row.pid, 1234);
        assert_eq!(row.ppid, 500);
        assert!((row.cpu_pct - 3.4).abs() < 0.01);
        assert_eq!(row.state, 'S');
        assert_eq!(row.args, "node /opt/homebrew/bin/claude --resume");
    }

    #[test]
    fn parses_lsof_cwd_output() {
        let sample = "p1234\nfcwd\nn/Users/adri/StudioProjects/rust-terminal\np5678\nfcwd\nn/tmp/my project\n";
        let mut map = HashMap::new();
        parse_lsof_cwd_output(sample, &mut map);
        assert_eq!(
            map.get(&1234).map(String::as_str),
            Some("/Users/adri/StudioProjects/rust-terminal")
        );
        assert_eq!(map.get(&5678).map(String::as_str), Some("/tmp/my project"));
    }
}
