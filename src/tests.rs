use crate::completer::{Completer, CompletionKind, longest_common_prefix};
use crate::config::{Config, Rgb, Theme};
use crate::history::{HistoryStore, fuzzy_score};
use crate::shell::clamp_ghost;
use crate::shell::parser::{LogicalOp, parse_command_line};
use crate::terminal::grid::{ColorSpec, FLAG_BOLD, FLAG_DIM, FLAG_ITALIC, FLAG_UNDERLINE, TerminalGrid};
use crate::usage::{
    ScanCache, TimeRange, format_cost, format_tokens, parse_iso8601, scan_usage_from_home,
    scan_usage_from_home_cached,
};
use std::collections::HashMap;
use std::path::Path;

#[test]
fn test_parser_pipes_redirects_and_chains() {
    let aliases = HashMap::new();
    let parsed = parse_command_line(
        "echo 'hello world' | grep hello > out.txt && ls -la || echo failed",
        0,
        &aliases,
    )
    .expect("should parse");
    assert_eq!(parsed.items.len(), 3);
    assert_eq!(parsed.items[0].0, LogicalOp::Always);
    assert_eq!(parsed.items[0].1.commands.len(), 2);
    assert_eq!(parsed.items[0].1.commands[0].args, vec!["echo", "hello world"]);
    assert_eq!(parsed.items[0].1.commands[1].args, vec!["grep", "hello"]);
    assert_eq!(
        parsed.items[0].1.commands[1].stdout_file.as_deref(),
        Some("out.txt")
    );
    assert_eq!(parsed.items[1].0, LogicalOp::And);
    assert_eq!(parsed.items[2].0, LogicalOp::Or);
}

#[test]
fn test_parser_env_and_status_expansion() {
    let aliases = HashMap::new();
    unsafe {
        std::env::set_var("ITSADRI_TEST_VAR", "rust_rules");
    }
    let parsed = parse_command_line("echo \"$ITSADRI_TEST_VAR\" $? '$ITSADRI_TEST_VAR'", 42, &aliases)
        .expect("should parse");
    let args = &parsed.items[0].1.commands[0].args;
    assert_eq!(args, &vec!["echo", "rust_rules", "42", "$ITSADRI_TEST_VAR"]);
}

#[test]
fn test_fuzzy_matcher_ranks_substring_above_scattered() {
    let (s1, idx1) = fuzzy_score("cargo build --release", "build").expect("match");
    let (s2, _) = fuzzy_score("git branch -u origin/old", "build").expect("match");
    assert!(s1 > s2);
    assert_eq!(idx1, vec![6, 7, 8, 9, 10]);
}

#[test]
fn test_history_prefix_autosuggestion() {
    let tmp = std::env::temp_dir().join("itsadri_test_history.tsv");
    let _ = std::fs::remove_file(&tmp);
    let mut store = HistoryStore::with_path(tmp.clone());
    store.add("git status --short");
    store.add("git switch main");
    assert_eq!(store.suggest_prefix("git s"), Some("git switch main"));
    assert_eq!(store.suggest_prefix("git st"), Some("git status --short"));
    let _ = std::fs::remove_file(&tmp);
}

#[test]
fn test_completer_builtins_and_lcp() {
    let mut completer = Completer::new();
    let aliases = HashMap::new();
    let (start, items) = completer.complete("hist", 4, Path::new("."), &aliases);
    assert_eq!(start, 0);
    assert!(items.iter().any(|i| i.label == "history" && i.kind == CompletionKind::Builtin));

    let (_, items2) = completer.complete("ex", 2, Path::new("."), &aliases);
    let lcp = longest_common_prefix(&items2);
    assert!(lcp.starts_with("ex"));
}

#[test]
fn test_completer_dotdot_appends_slash() {
    let mut completer = Completer::new();
    let aliases = HashMap::new();

    // Bare ".." in command position
    let (start, items) = completer.complete("..", 2, Path::new("."), &aliases);
    assert_eq!(start, 0);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].insert, "../");
    assert_eq!(items[0].label, "../");
    assert_eq!(items[0].kind, CompletionKind::Dir);

    // Argument position: "cd .."
    let (start, items) = completer.complete("cd ..", 5, Path::new("."), &aliases);
    assert_eq!(start, 3);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].insert, "../");
    assert_eq!(items[0].kind, CompletionKind::Dir);

    // Chained parent traversal: "cd ../.."
    let (start, items) = completer.complete("cd ../..", 8, Path::new("."), &aliases);
    assert_eq!(start, 3);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].insert, "../../");
    assert_eq!(items[0].kind, CompletionKind::Dir);
}

#[test]
fn test_terminal_grid_vte_sgr_and_osc777() {
    let mut grid = TerminalGrid::new(40, 10, 100);
    let mut parser = vte::Parser::new();

    // Styled text + OSC 7 CWD + OSC 777 git + OSC 777 completion popup
    let seq = b"\x1b[1;3;38;2;255;100;50mHi\x1b[0m\x1b]7;file://localhost/tmp\x07\x1b]777;git;main\x07\x1b]777;comp_open;1;DIR:src/|FILE:Cargo.toml\x07";
    parser.advance(&mut grid, seq);

    assert_eq!(grid.cells[0][0].ch, 'H');
    assert_eq!(grid.cells[0][1].ch, 'i');
    assert_eq!(grid.cells[0][0].flags & (FLAG_BOLD | FLAG_ITALIC), FLAG_BOLD | FLAG_ITALIC);
    assert_eq!(grid.cells[0][0].fg, ColorSpec::TrueColor(Rgb::new(255, 100, 50)));
    assert_eq!(grid.cwd, "/tmp");
    assert_eq!(grid.git_branch, "main");

    let popup = grid.completion_popup.as_ref().expect("popup should be open");
    assert_eq!(popup.selected, 1);
    assert_eq!(popup.items.len(), 2);
    assert_eq!(popup.items[0].kind, CompletionKind::Dir);
    assert_eq!(popup.items[0].label, "src/");
    assert_eq!(popup.items[1].kind, CompletionKind::File);
    assert_eq!(popup.items[1].label, "Cargo.toml");
}

#[test]
fn test_system_monitor_samples_cpu_ram_disks_and_processes() {
    let mut mon = crate::monitor::SystemMonitor::new();
    let snap = mon.sample(crate::monitor::ProcessSort::Memory);
    assert!(snap.memory.total_bytes > 0);
    assert!(snap.total_processes > 0);
    assert!(!snap.processes.is_empty());
    assert_eq!(crate::monitor::format_bytes(1024 * 1024 * 1024), "1.0 GiB");
}

#[test]
fn test_themes_and_default_config() {
    let cfg = Config::default();
    assert!(cfg.copy_on_select);
    let t = Theme::by_name(&cfg.theme);
    assert_eq!(t.name, "catppuccin-mocha");
    assert_eq!(Theme::next_name(t.name), "tokyo-night");
    let black = Theme::by_name("pure-black");
    assert_eq!(black.name, "pure-black");
    assert_eq!(black.bg, Rgb::new(0, 0, 0));
}


