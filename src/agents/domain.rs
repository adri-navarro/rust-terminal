//! Pure domain model and classification logic for running AI agents.

use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum AgentStatus {
    /// Agent is blocked mid-task waiting for a human response, approval, or choice.
    Waiting,
    /// Agent finished its job and is sitting idle at the prompt.
    Done,
    /// Agent is actively executing, streaming output, or thinking.
    Working,
}

impl AgentStatus {
    pub fn label(self) -> &'static str {
        match self {
            AgentStatus::Waiting => "Waiting",
            AgentStatus::Done => "Done",
            AgentStatus::Working => "Working",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentFilter {
    All,
    Waiting,
    Done,
    Working,
}

impl AgentFilter {
    pub const ALL: [AgentFilter; 4] = [
        AgentFilter::All,
        AgentFilter::Waiting,
        AgentFilter::Done,
        AgentFilter::Working,
    ];

    pub fn label(self) -> &'static str {
        match self {
            AgentFilter::All => "All",
            AgentFilter::Waiting => "Waiting",
            AgentFilter::Done => "Done",
            AgentFilter::Working => "Working",
        }
    }

    pub fn matches(self, status: AgentStatus) -> bool {
        match self {
            AgentFilter::All => true,
            AgentFilter::Waiting => status == AgentStatus::Waiting,
            AgentFilter::Done => status == AgentStatus::Done,
            AgentFilter::Working => status == AgentStatus::Working,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentSource {
    /// Running inside a tab of this terminal (clickable to focus that tab).
    Tab { tab_index: usize, tab_title: String },
    /// Running in another terminal or process outside this window.
    External,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentEntry {
    pub pid: u32,
    pub kind: &'static str,
    pub name: String,
    pub status: AgentStatus,
    pub cwd: String,
    pub source: AgentSource,
}

/// Snapshot of an open terminal tab passed to the background scanner.
#[derive(Debug, Clone)]
pub struct TabProbeInput {
    pub tab_index: usize,
    pub title: String,
    pub cwd: String,
    pub shell_pid: Option<u32>,
    pub has_bell: bool,
    pub last_output_elapsed_secs: f64,
    pub screen_tail: String,
    pub last_notification: Option<String>,
}

const RUNTIME_BINS: &[&str] = &[
    "node", "nodejs", "bun", "deno", "python", "python3", "python3.11", "python3.12",
    "python3.13", "npx", "uv", "uvx", "ruby", "tsx", "ts-node",
];

fn basename(token: &str) -> &str {
    let trimmed = token.trim_matches(|c| c == '"' || c == '\'');
    trimmed.rsplit('/').next().unwrap_or(trimmed)
}

fn match_agent_bin(bin_name: &str) -> Option<&'static str> {
    let lower = bin_name.to_ascii_lowercase();
    match lower.as_str() {
        "claude" | "claude-code" => Some("Claude"),
        "codex" => Some("Codex"),
        "gemini" | "gemini-cli" => Some("Gemini"),
        "opencode" => Some("OpenCode"),
        "aider" => Some("Aider"),
        "agy" | "antigravity" | "antigravity-cli" => Some("Antigravity"),
        "amp" => Some("Amp"),
        "goose" => Some("Goose"),
        "cline" => Some("Cline"),
        "kiro-cli" => Some("Kiro"),
        _ => None,
    }
}

/// Identifies a known CLI AI agent from its process command line (`args`).
///
/// Ignores Electron/desktop GUI app bundles and helper processes so only real
/// coding agent CLI sessions are reported.
pub fn identify_agent_kind(args: &str) -> Option<&'static str> {
    let trimmed = args.trim();
    if trimmed.is_empty() {
        return None;
    }

    // Skip desktop GUI app bundles / Electron helpers / crashpad / language servers
    if trimmed.contains(".app/Contents/")
        || trimmed.contains("--type=renderer")
        || trimmed.contains("--type=gpu-process")
        || trimmed.contains("--type=utility")
        || trimmed.contains("crashpad")
        || trimmed.contains("itsadri-terminal")
    {
        return None;
    }

    let mut parts = trimmed.split_whitespace();
    let first = parts.next()?;
    let first_base = basename(first);

    // Direct binary match (e.g. `claude`, `/usr/local/bin/codex`, `opencode`)
    if let Some(kind) = match_agent_bin(first_base) {
        return Some(kind);
    }

    // Runtime-hosted CLI agent (e.g. `node /opt/homebrew/bin/claude`, `python3 .../aider`)
    let first_lower = first_base.to_ascii_lowercase();
    if RUNTIME_BINS.contains(&first_lower.as_str()) {
        for tok in parts.take(4) {
            if tok.starts_with('-') {
                continue;
            }
            let base = basename(tok);
            if let Some(kind) = match_agent_bin(base) {
                return Some(kind);
            }
            let lower = tok.to_ascii_lowercase();
            if lower.contains("@anthropic-ai/claude-code") || lower.contains("claude-code/cli") {
                return Some("Claude");
            }
            if lower.contains("@openai/codex") {
                return Some("Codex");
            }
            if lower.contains("@google/gemini-cli") {
                return Some("Gemini");
            }
            if lower.contains("opencode") && !lower.contains("node_modules/.bin") {
                return Some("OpenCode");
            }
            // Only inspect the primary script/package argument, not trailing file paths
            break;
        }
    }

    None
}

/// Determines whether an in-terminal agent tab is Working, Waiting for a human response
/// (approval / question / choice), or Done (finished its turn and sitting idle at prompt).
pub fn detect_tab_status(
    _has_bell: bool,
    last_output_elapsed_secs: f64,
    screen_tail: &str,
    last_notification: Option<&str>,
    cpu_active: bool,
) -> AgentStatus {
    // Active recent PTY streaming almost always means the agent is outputting or animating a spinner.
    if last_output_elapsed_secs < 1.5 {
        return AgentStatus::Working;
    }

    let tail_lower = screen_tail.to_ascii_lowercase();
    let notif_lower = last_notification
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();

    // Explicit active-work spinner or status cues on the screen
    let has_spinner_char = screen_tail
        .chars()
        .any(|c| ('\u{2800}'..='\u{28FF}').contains(&c)); // Braille spinner chars ⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏
    let has_working_cue = has_spinner_char
        || tail_lower.contains("esc to interrupt")
        || tail_lower.contains("ctrl+c to cancel")
        || tail_lower.contains("thinking…")
        || tail_lower.contains("thinking...")
        || tail_lower.contains("working…")
        || tail_lower.contains("working...");

    // Explicit interactive prompt / approval / question cues from OSC notification
    let notif_waiting_cue = !notif_lower.is_empty()
        && (notif_lower.contains("permission")
            || notif_lower.contains("approve")
            || notif_lower.contains("approval")
            || notif_lower.contains("waiting for")
            || notif_lower.contains("needs your input")
            || notif_lower.contains("requires confirmation")
            || notif_lower.contains("question"));

    // Explicit waiting / approval / human-prompt cues on the terminal screen
    let has_numbered_choice = tail_lower.lines().any(|line| {
        let l = line.trim_start();
        l.starts_with("❯ 1.")
            || l.starts_with("> 1.")
            || l.starts_with("1. yes")
            || l.starts_with("❯ yes")
    });
    let has_waiting_cue = notif_waiting_cue
        || has_numbered_choice
        || tail_lower.contains("(y/n)")
        || tail_lower.contains("[y/n]")
        || tail_lower.contains("(y/n/a)")
        || tail_lower.contains("[y/n/a]")
        || tail_lower.contains("do you want to")
        || tail_lower.contains("would you like to")
        || tail_lower.contains("yes, allow")
        || tail_lower.contains("allow once")
        || tail_lower.contains("allow for this session")
        || tail_lower.contains("allow always")
        || tail_lower.contains("approve")
        || tail_lower.contains("press enter")
        || tail_lower.contains("enter to select")
        || tail_lower.contains("enter to confirm")
        || tail_lower.contains("esc to cancel")
        || tail_lower.contains("waiting for your")
        || tail_lower.contains("waiting for input")
        || tail_lower.contains("waiting for approval")
        || tail_lower.contains("waiting for response");

    if has_waiting_cue && !has_working_cue {
        return AgentStatus::Waiting;
    }

    if has_working_cue || cpu_active {
        return AgentStatus::Working;
    }

    // Quiet for >= 1.5s, CPU idle, and no interactive approval/question prompt -> finished / idle.
    AgentStatus::Done
}

/// Determines whether an external (non-tab) agent process is Working or Done (idle).
///
/// Without PTY screen access, an external process blocked on stdin cannot be distinguished
/// between an approval prompt and an idle prompt, so idle external agents report `Done`.
pub fn detect_external_status(
    cpu_pct: f32,
    state: char,
    descendant_active: bool,
) -> AgentStatus {
    if state == 'R' || cpu_pct >= 2.0 || descendant_active {
        AgentStatus::Working
    } else {
        AgentStatus::Done
    }
}

/// Shortens a filesystem path by replacing the home directory prefix with `~`.
pub fn shorten_cwd(cwd: &str, home: Option<&Path>) -> String {
    if cwd.is_empty() {
        return "~".to_string();
    }
    if let Some(h) = home {
        let p = Path::new(cwd);
        if let Ok(rel) = p.strip_prefix(h) {
            let rel_s = rel.to_string_lossy();
            if rel_s.is_empty() {
                return "~".to_string();
            }
            return format!("~/{rel_s}");
        }
    }
    cwd.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifies_cli_agents_and_ignores_gui_helpers() {
        assert_eq!(identify_agent_kind("claude"), Some("Claude"));
        assert_eq!(
            identify_agent_kind("node /opt/homebrew/bin/claude --resume"),
            Some("Claude")
        );
        assert_eq!(
            identify_agent_kind("node /usr/local/lib/node_modules/@anthropic-ai/claude-code/cli.js"),
            Some("Claude")
        );
        assert_eq!(identify_agent_kind("/usr/local/bin/codex"), Some("Codex"));
        assert_eq!(identify_agent_kind("node /usr/bin/gemini"), Some("Gemini"));
        assert_eq!(identify_agent_kind("opencode"), Some("OpenCode"));
        assert_eq!(identify_agent_kind("python3 /Users/a/.local/bin/aider"), Some("Aider"));
        assert_eq!(identify_agent_kind("agy"), Some("Antigravity"));

        // Must NOT match desktop apps, editors, or grep
        assert_eq!(
            identify_agent_kind("/Applications/Claude.app/Contents/MacOS/Claude"),
            None
        );
        assert_eq!(identify_agent_kind("vim claude.md"), None);
        assert_eq!(identify_agent_kind("rg claude src/"), None);
        assert_eq!(identify_agent_kind("zsh"), None);
    }

    #[test]
    fn tab_status_distinguishes_working_waiting_and_done() {
        assert_eq!(
            detect_tab_status(false, 0.3, "", None, false),
            AgentStatus::Working
        );
        assert_eq!(
            detect_tab_status(false, 5.0, "⠋ Thinking... (esc to interrupt)", None, false),
            AgentStatus::Working
        );
        assert_eq!(
            detect_tab_status(true, 3.0, "Do you want to proceed? (y/n)", None, false),
            AgentStatus::Waiting
        );
        assert_eq!(
            detect_tab_status(false, 3.0, "❯ 1. Yes\n  2. No", None, false),
            AgentStatus::Waiting
        );
        assert_eq!(
            detect_tab_status(
                false,
                4.0,
                "❯ ",
                Some("Claude needs your permission to run bash"),
                false
            ),
            AgentStatus::Waiting
        );
        // Idle at prompt (even with a completion bell or "Task completed" notification) -> Done
        assert_eq!(
            detect_tab_status(false, 4.0, "❯ ", None, false),
            AgentStatus::Done
        );
        assert_eq!(
            detect_tab_status(true, 4.0, "All tests passed.\n❯ ", Some("Task completed"), false),
            AgentStatus::Done
        );
        assert_eq!(
            detect_tab_status(false, 4.0, "Running cargo test", None, true),
            AgentStatus::Working
        );
    }

    #[test]
    fn external_status_uses_cpu_state_and_descendants() {
        assert_eq!(detect_external_status(0.1, 'S', false), AgentStatus::Done);
        assert_eq!(detect_external_status(5.0, 'S', false), AgentStatus::Working);
        assert_eq!(detect_external_status(0.0, 'R', false), AgentStatus::Working);
        assert_eq!(detect_external_status(0.2, 'S', true), AgentStatus::Working);
    }

    #[test]
    fn filter_matches_expected_statuses() {
        assert!(AgentFilter::All.matches(AgentStatus::Waiting));
        assert!(AgentFilter::All.matches(AgentStatus::Done));
        assert!(AgentFilter::All.matches(AgentStatus::Working));
        assert!(AgentFilter::Waiting.matches(AgentStatus::Waiting));
        assert!(!AgentFilter::Waiting.matches(AgentStatus::Done));
        assert!(!AgentFilter::Waiting.matches(AgentStatus::Working));
        assert!(AgentFilter::Done.matches(AgentStatus::Done));
        assert!(!AgentFilter::Done.matches(AgentStatus::Waiting));
        assert!(!AgentFilter::Done.matches(AgentStatus::Working));
        assert!(AgentFilter::Working.matches(AgentStatus::Working));
        assert!(!AgentFilter::Working.matches(AgentStatus::Waiting));
        assert!(!AgentFilter::Working.matches(AgentStatus::Done));
    }

    #[test]
    fn shorten_cwd_replaces_home_prefix() {
        let home = Path::new("/Users/adri");
        assert_eq!(shorten_cwd("/Users/adri", Some(home)), "~");
        assert_eq!(
            shorten_cwd("/Users/adri/StudioProjects/rust-terminal", Some(home)),
            "~/StudioProjects/rust-terminal"
        );
        assert_eq!(shorten_cwd("/tmp/work", Some(home)), "/tmp/work");
        assert_eq!(shorten_cwd("", Some(home)), "~");
    }
}
