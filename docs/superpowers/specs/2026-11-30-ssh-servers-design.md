# SSH Servers tab — design

**Status:** approved 2026-11-30 · **Size:** feature (3 tasks)

## Intent
The user wants a new utility tab where they add remote servers by hand (not read from
`~/.ssh/config`), each with a list of saved commands. Clicking Connect opens an SSH
session in a normal terminal tab. Clicking a saved command sends it **into that live
session** (same connection, keeps the remote cwd/env/sudo). If no session is open, it
connects and runs the command as the first thing in a new session.

## Goals
- Servers tab (utility button + shortcut), modelled on the Commands tab.
- Server entry: name (optional alias), `user@host`, port (optional, default 22),
  identity file (optional), startup command (optional), list of saved commands
  (each: optional name + command text). Persisted in `servers.toml`.
- Add / edit / delete servers and their commands from the tab.
- Connect → new terminal tab whose PTY program is the system `ssh` itself (no local shell
  in between). The tab is tagged with the server id.
- Run command → typed into the server's live session tab + `\r`, and that tab becomes
  active. With no live session, connect with the command as the remote command, followed
  by an interactive login shell so the session stays open.
- SSH tabs are visually marked in the tab bar and show the server name.
- SSH tabs do **not** auto-close when `ssh` exits, so errors like
  `Permission denied` stay readable; they show as disconnected.

## Non-goals
- Reading `~/.ssh/config`, storing passwords or passphrases (ssh prompts in the tab).
- An SSH library (`russh` etc.): always the system `ssh` binary.
- Reachability polling, remote file browsing, SFTP, port forwarding UI.
- Remote-aware clickable paths/breadcrumbs (follow-up; see Gotchas).

## Anti-goals
- Never write saved-command bytes into a session while `ssh` might be at a password
  / host-key prompt. That is why "no session" uses ssh's remote-command argument
  instead of typing into a fresh tab.
- Never type into a session whose grid is on the alternate screen (vim, htop, less):
  refuse with a toast `"<server> is busy in a full-screen app"`.
- No passing the ssh command line through `split_whitespace` (paths with spaces, quoted
  remote commands). Build an argv.
- Don't break existing tabs, `commands.toml`, or other utility tabs.
- No blinks (global UI rule): forms/sections expand, list rows animate if the codebase
  already has the facility for it; no empty state flashed before `servers.toml` loads.

## Design

### Task 1 — `src/servers/` domain + storage + argv, and an argv PTY spawn
- New module `src/servers/` mirroring `src/commands/` layout: `domain.rs`, `ports.rs`,
  `service.rs`, `infra/toml_store.rs`, `mod.rs`; registered in `src/lib.rs`.
- Domain:
  - `Server { id: u64, name: String, target: String /* user@host or host */, port: Option<u16>,
    identity_file: String, startup_command: String, commands: Vec<ServerCommand> }`
  - `ServerCommand { id: u64, name: String, command: String }`
  - `display_name()` on both: trimmed name, else target / command (same rule as
    `ManagedCommand::display_name`).
  - Validation: target non-empty, no whitespace, must not start with `-`; port 1–65535; command text non-empty.
- `ssh_argv(server, remote_cmd: Option<&str>, home: Option<&Path>) -> Vec<String>` (pure; the
  caller passes `dirs::home_dir()` for `~` expansion):
  - `["ssh"]`, then `-p <port>` if set, `-i <expanded identity>` if set (expand `~` with
    the existing `expand_directory_with_home` helper or equivalent), then
    `-t` **only** when a remote command is present, then `--`, then `target` (so a
    dash-leading target can never be parsed as an ssh option), then the remote
    command as ONE argv element:
    `"<cmd>\nexec \"${SHELL:-/bin/sh}\" -l"` (newline separated, so commands ending in
    `;`, `&`, `&&` or a `# comment` still work).
  - Remote command = the clicked command if any; otherwise the startup command if set;
    when both exist (run-command with no session and a startup command), join as
    `"<startup>\n<cmd>"`.
- Storage `servers.toml` next to `commands.toml` (`dirs::config_dir()/itsadri-terminal/`),
  serde with `#[serde(default)]` on optional fields so hand-edited files load; missing file →
  empty list. IDs stable across save/load. Duplicate server/command ids in a hand-edited file are
  renumbered in memory on load (first kept); nothing is written until a real mutation.
  If the file exists but fails to load, `ServerManager.load_error: Option<String>` is set and
  the first save first copies the file to `servers.toml.bak` (or `.bak.1`, `.bak.2`, ... —
  never overwriting an existing backup); if the backup fails, the save is refused.
- Service: load, add/update/delete server, add/update/delete command on a server, save after
  each mutation.
- PTY: add `TerminalTab::spawn_program(cols, rows, max_scrollback, argv: &[String],
  initial_cwd, on_wake)` in `src/terminal/infra/portable_pty.rs`, sharing the env setup
  (TERM, COLORTERM, ITSADRI_TERMINAL, macOS LANG) with `spawn` via a private helper — no
  duplicated env block. Add `pub server_id: Option<u64>` on `TerminalTab` (None for normal tabs).
- Tests (in `src/tests.rs` like the existing command persistence test): toml round-trip incl.
  commands and ids; file without optional keys loads; `ssh_argv` for: bare host; port +
  identity with `~`; remote command → `-t` and single trailing element; startup+command join;
  `display_name` fallbacks; validation rejects empty/whitespace target and port 0.

### Task 2 — Servers tab UI
- Follow the Commands tab pattern exactly: `src/ui/views/servers_ctrl.rs` (state, keys,
  clicks) + `src/ui/views/servers_render.rs`; `ServersViewState` in `src/ui/renderer.rs`;
  hit zones in `TabBarHitZones`; open/close mutual exclusion with the other utility tabs in
  `src/ui/app.rs` (every place that sets `self.commands.open = false` must do the same for
  servers, and vice versa).
