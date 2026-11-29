//! Pure domain model and classification logic for running AI agents.

use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum AgentStatus {
    /// Agent is waiting for a human response / approval / next prompt.
    Waiting,
    /// Agent is actively executing, streaming output, or thinking.
    Working,
}

impl AgentStatus {
    pub fn label(self) -> &'static str {
        match self {
            AgentStatus::Waiting => "Waiting",
            AgentStatus::Working => "Working",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentFilter {
    All,
    Waiting,
    Working,
}

impl AgentFilter {
    pub const ALL: [AgentFilter; 3] = [
        AgentFilter::All,
        AgentFilter::Waiting,
        AgentFilter::Working,
    ];

    pub fn label(self) -> &'static str {
        match self {
            AgentFilter::All => "All",
            AgentFilter::Waiting => "Waiting",
            AgentFilter::Working => "Working",
        }
    }

    pub fn matches(self, status: AgentStatus) -> bool {
        match self {
            AgentFilter::All => true,
            AgentFilter::Waiting => status == AgentStatus::Waiting,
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

/// Determines whether an in-terminal agent tab is Working or Waiting for human input.
pub fn detect_tab_status(
    has_bell: bool,
    last_output_elapsed_secs: f64,
    screen_tail: &str,
    cpu_active: bool,
) -> AgentStatus {
    // Active recent PTY streaming almost always means the agent is outputting or animating a spinner.
    if last_output_elapsed_secs < 1.5 {
        return AgentStatus::Working;
    }

    let tail_lower = screen_tail.to_ascii_lowercase();

    // Explicit waiting / approval / human-prompt cues on the terminal screen
    let has_waiting_cue = has_bell
        || tail_lower.contains("(y/n)")
        || tail_lower.contains("[y/n]")
        || tail_lower.contains("do you want to")
        || tail_lower.contains("yes, allow")
        || tail_lower.contains("allow once")
        || tail_lower.contains("approve")
        || tail_lower.contains("press enter")
        || tail_lower.contains("enter to select")
        || tail_lower.contains("waiting for");

    // Explicit active-work spinner or status cues on the screen
    let has_spinner_char = screen_tail
        .chars()
        .any(|c| ('\u{2800}'..='\u{28FF}').contains(&c)); // Braille spinner chars ⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏
    let has_working_cue = has_spinner_char
        || tail_lower.contains("esc to interrupt")
        || tail_lower.contains("ctrl+c to cancel")
        || tail_lower.contains("thinking…")
        || tail_lower.contains("thinking...");

    if has_waiting_cue && !has_working_cue {
        return AgentStatus::Waiting;
    }

    if has_working_cue || cpu_active {
        return AgentStatus::Working;
    }

    // Quiet for >= 1.5s and CPU is idle -> sitting at prompt waiting for human response.
    AgentStatus::Waiting
}

/// Determines whether an external (non-tab) agent process is Working or Waiting.
pub fn detect_external_status(
    cpu_pct: f32,
    state: char,
    descendant_active: bool,
) -> AgentStatus {
    if state == 'R' || cpu_pct >= 2.0 || descendant_active {
        AgentStatus::Working
    } else {
        AgentStatus::Waiting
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
    fn tab_status_distinguishes_working_and_waiting() {
        assert_eq!(detect_tab_status(false, 0.3, "", false), AgentStatus::Working);
        assert_eq!(
            detect_tab_status(false, 5.0, "⠋ Thinking... (esc to interrupt)", false),
            AgentStatus::Working
        );
        assert_eq!(
            detect_tab_status(true, 3.0, "Do you want to proceed? (y/n)", false),
            AgentStatus::Waiting
        );
        assert_eq!(
            detect_tab_status(false, 4.0, "❯ ", false),
            AgentStatus::Waiting
        );
        assert_eq!(
            detect_tab_status(false, 4.0, "Running cargo test", true),
            AgentStatus::Working
        );
    }

    #[test]
    fn external_status_uses_cpu_state_and_descendants() {
        assert_eq!(detect_external_status(0.1, 'S', false), AgentStatus::Waiting);
        assert_eq!(detect_external_status(5.0, 'S', false), AgentStatus::Working);
        assert_eq!(detect_external_status(0.0, 'R', false), AgentStatus::Working);
        assert_eq!(detect_external_status(0.2, 'S', true), AgentStatus::Working);
    }

    #[test]
    fn filter_matches_expected_statuses() {
        assert!(AgentFilter::All.matches(AgentStatus::Waiting));
        assert!(AgentFilter::All.matches(AgentStatus::Working));
        assert!(AgentFilter::Waiting.matches(AgentStatus::Waiting));
        assert!(!AgentFilter::Waiting.matches(AgentStatus::Working));
        assert!(AgentFilter::Working.matches(AgentStatus::Working));
        assert!(!AgentFilter::Working.matches(AgentStatus::Waiting));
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