#[test]
fn test_usage_scan_cache_reuses_updates_and_evicts() {
    let tmp = std::env::temp_dir().join("itsadri_test_usage_cache_home");
    let _ = std::fs::remove_dir_all(&tmp);
    let claude_dir = tmp.join(".claude/projects/demo");
    std::fs::create_dir_all(&claude_dir).unwrap();
    let file = claude_dir.join("sess1.jsonl");
    let line1 = "{\"timestamp\":\"2026-11-23T19:00:00Z\",\"message\":{\"id\":\"msg_1\",\"model\":\"claude-sonnet-4-20250514\",\"usage\":{\"input_tokens\":1000,\"output_tokens\":200}}}\n";
    let line2 = "{\"timestamp\":\"2026-11-23T19:05:00Z\",\"message\":{\"id\":\"msg_2\",\"model\":\"claude-sonnet-4-20250514\",\"usage\":{\"input_tokens\":300,\"output_tokens\":100}}}\n";
    std::fs::write(&file, line1).unwrap();

    let mut cache = ScanCache::default();
    let first = scan_usage_from_home_cached(&tmp, &mut cache);
    let second = scan_usage_from_home_cached(&tmp, &mut cache);
    assert_eq!(cache.cached_files(), 1);
    assert_eq!(first.files_scanned, 1);
    assert_eq!(second.files_scanned, 1);
    let (a, b) = (first.snapshot(TimeRange::All), second.snapshot(TimeRange::All));
    assert_eq!(a.total.requests, 1);
    assert_eq!(a.total.total_tokens(), 1200);
    assert_eq!(b.total.requests, a.total.requests);
    assert_eq!(b.total.total_tokens(), a.total.total_tokens());
    assert_eq!(b.total.sessions, a.total.sessions);

    // Appending changes the file length, so the cached entry must be re-parsed.
    {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new().append(true).open(&file).unwrap();
        f.write_all(line2.as_bytes()).unwrap();
    }
    let third = scan_usage_from_home_cached(&tmp, &mut cache);
    let c = third.snapshot(TimeRange::All);
    assert_eq!(c.total.requests, 2);
    assert_eq!(c.total.total_tokens(), 1600);
    assert_eq!(cache.cached_files(), 1);

    // Deleting the file removes its events and evicts the cache entry.
    std::fs::remove_file(&file).unwrap();
    let fourth = scan_usage_from_home_cached(&tmp, &mut cache);
    assert_eq!(fourth.files_scanned, 0);
    assert_eq!(fourth.snapshot(TimeRange::All).total.requests, 0);
    assert_eq!(cache.cached_files(), 0);

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn test_usage_scan_cache_persists_to_disk_and_handles_parallel_batch() {
    let tmp = std::env::temp_dir().join("itsadri_test_usage_disk_cache");
    let _ = std::fs::remove_dir_all(&tmp);
    let claude_dir = tmp.join(".claude/projects/demo");
    std::fs::create_dir_all(&claude_dir).unwrap();

    // Create 6 files to exercise the parallel work-stealing path (> 2 misses).
    for i in 0..6 {
        let line = format!(
            "{{\"timestamp\":\"2026-11-23T19:0{i}:00Z\",\"message\":{{\"id\":\"msg_{i}\",\"model\":\"claude-sonnet-4-20250514\",\"usage\":{{\"input_tokens\":100,\"output_tokens\":50}}}}}}\n"
        );
        std::fs::write(claude_dir.join(format!("sess_{i}.jsonl")), line).unwrap();
    }

    let cache_file = tmp.join("usage-cache.bin");
    let mut cache = ScanCache::default();
    let first = scan_usage_from_home_cached(&tmp, &mut cache);
    assert_eq!(cache.cached_files(), 6);
    assert_eq!(first.snapshot(TimeRange::All).total.requests, 6);
    assert_eq!(first.snapshot(TimeRange::All).total.total_tokens(), 900);

    cache.save_to_disk(&cache_file);
    assert!(cache_file.is_file());

    // Reload into a brand-new ScanCache and verify identical results from disk cache.
    let mut reloaded = ScanCache::load_from_disk(&cache_file);
    assert_eq!(reloaded.cached_files(), 6);
    let second = scan_usage_from_home_cached(&tmp, &mut reloaded);
    assert_eq!(second.files_scanned, 6);
    assert_eq!(second.snapshot(TimeRange::All).total.requests, 6);
    assert_eq!(second.snapshot(TimeRange::All).total.total_tokens(), 900);

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn test_usage_scanner_detects_all_four_agents() {
    let tmp = std::env::temp_dir().join("itsadri_test_usage_home");
    let _ = std::fs::remove_dir_all(&tmp);

    // 1. Claude Code log (with duplicate streaming message.id to test deduplication)
    let claude_dir = tmp.join(".claude/projects/demo");
    std::fs::create_dir_all(&claude_dir).unwrap();
    std::fs::write(
        claude_dir.join("sess1.jsonl"),
        concat!(
            "{\"timestamp\":\"2026-11-23T19:00:00Z\",\"message\":{\"id\":\"msg_1\",\"model\":\"claude-sonnet-4-20250514\",\"usage\":{\"input_tokens\":1000,\"output_tokens\":200,\"cache_read_input_tokens\":500}}}\n",
            "{\"timestamp\":\"2026-11-23T19:00:01Z\",\"message\":{\"id\":\"msg_1\",\"model\":\"claude-sonnet-4-20250514\",\"usage\":{\"input_tokens\":1000,\"output_tokens\":450,\"cache_read_input_tokens\":500}}}\n"
        ),
    )
    .unwrap();

    // 2. Codex log
    let codex_dir = tmp.join(".codex/sessions/2026/11");
    std::fs::create_dir_all(&codex_dir).unwrap();
    std::fs::write(
        codex_dir.join("rollout-1.jsonl"),
        concat!(
            "{\"type\":\"turn_context\",\"payload\":{\"model\":\"gpt-5-codex\"}}\n",
            "{\"type\":\"event_msg\",\"timestamp\":\"2026-11-23T19:10:00Z\",\"payload\":{\"type\":\"token_count\",\"info\":{\"last_token_usage\":{\"input_tokens\":2000,\"cached_input_tokens\":500,\"output_tokens\":300,\"reasoning_output_tokens\":100}}}}\n"
        ),
    )
    .unwrap();

    // 3. Gemini CLI session log
    let gemini_dir = tmp.join(".gemini/tmp/proj/chats");
    std::fs::create_dir_all(&gemini_dir).unwrap();
    std::fs::write(
        gemini_dir.join("session-001.json"),
        r#"{"sessionId":"s1","lastUpdated":"2026-11-23T19:20:00Z","messages":[{"type":"gemini","model":"gemini-2.5-pro","tokens":{"input":800,"output":250,"cached":100,"thoughts":50}}]}"#,
    )
    .unwrap();

    // 3b. Antigravity CLI transcript.jsonl (top-level input_tokens/cache_read_tokens/output_tokens)
    let agy_dir = tmp.join(".gemini/antigravity-cli/brain/conv-1/.system_generated/logs");
    std::fs::create_dir_all(&agy_dir).unwrap();
    std::fs::write(
        agy_dir.join("transcript.jsonl"),
        concat!(
            "{\"step_index\":0,\"source\":\"USER_EXPLICIT\",\"type\":\"USER_INPUT\",\"created_at\":\"2026-11-23T20:12:20Z\",\"content\":\"hi\"}\n",
            "{\"step_index\":1,\"source\":\"MODEL\",\"type\":\"PLANNER_RESPONSE\",\"created_at\":\"2026-11-23T20:12:21Z\",\"model\":\"gemini-4-neon-medium\",\"input_tokens\":3000,\"cache_read_tokens\":1000,\"output_tokens\":200}\n"
        ),
    )
    .unwrap();

    // 4. OpenCode message JSON
    let opencode_dir = tmp.join(".local/share/opencode/storage/message/sess_oc");
    std::fs::create_dir_all(&opencode_dir).unwrap();
    std::fs::write(
        opencode_dir.join("m1.json"),
        r#"{"role":"assistant","modelID":"deepseek-chat","sessionID":"sess_oc","tokens":{"input":600,"output":150,"reasoning":0,"cache":{"read":50,"write":0}},"cost":0.002,"time":{"completed":1795461600000}}"#,
    )
    .unwrap();

    let report = scan_usage_from_home(&tmp);
    let snap = report.snapshot(TimeRange::All);

    assert_eq!(report.files_scanned, 5);
    assert_eq!(snap.models.len(), 5);
    assert_eq!(snap.total.requests, 5);
    assert_eq!(snap.total.sessions, 5);

    // Claude deduplicated: 1000 + 450 + 500 = 1950 (not doubled)
    let claude = snap.agents.iter().find(|a| a.id == "claude").unwrap();
    assert!(claude.detected);
    assert_eq!(claude.stats.total_tokens(), 1950);
    assert_eq!(claude.stats.requests, 1);

    // Codex: (2000 - 500) in + 500 cached + 300 out + 100 reasoning = 2400
    let codex = snap.agents.iter().find(|a| a.id == "codex").unwrap();
    assert!(codex.detected);
    assert_eq!(codex.stats.total_tokens(), 2400);

    // Gemini (1200) + Antigravity (3000 + 1000 + 200 = 4200) = 5400
    let gemini = snap.agents.iter().find(|a| a.id == "gemini").unwrap();
    assert!(gemini.detected);
    assert_eq!(gemini.stats.total_tokens(), 5400);
    assert_eq!(gemini.stats.requests, 2);

    // OpenCode: 600 + 150 + 50 = 800
    let opencode = snap.agents.iter().find(|a| a.id == "opencode").unwrap();
    assert!(opencode.detected);
    assert_eq!(opencode.stats.total_tokens(), 800);

    // Formatting & ISO-8601 helpers
    assert_eq!(format_tokens(1_500_000), "1.50M");
    assert_eq!(format_tokens(12_340), "12.3K");
    assert_eq!(format_cost(1.25), "$1.25");
    assert!(parse_iso8601("2026-11-23T19:00:00Z").is_some());

    // Live OAuth cache test (Quickshell-compatible ~/.cache/claude-usage.json)
    // and Antigravity `agy -p "/usage"` cache test (~/.cache/agy-usage.txt)
    let cache_dir = tmp.join(".cache");
    std::fs::create_dir_all(&cache_dir).unwrap();
    std::fs::write(
        cache_dir.join("claude-usage.json"),
        r#"{"five_hour":{"utilization":28.0,"resets_at":"2026-11-23T23:00:00Z"},"seven_day":{"utilization":14.0,"resets_at":"2026-11-28T00:00:00Z"}}"#,
    )
    .unwrap();
    std::fs::write(
        cache_dir.join("agy-usage.txt"),
        concat!(
            "Quota:\n",
            "Gemini Models          Weekly Limit Remaining     93%   2026-11-30 20:03 UTC\n",
            "Gemini Models          Five Hour Limit Remaining  73%   2026-11-24 01:03 UTC\n",
            "Claude and GPT models  Weekly Limit Remaining     100%  2026-11-30 21:36 UTC\n",
        ),
    )
    .unwrap();
    let report_live = scan_usage_from_home(&tmp);
    let snap_live = report_live.snapshot(TimeRange::All);
    let claude_live = snap_live.agents.iter().find(|a| a.id == "claude").unwrap();
    assert_eq!(claude_live.quota_5h.live_used_pct, Some(28.0));
    assert_eq!(claude_live.quota_5h.live_remaining_pct(), Some(72.0));
    assert_eq!(claude_live.quota_weekly.live_used_pct, Some(14.0));
    assert_eq!(claude_live.quota_weekly.live_remaining_pct(), Some(86.0));

    let gemini_live = snap_live.agents.iter().find(|a| a.id == "gemini").unwrap();
    assert_eq!(gemini_live.quota_5h.live_used_pct, Some(27.0));
    assert_eq!(gemini_live.quota_5h.live_remaining_pct(), Some(73.0));
    assert_eq!(gemini_live.quota_weekly.live_used_pct, Some(7.0));
    assert_eq!(gemini_live.quota_weekly.live_remaining_pct(), Some(93.0));
    assert!(gemini_live.quota_5h.reset_in_secs.is_some());
    assert!(gemini_live.quota_weekly.reset_in_secs.is_some());
    assert_eq!(crate::usage::format_duration_short(3660), "1h 1m");

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn test_build_enriched_path_adds_user_bin_dirs_without_duplicates() {
    let tmp = std::env::temp_dir().join("itsadri_test_enriched_path");
    let _ = std::fs::remove_dir_all(&tmp);
    let local_bin = tmp.join(".local/bin");
    let agy_bin = tmp.join(".gemini/antigravity-cli/bin");
    std::fs::create_dir_all(&local_bin).unwrap();
    std::fs::create_dir_all(&agy_bin).unwrap();

    let enriched = crate::shell::executor::build_enriched_path("/usr/bin", Some(&tmp));
    let parts: Vec<std::path::PathBuf> = std::env::split_paths(&enriched).collect();
    assert_eq!(parts[0], local_bin);
    assert_eq!(parts[1], agy_bin);
    assert!(parts.contains(&std::path::PathBuf::from("/usr/bin")));
    // Non-existent dir should not be added
    assert!(!parts.contains(&tmp.join(".cargo/bin")));

    // Calling again should not duplicate entries
    let enriched2 = crate::shell::executor::build_enriched_path(&enriched, Some(&tmp));
    assert_eq!(enriched, enriched2);

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn test_commands_manager_persist_edit_run_stop_and_compose_detection() {
    use crate::commands::{
        CommandEvent, CommandStatus, derive_stop_command,
        is_detached_compose_command,
    };
    use std::sync::{Arc, Mutex};

    // Compose detached detection & derived stop command
    assert!(is_detached_compose_command("docker-compose up -d"));
    assert!(is_detached_compose_command("docker compose up --detach --build"));
    assert!(is_detached_compose_command(
        "docker-compose -f docker-compose.dev.yml up -d"
    ));
    assert!(!is_detached_compose_command("docker-compose up"));
    assert!(!is_detached_compose_command("npm run dev"));

    assert_eq!(
        derive_stop_command("docker-compose up -d").as_deref(),
        Some("docker-compose down")
    );
    assert_eq!(
        derive_stop_command("docker compose -f compose.prod.yml -p app up -d").as_deref(),
        Some("docker compose -f compose.prod.yml -p app down")
    );
    assert_eq!(
        derive_stop_command("podman-compose up -d").as_deref(),
        Some("podman-compose down")
    );
    assert_eq!(derive_stop_command("npm run dev"), None);

    // Persistence + Add + Edit
    let tmp_file = std::env::temp_dir().join("itsadri_test_commands.toml");
    let _ = std::fs::remove_file(&tmp_file);

    let mut mgr = crate::commands::CommandManager::with_path(tmp_file.clone());
    let id = mgr.add(String::new(), "echo hello_runner".to_string(), "/tmp".to_string());
    assert_eq!(mgr.entries.len(), 1);
    assert!(mgr.update(id, String::new(), "echo updated_runner".to_string(), "/tmp".to_string()));

    // Reload from disk
    let mut mgr2 = crate::commands::CommandManager::with_path(tmp_file.clone());
    assert_eq!(mgr2.entries.len(), 1);
    assert_eq!(mgr2.entries[0].command, "echo updated_runner");
    assert_eq!(mgr2.entries[0].directory, "/tmp");

    // Start command and collect events
    let events: Arc<Mutex<Vec<CommandEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let ev_sink = events.clone();
    let cb = Arc::new(move |ev: CommandEvent| {
        ev_sink.lock().unwrap().push(ev);
    });
    mgr2.start(id, cb).expect("should start echo");

    for _ in 0..40 {
        std::thread::sleep(std::time::Duration::from_millis(25));
        let drained: Vec<CommandEvent> = events.lock().unwrap().drain(..).collect();
        for ev in drained {
            mgr2.apply_event(ev);
        }
        if mgr2.entries[0].status == CommandStatus::Exited(0) {
            break;
        }
    }
    assert_eq!(mgr2.entries[0].status, CommandStatus::Exited(0));
    assert!(
        mgr2.entries[0]
            .logs
            .iter()
            .any(|l| l.contains("updated_runner"))
    );

    // Detached compose exit 0 transitions to Detached status
    let compose_id = mgr2.add(String::new(), "docker-compose up -d".to_string(), "/tmp".to_string());
    mgr2.apply_event(CommandEvent::Exited {
        id: compose_id,
        code: Some(0),
        was_stop_action: false,
    });
    assert_eq!(
        mgr2.find_by_id(compose_id).unwrap().status,
        CommandStatus::Detached
    );

    // Simulated stop action completing transitions Detached -> Stopped
    mgr2.apply_event(CommandEvent::Exited {
        id: compose_id,
        code: Some(0),
        was_stop_action: true,
    });
    assert_eq!(
        mgr2.find_by_id(compose_id).unwrap().status,
        CommandStatus::Stopped
    );

    let _ = std::fs::remove_file(&tmp_file);
}

#[test]
fn test_ctrl_shift_copy_paste_shortcut_matching_and_modifier_keys() {
    use crate::ui::{encode_key, matches_shortcut_key};
    use winit::keyboard::{Key, KeyCode, NamedKey, PhysicalKey};

    // Uppercase, lowercase, and ASCII control-char representations of C and V
    assert!(matches_shortcut_key(
        &Key::Character("C".into()),
        PhysicalKey::Code(KeyCode::KeyC),
        'c',
        KeyCode::KeyC
    ));
    assert!(matches_shortcut_key(
        &Key::Character("c".into()),
        PhysicalKey::Code(KeyCode::KeyC),
        'c',
        KeyCode::KeyC
    ));
    assert!(matches_shortcut_key(
        &Key::Character("\u{3}".into()),
        PhysicalKey::Code(KeyCode::KeyC),
        'c',
        KeyCode::KeyC
    ));
    assert!(matches_shortcut_key(
        &Key::Character("V".into()),
        PhysicalKey::Code(KeyCode::KeyV),
        'v',
        KeyCode::KeyV
    ));
    assert!(matches_shortcut_key(
        &Key::Character("\u{16}".into()),
        PhysicalKey::Code(KeyCode::KeyV),
        'v',
        KeyCode::KeyV
    ));
    // Non-Latin layout falls back to physical key
    assert!(matches_shortcut_key(
        &Key::Character("С".into()),
        PhysicalKey::Code(KeyCode::KeyC),
        'c',
        KeyCode::KeyC
    ));
    // Different ASCII letter on Dvorak/Colemak does NOT falsely match physical KeyC
    assert!(!matches_shortcut_key(
        &Key::Character("J".into()),
        PhysicalKey::Code(KeyCode::KeyC),
        'c',
        KeyCode::KeyC
    ));

    // Modifier keys must encode to empty bytes so they never clear active text selection
    assert!(encode_key(&Key::Named(NamedKey::Control), None, true, false, false, false).is_empty());
    assert!(encode_key(&Key::Named(NamedKey::Shift), None, true, true, false, false).is_empty());
}

#[test]
fn test_settings_config_font_sizes_and_custom_shortcuts() {
    use crate::config::{Shortcut, ShortcutKey};
    use crate::ui::{matches_configured_shortcut, shortcut_from_winit};
    use winit::keyboard::{Key, KeyCode, NamedKey, PhysicalKey};

    // Default config has individual font sizes and default shortcuts
    let def = Config::default();
    assert_eq!(def.font_size, 19.0);
    assert_eq!(def.commands_font_size, 18.0);
    assert_eq!(def.monitor_font_size, 18.0);
    assert_eq!(def.usage_font_size, 18.0);
    assert_eq!(def.commands_shortcut().format(), "Ctrl+P");
    assert_eq!(def.monitor_shortcut().format(), "Ctrl+M");
    assert_eq!(def.usage_shortcut().format(), "Ctrl+U");

    // Backward-compatible TOML deserialization (older config missing new keys)
    let legacy: Config = toml::from_str("theme = \"tokyo-night\"\nfont_size = 21.0\n").unwrap();
    assert_eq!(legacy.theme, "tokyo-night");
    assert_eq!(legacy.font_size, 21.0);
    assert_eq!(legacy.commands_font_size, 18.0);
    assert_eq!(legacy.monitor_font_size, 18.0);
    assert_eq!(legacy.usage_font_size, 18.0);
    assert_eq!(legacy.shortcut_commands, "Ctrl+P");

    // Round-trip TOML with customized per-tab font sizes & shortcuts
    let mut custom = Config::default();
    custom.font_size = 16.0;
    custom.commands_font_size = 22.0;
    custom.monitor_font_size = 14.0;
    custom.usage_font_size = 20.0;
    custom.shortcut_commands = "Ctrl+Shift+C".to_string();
    custom.shortcut_monitor = "Alt+M".to_string();
    custom.shortcut_usage = "F8".to_string();
    let encoded = toml::to_string_pretty(&custom).unwrap();
    let decoded: Config = toml::from_str(&encoded).unwrap();
    assert_eq!(decoded.font_size, 16.0);
    assert_eq!(decoded.commands_font_size, 22.0);
    assert_eq!(decoded.monitor_font_size, 14.0);
    assert_eq!(decoded.usage_font_size, 20.0);
    assert_eq!(decoded.commands_shortcut().format(), "Ctrl+Shift+C");
    assert_eq!(decoded.monitor_shortcut().format(), "Alt+M");
    assert_eq!(decoded.usage_shortcut().format(), "F8");

    // History palette shortcut
    assert_eq!(def.history_shortcut().format(), "Ctrl+R");
    let legacy_hist: Config = toml::from_str("theme = \"tokyo-night\"\n").unwrap();
    assert_eq!(legacy_hist.shortcut_history, "Ctrl+R");
    let mut hist = Config::default();
    hist.shortcut_history = "Alt+R".to_string();
    let hist_dec: Config = toml::from_str(&toml::to_string_pretty(&hist).unwrap()).unwrap();
    assert_eq!(hist_dec.history_shortcut().format(), "Alt+R");
    hist.shortcut_history = "R".to_string();
    assert_eq!(hist.history_shortcut().format(), "Ctrl+R");
    assert!(matches_configured_shortcut(
        def.history_shortcut(),
        &Key::Character("r".into()),
        PhysicalKey::Code(KeyCode::KeyR),
        true,
        false,
        false
    ));
    assert!(!matches_configured_shortcut(
        def.history_shortcut(),
        &Key::Character("r".into()),
        PhysicalKey::Code(KeyCode::KeyR),
        false,
        false,
        false
    ));

    // Shortcut parsing & validation
    assert_eq!(
        Shortcut::parse("ctrl+shift+p"),
        Some(Shortcut {
            ctrl: true,
            shift: true,
            alt: false,
            key: ShortcutKey::Char('p'),
        })
    );
    assert_eq!(
        Shortcut::parse("F9"),
        Some(Shortcut {
            ctrl: false,
            shift: false,
            alt: false,
            key: ShortcutKey::Function(9),
        })
    );
    // Plain unmodified letters are rejected so normal typing isn't hijacked
    assert_eq!(Shortcut::parse("p"), None);
    assert_eq!(Shortcut::parse("Shift+P"), None);
    assert_eq!(Shortcut::parse(""), None);

    // Winit shortcut capture & matching
    let captured = shortcut_from_winit(
        &Key::Character("K".into()),
        PhysicalKey::Code(KeyCode::KeyK),
        true,
        true,
        false,
    )
    .expect("should capture Ctrl+Shift+K");
    assert_eq!(captured.format(), "Ctrl+Shift+K");
    assert!(matches_configured_shortcut(
        captured,
        &Key::Character("k".into()),
        PhysicalKey::Code(KeyCode::KeyK),
        true,
        true,
        false,
    ));
    assert!(!matches_configured_shortcut(
        captured,
        &Key::Character("k".into()),
        PhysicalKey::Code(KeyCode::KeyK),
        true,
        false,
        false,
    ));

    let f8 = shortcut_from_winit(
        &Key::Named(NamedKey::F8),
        PhysicalKey::Code(KeyCode::F8),
        false,
        false,
        false,
    )
    .expect("should capture F8");
    assert_eq!(f8.format(), "F8");
    assert!(matches_configured_shortcut(
        f8,
        &Key::Named(NamedKey::F8),
        PhysicalKey::Code(KeyCode::F8),
        false,
        false,
        false,
    ));
    // Unmodified letter cannot be captured
    assert_eq!(
        shortcut_from_winit(
            &Key::Character("a".into()),
            PhysicalKey::Code(KeyCode::KeyA),
            false,
            false,
            false,
        ),
        None
    );

    // Theme prev/next cycle
    assert_eq!(Theme::prev_name("catppuccin-mocha"), "pure-black");
    assert_eq!(Theme::prev_name("tokyo-night"), "catppuccin-mocha");
}

#[test]
fn test_clamp_ghost_ascii_truncates() {
    assert_eq!(clamp_ghost("abcdef", 3), "abc");
}

#[test]
fn test_clamp_ghost_zero_is_empty() {
    assert_eq!(clamp_ghost("abcdef", 0), "");
}

#[test]
fn test_clamp_ghost_enough_room_unchanged() {
    assert_eq!(clamp_ghost("abc", 3), "abc");
    assert_eq!(clamp_ghost("abc", 10), "abc");
}

#[test]
fn test_clamp_ghost_multibyte_char_boundary() {
    assert_eq!(clamp_ghost("ñé日本", 1), "ñ");
    assert_eq!(clamp_ghost("ñé日本", 3), "ñé日");
    assert_eq!(clamp_ghost("ñé日本", 4), "ñé日本");
}

#[test]
fn test_docker_manager_persistence_and_events() {
    use crate::docker::{ComposeAction, ComposeStatus, DockerEvent, DockerManager};
    use std::fs;

    let path = std::env::temp_dir().join(format!(
        "itsadri_docker_mgr_test_{}.toml",
        std::process::id()
    ));
    let _ = fs::remove_file(&path);

    let mut mgr = DockerManager::with_path(path.clone());
    assert!(mgr.entries.is_empty());

    let (id1, added1) = mgr.add("/srv/myapp/".to_string());
    assert!(added1);
    // Duplicate normalized path should not create a second entry
    let (id_dup, added_dup) = mgr.add("/srv/myapp".to_string());
    assert!(!added_dup);
    assert_eq!(id_dup, id1);

    let (id2, added2) = mgr.add("/srv/other".to_string());
    assert!(added2);
    assert_eq!(mgr.entries.len(), 2);
    assert_eq!(mgr.find_by_id(id1).unwrap().display_name(), "myapp");

    // Reload from disk
    let mut mgr2 = DockerManager::with_path(path.clone());
    assert_eq!(mgr2.entries.len(), 2);
    assert_eq!(mgr2.entries[0].directory, "/srv/myapp");

    // Apply events and check status transitions
    mgr2.find_by_id_mut(id1).unwrap().jobs_running = 1;
    mgr2.apply_event(DockerEvent::Output {
        id: id1,
        line: "Container web Started".to_string(),
    });
    let toast = mgr2.apply_event(DockerEvent::Done {
        id: id1,
        action: ComposeAction::Up,
        label: "compose up -d (myapp)".to_string(),
        code: Some(0),
    });
    assert!(toast.is_some());
    assert_eq!(mgr2.find_by_id(id1).unwrap().status, ComposeStatus::Up);
    assert_eq!(mgr2.up_count(), 1);
    assert_eq!(mgr2.find_by_id(id1).unwrap().logs.len(), 2);

    mgr2.apply_event(DockerEvent::Done {
        id: id1,
        action: ComposeAction::Down,
        label: "compose down (myapp)".to_string(),
        code: Some(0),
    });
    assert_eq!(mgr2.find_by_id(id1).unwrap().status, ComposeStatus::Down);
    assert_eq!(mgr2.up_count(), 0);

    // Update & remove
    assert!(mgr2.update(id2, "/srv/renamed".to_string()));
    assert_eq!(mgr2.find_by_id(id2).unwrap().display_name(), "renamed");
    assert!(mgr2.remove(id1));
    assert_eq!(mgr2.entries.len(), 1);

    let _ = fs::remove_file(&path);
}

#[test]
fn test_docker_find_compose_file_and_complete_dir() {
    use crate::docker::{complete_directory, find_compose_file};
    use std::fs;

    let base = std::env::temp_dir().join(format!("itsadri_docker_test_{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let proj = base.join("alpha-service");
    fs::create_dir_all(&proj).unwrap();
    assert_eq!(find_compose_file(&proj), None);

    fs::write(proj.join("docker-compose.yml"), "services: {}\n").unwrap();
    assert_eq!(find_compose_file(&proj).as_deref(), Some("docker-compose.yml"));

    fs::write(proj.join("compose.yaml"), "services: {}\n").unwrap();
    // compose.yaml has higher precedence
    assert_eq!(find_compose_file(&proj).as_deref(), Some("compose.yaml"));

    let partial = format!("{}/alp", base.display());
    let expected = format!("{}/alpha-service/", base.display());
    assert_eq!(complete_directory(&partial).as_deref(), Some(expected.as_str()));

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn test_docker_config_defaults_and_roundtrip() {
    let def = Config::default();
    assert_eq!(def.docker_font_size, 18.0);
    assert_eq!(def.docker_shortcut().format(), "Ctrl+D");

    let legacy: Config = toml::from_str("theme = \"tokyo-night\"\n").unwrap();
    assert_eq!(legacy.docker_font_size, 18.0);
    assert_eq!(legacy.docker_shortcut().format(), "Ctrl+D");
}

#[test]
fn test_font_presets_and_default_discovery() {
    use crate::ui::font::{FontEngine, available_font_presets};

    let presets = available_font_presets();
    if std::path::Path::new("/usr/share/fonts/Adwaita/AdwaitaMono-Regular.ttf").is_file() {
        assert!(!presets.is_empty());
        assert_eq!(presets[0].label, "Adwaita Mono");
        let engine = FontEngine::new(None, 18.0, 1.25).expect("default font should load");
        assert_eq!(engine.active_path, presets[0].regular);
    }
}

#[test]
fn test_mouse_tracking_modes_tracked_separately() {
    let mut grid = TerminalGrid::new(40, 10, 100);
    let mut parser = vte::Parser::new();
    assert!(!grid.mouse_tracking());
    parser.advance(&mut grid, b"\x1b[?1049h\x1b[?1000h\x1b[?1002h\x1b[?1003h\x1b[?1006h");
    assert!(grid.mouse_tracking());
    assert!(grid.mouse_sgr);
    assert!(grid.is_alt_screen());
    parser.advance(&mut grid, b"\x1b[?1003l");
    assert!(grid.mouse_tracking());
    parser.advance(&mut grid, b"\x1b[?1000l\x1b[?1002l\x1b[?1006l");
    assert!(!grid.mouse_tracking());
    assert!(!grid.mouse_sgr);
}

#[test]
fn test_encode_mouse_wheel() {
    use crate::ui::encode_mouse_wheel;
    assert_eq!(
        encode_mouse_wheel(true, 4, 9, false, false, false, true),
        b"\x1b[<64;5;10M".to_vec()
    );
    assert_eq!(
        encode_mouse_wheel(false, 0, 0, false, false, true, true),
        b"\x1b[<81;1;1M".to_vec()
    );
    assert_eq!(
        encode_mouse_wheel(true, 0, 0, false, false, false, false),
        vec![0x1b, b'[', b'M', 96, 33, 33]
    );
    assert_eq!(encode_mouse_wheel(true, 300, 0, false, false, false, false)[4], 255);
}

#[test]
fn test_embedded_icon_font_has_all_icon_glyphs() {
    use crate::ui::font::{ICON_FONT_BYTES, icon};
    use ab_glyph::{Font, FontRef};
    let font = FontRef::try_from_slice(ICON_FONT_BYTES).expect("embedded icon font should parse");
    for ch in [icon::COMMANDS, icon::DOCKER, icon::MONITOR, icon::USAGE, icon::SETTINGS, icon::SERVERS] {
        assert_ne!(font.glyph_id(ch).0, 0, "missing icon glyph U+{:04X}", ch as u32);
    }
}

#[test]
fn test_icon_rasterizes_to_visible_bitmap() {
    use crate::ui::font::{FontEngine, icon};
    let mut engine = FontEngine::new(None, 18.0, 1.25).expect("default font should load");
    let g = engine.rasterize_icon(icon::DOCKER, 18.0);
    assert!(g.metrics.width > 8 && g.metrics.height > 8);
    assert!(g.bitmap.iter().any(|&c| c > 0));
    let g = engine.rasterize_icon(icon::SERVERS, 18.0);
    assert!(g.metrics.width > 8 && g.metrics.height > 8);
    assert!(g.bitmap.iter().any(|&c| c > 0));
}

#[test]
fn test_badge_label_caps_at_nine_plus() {
    use crate::ui::renderer::badge_label;
    assert_eq!(badge_label(1), "1");
    assert_eq!(badge_label(9), "9");
    assert_eq!(badge_label(10), "9+");
    assert_eq!(badge_label(250), "9+");
}

#[test]
fn test_settings_scroll_math() {
    use crate::ui::{settings_max_scroll, settings_scroll_for_selection as f};
    // visible -> unchanged
    assert_eq!(f(100, 140, 2, 400, 10), 2);
    // below viewport -> bottom fits
    // ceil((640 - 400 + 8) / 32) = ceil(248 / 32) = 8
    assert_eq!(f(600, 640, 0, 400, 20), 8);
    // top exactly at scroll boundary stays unchanged
    assert_eq!(f(64, 100, 2, 400, 20), 2);
    // bottom exactly at viewport edge stays unchanged
    assert_eq!(f(300, 432, 1, 400, 20), 1);
    // above -> scrolls up
    assert_eq!(f(64, 100, 5, 400, 20), 2);
    // clamped
    assert_eq!(f(600, 640, 0, 400, 3), 3);
    // content shorter than viewport
    assert_eq!(settings_max_scroll(300, 400), 0);
    assert_eq!(settings_max_scroll(433, 400), 2);
}

fn mk_proc(pid: i32, name: &str) -> crate::monitor::ProcessInfo {
    crate::monitor::ProcessInfo {
        pid,
        name: name.to_string(),
        state: 'S',
        cpu_pct: 0.0,
        mem_bytes: 0,
        mem_pct: 0.0,
        threads: 1,
    }
}

#[test]
fn test_filter_process_indices() {
    use crate::monitor::filter_process_indices;
    let procs = vec![
        mk_proc(100, "Firefox"),
        mk_proc(2001, "bash"),
        mk_proc(310, "firewalld"),
        mk_proc(42, "zsh"),
    ];
    assert_eq!(filter_process_indices(&procs, ""), vec![0, 1, 2, 3]);
    assert_eq!(filter_process_indices(&procs, "   "), vec![0, 1, 2, 3]);
    assert_eq!(filter_process_indices(&procs, "FIRE"), vec![0, 2]);
    assert_eq!(filter_process_indices(&procs, " bash "), vec![1]);
    assert_eq!(filter_process_indices(&procs, "10"), vec![0, 2]);
    assert_eq!(filter_process_indices(&procs, "42"), vec![3]);
    assert_eq!(filter_process_indices(&procs, "0"), vec![0, 1, 2]);
    assert!(filter_process_indices(&procs, "nomatch").is_empty());
    assert!(filter_process_indices(&procs, "9999").is_empty());
}

#[test]
fn test_csi_prefixed_sequences_are_ignored() {
    // modifyOtherKeys enable/reset must not apply SGR 4/2
    let mut grid = TerminalGrid::new(40, 10, 100);
    let mut parser = vte::Parser::new();
    parser.advance(&mut grid, b"\x1b[>4;2mAB\x1b[>4m");
    for c in 0..2 {
        assert_eq!(grid.cells[0][c].flags & (FLAG_UNDERLINE | FLAG_DIM), 0);
    }

    // kitty keyboard push/pop must not restore the saved cursor
    let mut grid = TerminalGrid::new(40, 10, 100);
    let mut parser = vte::Parser::new();
    parser.advance(&mut grid, b"\x1b[4;6H\x1b[>1u\x1b[>5u\x1b[<uY");
    assert_eq!(grid.cells[3][5].ch, 'Y');
}

#[test]
fn test_csi_plain_sgr_underline_and_cursor_restore_still_work() {
    let mut grid = TerminalGrid::new(40, 10, 100);
    let mut parser = vte::Parser::new();
    parser.advance(&mut grid, b"\x1b[4mU\x1b[24m");
    assert_ne!(grid.cells[0][0].flags & FLAG_UNDERLINE, 0);

    let mut grid = TerminalGrid::new(40, 10, 100);
    let mut parser = vte::Parser::new();
    parser.advance(&mut grid, b"\x1b[2;3H\x1b[s\x1b[5;5H\x1b[uZ");
    assert_eq!(grid.cells[1][2].ch, 'Z');
}

#[test]
fn test_docker_parse_ps_output() {
    use crate::docker::parse_ps_output;

    let out = "\
bbb222\tweb\tnginx:latest\tUp 2 hours\t0.0.0.0:80->80/tcp\tshop\t/srv/shop\t/srv/shop/compose.yaml, /srv/shop/extra.yml
aaa111\tdb\tpostgres:16\tUp 2 hours (healthy)\t5432/tcp\tshop\t/srv/shop\t/srv/shop/compose.yaml
ccc333\tsolo\talpine\tUp 5 minutes\t\t\t\t
ddd444\tshort\tbusybox\tUp 1 minute

not a container line
\tnoid\timg\tUp\t\t
xyz\ttoo\tfew
";
    let list = parse_ps_output(out);
    let names: Vec<&str> = list.iter().map(|c| c.name.as_str()).collect();
    // Sorted by name; blank, malformed (<4 fields) and empty-id lines are skipped
    assert_eq!(names, vec!["db", "short", "solo", "web"]);

    let db = &list[0];
    assert_eq!(db.id, "aaa111");
    assert_eq!(db.image, "postgres:16");
    assert_eq!(db.status, "Up 2 hours (healthy)");
    assert_eq!(db.ports, "5432/tcp");
    assert_eq!(db.project, "shop");
    assert_eq!(db.working_dir, "/srv/shop");
    assert_eq!(db.config_files, vec!["/srv/shop/compose.yaml"]);
    assert!(db.can_rebuild());

    // Multiple comma-separated config files are split and trimmed
    let web = &list[3];
    assert_eq!(web.config_files, vec!["/srv/shop/compose.yaml", "/srv/shop/extra.yml"]);

    // Only four fields: trailing ports/project are empty
    let short = &list[1];
    assert_eq!(short.status, "Up 1 minute");
    assert!(short.ports.is_empty() && short.project.is_empty());
    assert!(short.working_dir.is_empty() && short.config_files.is_empty());
    assert!(!short.can_rebuild());

    // Empty ports and empty project
    let solo = &list[2];
    assert!(solo.ports.is_empty() && solo.project.is_empty());
    assert_eq!(solo.image, "alpine");
    assert!(solo.config_files.is_empty() && !solo.can_rebuild());
}

#[test]
fn test_docker_rebuild_action_and_project_args() {
    use crate::docker::{ComposeAction, project_rebuild_args};
    assert_eq!(ComposeAction::Rebuild.label(), "compose rebuild");
    assert_eq!(
        ComposeAction::Rebuild.sub_args(),
        &["up", "-d", "--build", "--force-recreate"]
    );
    let args = project_rebuild_args("shop", &["/a/compose.yaml".into(), "/a/x.yml".into()]);
    let p = args.iter().position(|a| a == "-p").expect("-p present");
    assert_eq!(
        &args[p..],
        [
            "-p", "shop", "-f", "/a/compose.yaml", "-f", "/a/x.yml", "up", "-d", "--build",
            "--force-recreate"
        ]
    );
}

#[test]
fn test_docker_reselect_keeps_container_by_id() {
    use crate::docker::{RunningContainer, reselect};
    let c = |id: &str| RunningContainer {
        id: id.into(),
        name: id.into(),
        image: String::new(),
        status: String::new(),
        ports: String::new(),
        project: String::new(),
        working_dir: String::new(),
        config_files: Vec::new(),
    };
    let list = vec![c("a"), c("b"), c("c")];
    // Previously selected "c" moved from index 0 to 2
    assert_eq!(reselect(Some(("c", "c")), &list, 0), 2);
    // Gone: clamp old index into the new list
    assert_eq!(reselect(Some(("zzz", "zzz")), &list, 7), 2);
    assert_eq!(reselect(None, &list, 1), 1);
    assert_eq!(reselect(Some(("a", "a")), &[], 3), 0);
    // Recreated container: new id, same name -> follow the name
    let mut recreated = c("new-id");
    recreated.name = "b".into();
    let list = vec![c("a"), recreated, c("c")];
    assert_eq!(reselect(Some(("old-id", "b")), &list, 0), 1);
}

#[test]
fn command_names_persist_and_fallback() {
    let tmp = std::env::temp_dir().join("itsadri_test_command_names.toml");
    let _ = std::fs::remove_file(&tmp);

    let mut mgr = crate::commands::CommandManager::with_path(tmp.clone());
    let id = mgr.add("build".into(), "echo a".into(), "/tmp".into());
    let m = crate::commands::CommandManager::with_path(tmp.clone());
    assert_eq!(m.entries[0].name, "build");
    assert_eq!(m.entries[0].display_name(), "build");

    assert!(mgr.update(id, "  ".into(), "echo a".into(), "/tmp".into()));
    let m = crate::commands::CommandManager::with_path(tmp.clone());
    assert_eq!(m.entries[0].name, "");
    assert_eq!(m.entries[0].display_name(), "echo a");

    assert!(mgr.update(id, "say \"hi\" #1".into(), "echo a".into(), "/tmp".into()));
    let m = crate::commands::CommandManager::with_path(tmp.clone());
    assert_eq!(m.entries[0].name, "say \"hi\" #1");

    std::fs::write(
        &tmp,
        "[[commands]]\nid = 1\ncommand = \"echo legacy\"\ndirectory = \"/tmp\"\n",
    )
    .unwrap();
    let m = crate::commands::CommandManager::with_path(tmp.clone());
    assert_eq!(m.entries.len(), 1);
    assert_eq!(m.entries[0].name, "");
    assert_eq!(m.entries[0].display_name(), "echo legacy");

    let _ = std::fs::remove_file(&tmp);
}

#[test]
fn apply_text_input_key_moves_cursor_and_edits_in_place() {
    use crate::ui::{TextInputOutcome, apply_text_input_key};
    use crate::ui::text_input::TextInput;
    use winit::keyboard::{Key, NamedKey};

    let mut inp = TextInput::from_string("cargo run".to_string());

    // Move left by word, insert flag at cursor
    assert_eq!(
        apply_text_input_key(&mut inp, &Key::Named(NamedKey::ArrowLeft), None, false, true, false),
        TextInputOutcome::CursorMoved
    );
    assert_eq!(
        apply_text_input_key(&mut inp, &Key::Character("--release".into()), Some("--release"), false, false, false),
        TextInputOutcome::Edited
    );
    assert_eq!(
        apply_text_input_key(&mut inp, &Key::Named(NamedKey::Space), Some(" "), false, false, false),
        TextInputOutcome::Edited
    );
    assert_eq!(inp.as_str(), "cargo --release run");

    // Jump home via Cmd+Left (super) and delete forward
    assert_eq!(
        apply_text_input_key(&mut inp, &Key::Named(NamedKey::ArrowLeft), None, false, false, true),
        TextInputOutcome::CursorMoved
    );
    assert_eq!(inp.cursor(), 0);
    assert_eq!(
        apply_text_input_key(&mut inp, &Key::Named(NamedKey::Delete), None, false, false, false),
        TextInputOutcome::Edited
    );
    assert_eq!(inp.as_str(), "argo --release run");

    // Ctrl+E to end, ArrowLeft once, Backspace removes 'u'
    assert_eq!(
        apply_text_input_key(&mut inp, &Key::Character("e".into()), None, true, false, false),
        TextInputOutcome::CursorMoved
    );
    assert_eq!(inp.cursor(), inp.as_str().len());
    assert_eq!(
        apply_text_input_key(&mut inp, &Key::Named(NamedKey::ArrowLeft), None, false, false, false),
        TextInputOutcome::CursorMoved
    );
    assert_eq!(
        apply_text_input_key(&mut inp, &Key::Named(NamedKey::Backspace), None, false, false, false),
        TextInputOutcome::Edited
    );
    assert_eq!(inp.as_str(), "argo --release rn");

    // Ctrl+K deletes to end, Ctrl+U deletes to start
    assert_eq!(
        apply_text_input_key(&mut inp, &Key::Character("k".into()), None, true, false, false),
        TextInputOutcome::Edited
    );
    assert_eq!(inp.as_str(), "argo --release r");
    assert_eq!(
        apply_text_input_key(&mut inp, &Key::Character("u".into()), None, true, false, false),
        TextInputOutcome::Edited
    );
    assert_eq!(inp.as_str(), "");
}

fn sample_server() -> crate::servers::Server {
    crate::servers::Server {
        id: 1,
        name: String::new(),
        target: "me@example.com".to_string(),
        port: None,
        identity_file: String::new(),
        startup_command: String::new(),
        commands: Vec::new(),
    }
}

#[test]
fn test_servers_toml_round_trip_keeps_commands_and_ids() {
    use crate::servers::ServerManager;
    let tmp_file = std::env::temp_dir().join("itsadri_test_servers_roundtrip.toml");
    let _ = std::fs::remove_file(&tmp_file);

    let mut mgr = ServerManager::with_path(tmp_file.clone());
    assert!(mgr.entries.is_empty());
    assert!(mgr.load_error.is_none());
    assert!(!tmp_file.with_file_name("itsadri_test_servers_roundtrip.toml.bak").exists());
    let a = mgr
        .add_server("Prod".into(), "root@prod".into(), Some(2222), "~/.ssh/id".into(), "cd /srv".into())
        .unwrap();
    let b = mgr
        .add_server(String::new(), "staging".into(), None, String::new(), String::new())
        .unwrap();
    let c1 = mgr.add_command(a, "Logs".into(), "tail -f log".into()).unwrap();
    let c2 = mgr.add_command(a, String::new(), "uptime".into()).unwrap();
    let c3 = mgr.add_command(b, String::new(), "df -h".into()).unwrap();
    assert!(mgr.add_command(a, String::new(), "  ".into()).is_err());

    let mut loaded = ServerManager::with_path(tmp_file.clone());
    assert_eq!(loaded.entries, mgr.entries);
    let prod = loaded.find_by_id(a).unwrap();
    assert_eq!(prod.port, Some(2222));
    assert_eq!(prod.commands.iter().map(|c| c.id).collect::<Vec<_>>(), vec![c1, c2]);
    assert_eq!(loaded.find_by_id(b).unwrap().commands[0].id, c3);

    // New ids never collide with loaded ones.
    let d = loaded.add_server(String::new(), "new".into(), None, String::new(), String::new()).unwrap();
    assert!(d > a && d > b);
    let c4 = loaded.add_command(d, String::new(), "ls".into()).unwrap();
    assert!(c4 > c1 && c4 > c2 && c4 > c3);

    // Update / delete persist and keep commands on server edit.
    loaded.update_server(a, "Prod2".into(), "root@prod".into(), None, String::new(), String::new()).unwrap();
    loaded.delete_command(a, c1).unwrap();
    loaded.delete_server(b).unwrap();
    let again = ServerManager::with_path(tmp_file.clone());
    assert_eq!(again.entries.len(), 2);
    assert_eq!(again.find_by_id(a).unwrap().name, "Prod2");
    assert_eq!(again.find_by_id(a).unwrap().commands.len(), 1);
    let _ = std::fs::remove_file(&tmp_file);
}

#[test]
fn test_servers_toml_without_optional_keys_loads() {
    use crate::servers::ServerManager;
    let tmp_file = std::env::temp_dir().join("itsadri_test_servers_minimal.toml");
    std::fs::write(
        &tmp_file,
        "[[servers]]\nid = 7\ntarget = \"host\"\n\n[[servers.commands]]\nid = 3\ncommand = \"ls\"\n",
    )
    .unwrap();
    let mgr = ServerManager::with_path(tmp_file.clone());
    assert_eq!(mgr.entries.len(), 1);
    let s = &mgr.entries[0];
    assert_eq!((s.id, s.target.as_str(), s.port), (7, "host", None));
    assert!(s.name.is_empty() && s.identity_file.is_empty() && s.startup_command.is_empty());
    assert_eq!(s.commands[0].id, 3);
    let _ = std::fs::remove_file(&tmp_file);
}

#[test]
fn test_ssh_argv_variants() {
    use crate::servers::ssh_argv;
    let home = Path::new("/Users/tester");
    let mut s = sample_server();
    assert_eq!(ssh_argv(&s, None, Some(home)), vec!["ssh", "--", "me@example.com"]);

    s.port = Some(2222);
    s.identity_file = "~/.ssh/my key".to_string();
    assert_eq!(
        ssh_argv(&s, None, Some(home)),
        vec!["ssh", "-p", "2222", "-i", "/Users/tester/.ssh/my key", "--", "me@example.com"]
    );

    s.port = None;
    s.identity_file = String::new();
    assert_eq!(
        ssh_argv(&s, Some("uptime -p"), Some(home)),
        vec![
            "ssh".to_string(),
            "-t".into(),
            "--".into(),
            "me@example.com".into(),
            "uptime -p\nexec \"${SHELL:-/bin/sh}\" -l".into(),
        ]
    );

    // A trailing '&' or comment must not swallow the trailing exec line.
    assert_eq!(
        ssh_argv(&s, Some("sleep 9 &"), Some(home)).last().unwrap(),
        "sleep 9 &\nexec \"${SHELL:-/bin/sh}\" -l"
    );

    s.startup_command = "cd /srv".to_string();
    assert_eq!(
        ssh_argv(&s, None, Some(home)),
        vec!["ssh", "-t", "--", "me@example.com", "cd /srv\nexec \"${SHELL:-/bin/sh}\" -l"]
    );
    assert_eq!(
        ssh_argv(&s, Some("ls"), Some(home)).last().unwrap(),
        "cd /srv\nls\nexec \"${SHELL:-/bin/sh}\" -l"
    );

    // A dash target (e.g. from a hand-edited file) lands after "--", never as an option.
    s.startup_command = String::new();
    s.target = "-oProxyCommand=evil".to_string();
    assert_eq!(ssh_argv(&s, None, Some(home)), vec!["ssh", "--", "-oProxyCommand=evil"]);
}

#[test]
fn test_servers_unreadable_file_is_backed_up_before_overwrite() {
    use crate::servers::ServerManager;
    let dir = std::env::temp_dir().join("itsadri_test_servers_backup");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("servers.toml");
    std::fs::write(&file, "this is = [not valid toml").unwrap();
    std::fs::write(dir.join("servers.toml.bak"), "older backup").unwrap();

    let mut mgr = ServerManager::with_path(file.clone());
    assert!(mgr.load_error.is_some());
    assert!(mgr.entries.is_empty());
    mgr.add_server(String::new(), "host".into(), None, String::new(), String::new())
        .unwrap();
    assert!(mgr.load_error.is_none());

    assert_eq!(std::fs::read_to_string(dir.join("servers.toml.bak")).unwrap(), "older backup");
    assert_eq!(
        std::fs::read_to_string(dir.join("servers.toml.bak.1")).unwrap(),
        "this is = [not valid toml"
    );
    // Second mutation must not create another backup of our own good file.
    mgr.add_server(String::new(), "host2".into(), None, String::new(), String::new())
        .unwrap();
    assert!(!dir.join("servers.toml.bak.2").exists());
    assert_eq!(ServerManager::with_path(file).entries.len(), 2);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_servers_duplicate_ids_are_renumbered_without_saving() {
    use crate::servers::ServerManager;
    let file = std::env::temp_dir().join("itsadri_test_servers_dupes.toml");
    let content = "[[servers]]\nid = 1\ntarget = \"a\"\n\n[[servers.commands]]\nid = 5\ncommand = \"x\"\n\n[[servers.commands]]\nid = 5\ncommand = \"y\"\n\n[[servers]]\nid = 1\ntarget = \"b\"\n";
    std::fs::write(&file, content).unwrap();
    let mgr = ServerManager::with_path(file.clone());
    assert!(mgr.load_error.is_none());
    assert_eq!(mgr.entries[0].id, 1);
    assert_eq!(mgr.entries[0].target, "a");
    assert_ne!(mgr.entries[1].id, 1);
    assert_eq!(mgr.entries[1].target, "b");
    let cmds = &mgr.entries[0].commands;
    assert_eq!(cmds[0].id, 5);
    assert_ne!(cmds[1].id, 5);
    assert_eq!(cmds[1].command, "y");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), content);
    let _ = std::fs::remove_file(&file);
}

#[test]
fn test_server_display_names_and_validation() {
    use crate::servers::{ServerCommand, ServerError};
    let mut s = sample_server();
    assert_eq!(s.display_name(), "me@example.com");
    s.name = "  Prod  ".to_string();
    assert_eq!(s.display_name(), "Prod");
    let mut c = ServerCommand { id: 1, name: "   ".into(), command: "uptime".into() };
    assert_eq!(c.display_name(), "uptime");
    c.name = " Up ".into();
    assert_eq!(c.display_name(), "Up");

    assert!(s.validate().is_ok());
    s.target = String::new();
    assert!(matches!(s.validate(), Err(ServerError::EmptyTarget)));
    s.target = "-oProxyCommand=x".into();
    assert!(matches!(s.validate(), Err(ServerError::TargetStartsWithDash)));
    s.target = "me @host".into();
    assert!(matches!(s.validate(), Err(ServerError::TargetHasWhitespace)));
    s.target = "host".into();
    s.port = Some(0);
    assert!(matches!(s.validate(), Err(ServerError::InvalidPort)));
    s.port = Some(65535);
    assert!(s.validate().is_ok());
    c.command = "  ".into();
    assert!(matches!(c.validate(), Err(ServerError::EmptyCommand)));
}

#[test]
fn test_servers_failed_save_returns_storage_error_and_rolls_back() {
    use crate::servers::{ServerError, ServerManager};
    // The "file" path has a regular file as its parent directory, so every save fails.
    let dir = std::env::temp_dir().join("itsadri_test_servers_savefail");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let blocker = dir.join("blocker");
    std::fs::write(&blocker, "x").unwrap();
    let mut mgr = ServerManager::with_path(blocker.join("servers.toml"));
    let res = mgr.add_server(String::new(), "host".into(), None, String::new(), String::new());
    assert!(matches!(res, Err(ServerError::Storage(_))));
    assert!(mgr.entries.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_servers_port_text_parsing() {
    use crate::servers::ServerError;
    use crate::ui::views::servers_ctrl::parse_port;
    assert_eq!(parse_port("").unwrap(), None);
    assert_eq!(parse_port("   ").unwrap(), None);
    assert_eq!(parse_port(" 2222 ").unwrap(), Some(2222));
    assert_eq!(parse_port("65535").unwrap(), Some(65535));
    // Zero parses; the domain validation (Server::validate) is what rejects it.
    assert_eq!(parse_port("0").unwrap(), Some(0));
    for bad in ["65536", "-1", "22a", "abc", "2 2"] {
        assert!(matches!(parse_port(bad), Err(ServerError::InvalidPort)), "{bad}");
    }
}

#[test]
fn test_servers_error_focuses_offending_form_field() {
    use crate::servers::ServerError;
    use crate::ui::views::servers_ctrl::{ServerFormKind, error_field};
    let server = ServerFormKind::Server(None);
    let cmd = ServerFormKind::Command { server_id: 1, edit: None };
    assert_eq!(error_field(server, &ServerError::EmptyTarget), Some(1));
    assert_eq!(error_field(server, &ServerError::TargetHasWhitespace), Some(1));
    assert_eq!(error_field(server, &ServerError::TargetStartsWithDash), Some(1));
    assert_eq!(error_field(server, &ServerError::InvalidPort), Some(2));
    assert_eq!(error_field(cmd, &ServerError::EmptyCommand), Some(1));
    // Storage failures are not about one field: focus stays where it is.
    assert_eq!(error_field(server, &ServerError::Storage("x".into())), None);
    assert_eq!(error_field(cmd, &ServerError::InvalidPort), None);
}

#[test]
fn test_servers_selection_clamping_and_scroll_follow() {
    use crate::ui::views::servers_ctrl::{clamp_index, scroll_for_selection};
    assert_eq!(clamp_index(5, 0), 0);
    assert_eq!(clamp_index(5, 3), 2);
    assert_eq!(clamp_index(1, 3), 1);
    // Visible window of 4 rows starting at scroll 2 covers rows 2..=5.
    assert_eq!(scroll_for_selection(3, 2, 4), 2);
    assert_eq!(scroll_for_selection(1, 2, 4), 1);
    assert_eq!(scroll_for_selection(6, 2, 4), 3);
    assert_eq!(scroll_for_selection(0, 0, 0), 0);
}

#[test]
fn test_servers_delete_needs_a_second_matching_press() {
    use crate::ui::renderer::ServerDeleteTarget as T;
    use crate::ui::app::CONFIRM_WINDOW;
    use crate::ui::views::servers_ctrl::is_delete_confirmed;
    use std::time::Instant;
    let now = Instant::now();
    assert!(!is_delete_confirmed(None, T::Server(1)));
    assert!(is_delete_confirmed(Some((T::Server(1), now)), T::Server(1)));
    assert!(!is_delete_confirmed(Some((T::Server(1), now)), T::Server(2)));
    assert!(!is_delete_confirmed(Some((T::Command(1), now)), T::Server(1)));
    if let Some(old) = now.checked_sub(CONFIRM_WINDOW + std::time::Duration::from_millis(50)) {
        assert!(!is_delete_confirmed(Some((T::Server(1), old)), T::Server(1)));
    }
}

#[test]
fn test_servers_shortcut_default_and_no_default_collisions() {
    let def = Config::default();
    assert_eq!(def.servers_shortcut().format(), "Ctrl+Shift+O");
    assert_eq!(def.servers_font_size, def.commands_font_size);
    // Older config.toml files without the new keys keep loading with the defaults.
    let legacy: Config = toml::from_str("theme = \"tokyo-night\"\nshortcut_commands = \"Ctrl+P\"\n").unwrap();
    assert_eq!(legacy.shortcut_servers, "Ctrl+Shift+O");
    assert_eq!(legacy.servers_font_size, 18.0);
    // A garbage value falls back to the default instead of disabling the shortcut.
    let mut bad = Config::default();
    bad.shortcut_servers = "nonsense".to_string();
    assert_eq!(bad.servers_shortcut(), def.servers_shortcut());
    // Hard-wired Ctrl+Shift letters in ui/views/terminal_ctrl.rs (copy, paste, search, rename,
    // reload, theme, monitor, commands). Keep in sync with that file; the default must avoid them.
    let sv_fmt = def.servers_shortcut();
    for letter in ['c', 'v', 'f', 'e', 'r', 'k', 'p', 's'] {
        let hard_wired = crate::config::Shortcut::parse(&format!("Ctrl+Shift+{}", letter.to_ascii_uppercase())).unwrap();
        assert_ne!(sv_fmt, hard_wired, "Servers default collides with Ctrl+Shift+{letter}");
    }
    // Config reload stays Ctrl+Shift+R and no other tab shortcut equals the Servers one.
    let sv = def.servers_shortcut();
    for other in [
        def.commands_shortcut(),
        def.monitor_shortcut(),
        def.usage_shortcut(),
        def.docker_shortcut(),
        def.git_shortcut(),
        def.history_shortcut(),
    ] {
        assert_ne!(other, sv);
    }
}