- `UtilButton::Servers`, name "Servers", placed right after Commands. Icon: Lucide `server`
  glyph added to `assets/icons/lucide-subset.ttf` (re-subset from Lucide 1.80.0 keeping the
  existing glyphs and codepoints; add `icon::SERVERS`). If the font cannot be regenerated in
  this environment, STOP and report — do not substitute another glyph silently.
- Config: `shortcut_servers` default `"Ctrl+Shift+O"`, `servers_shortcut()`,
  `servers_font_size` with default equal to the Commands one; add `Servers` to
  `SettingsShortcutTarget` and `SettingsFontTarget` and the Settings rows.
- Layout: left list of servers (row title = display name, subtitle = `target[:port]`, a dot
  showing connected when a live tab has its `server_id`); right pane for the selected
  server: header with **Connect** and **Edit**/**Delete**, then its saved commands, each with
  **Run**, **Edit**, **Delete**, and an **Add command** button. Empty state only after load.
- Forms: server form (Name, Target, Port, Identity file, Startup command) and command form
  (Name, Command), reusing `text_input.rs` and the Commands form behaviour (Tab cycles fields,
  Enter submits, Esc cancels, opens focused on the first required field). Inline validation
  message from the domain errors.
- Keyboard: ↑/↓ select server, Enter = Connect, `a` add server, `e` edit, Delete removes with
  the same confirm pattern Commands/agents use (no browser-style dialogs).
- In this task Connect/Run may call stub methods on `App` (`connect_server(id)`,
  `run_server_command(server_id, cmd_id)`) that only toast; Task 3 implements them.

### Task 3 — Session wiring
- `App::connect_server(id)`: if a non-exited tab has `server_id == Some(id)`, select it.
  Else if an exited tab with that id exists, replace it in place (same index) with a new
  session; else spawn a new tab via `spawn_program(ssh_argv(server, startup))`, cwd = home.
  Toast `"Connecting to <name>"`. Close the Servers tab and show the terminal.
- `App::run_server_command(server_id, cmd_id)`:
  - live tab exists and its grid is **not** alt-screen → `write_bytes(cmd + "\r")`, select the
    tab, toast `"<name>: <cmd display name>"`.
  - live tab on alt screen → toast busy, don't write, don't switch.
  - no live tab → connect with `ssh_argv(server, Some(cmd))` (startup joined in), same
    replace-in-place rule.
- Auto-close in `user_event` (`PtyWake`, `src/ui/app.rs` ~1464): skip tabs with
  `server_id.is_some()`; they stay with `exited` set. Closing them manually works as today.
- Tab bar: `TabSummary` gains `remote: bool`; SSH tabs draw the server icon before the title
  and use `custom_title = display name` at spawn so the title is the server name.
  Exited SSH tabs render with the existing exited styling plus "(disconnected)".
- Pressing Enter in an exited SSH tab reconnects (same replace-in-place) — small, keeps the
  "disconnected" state actionable.

## Done when (Definition of Done, each task)
- `cargo build --locked` with no new warnings; `cargo test --locked` passes (CI runs that).
- Task 1: the listed tests exist and pass.
- Task 2/3: code paths compile and are reachable; supervisor walks every `commands.open`
  site to confirm servers mutual exclusion; manual GUI check items listed in the final
  report (the user checks the GUI; agents cannot).
- Do not commit. Leave changes in the working tree.

## Gotchas
- Breadcrumbs/clickable paths use the local cwd; in SSH tabs they point to local paths.
  Out of scope, but don't let it crash: `cwd_path()` of an ssh process is just the local
  cwd, which is harmless.
- `ssh` with `-t` and a remote command + `exec $SHELL -l` keeps the session interactive.
- Keep `Ctrl+Shift+R` (config reload) untouched; `Ctrl+Shift+O` must not collide with the hard-wired Ctrl+Shift letters in terminal_ctrl.rs (c v f e r k p s) — verify.

## Left to builder
Pixel layout, exact colours, hint texts, icon-font tooling choice.

## Task 3 implementation notes
- `ssh_argv(server, remote_cmd, home)` takes `dirs::home_dir()`; `connect_server` passes `None` since
  ssh_argv already folds the startup command in.
- Decisions are pure: `connect_action` / `run_action` in `servers_ctrl.rs`; tab label via `tab_label` in `tab_bar.rs`.
- Selecting an already-live session toasts "Switched to <name>" (spec only said select).
- A key press other than Enter in a disconnected SSH tab is swallowed (not written to the dead PTY).
- Review fixes: `run_action` takes `LiveShell` (Prompt / AltScreen / AuthPrompt). `looks_like_auth_prompt`
  checks the cursor line (password/passphrase prompt ending in ':' or "(yes/no") and refuses with
  "<server> is waiting for login". Sending uses `TerminalTab::send_command_line` (Ctrl+U, cmd, Enter),
  shared with the history palette.
- `TerminalTab::is_disconnected_remote()` / `TabSummary::disconnected()` are the single rule; paste, file drop,
  wheel reports, `cd_to_path` and history-palette writes are skipped for disconnected SSH tabs.
- Closing a live SSH tab uses the existing close-again confirm; a disconnected tab closes immediately.
- Tab label fitting measures with the drawing style (`FontEngine::measure_text_styled`).
- `looks_like_auth_prompt(prev, line)` also covers verification code / passcode / "PIN for" / "please type 'yes'", and checks the row above for wrapped prompts.
- Wheel on a disconnected SSH tab scrolls local scrollback. `TerminalTab::is_live_remote()` drives the close confirm ("SSH session open — close again to confirm").
