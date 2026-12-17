# Second Panel Server — v1 Design Spec

**Date:** 2026-12-17  
**Project:** `itsadri-terminal` (`rust-terminal`)  
**Companion Client:** `second-panel-android` (Android tablet over LAN)

---

## 1. Goal

Expose a local-network API from `itsadri-terminal` so an Android tablet (`second-panel-android`) acts as a live secondary dashboard and control deck for the host machine.

It reuses `itsadri-terminal`'s existing vertical bounded contexts (`usage`, `monitor`, `agents`, `commands`, `docker`, `servers`) while introducing an extensible **typed shortcuts** model (`open_app`, `open_url`, `run_command`, `run_in_terminal`, future `system` actions) so desktop/OS actions are first-class citizens without duplicating collectors in a separate repo.

---

## 2. Execution Modes

Both modes share the exact same `panel::PanelServer` engine:

1. **Embedded in GUI** (`[panel] enabled = true` in `config.toml`)
   - Starts in a background thread when `itsadri-terminal` opens.
   - Connects directly to live GUI capabilities:
     - In-terminal `TabProbeInput` for accurate agent tab states
     - Live `ApprovalServer` (approving/denying from the tablet resolves the hook immediately and clears the sidebar card)
     - Opening/running commands in a new terminal tab (`in_terminal = true`)
   - Settings tab displays status, LAN URL (`http://<lan-ip>:<port>`), masked token, regenerate/copy button, and QR payload.

2. **Headless daemon** (`itsadri-terminal --panel-server [--panel-bind 0.0.0.0] [--panel-port 7842]`)
   - Runs without `winit` / GUI window (can be launched via `launchd` on macOS or `systemd --user` on Linux).
   - Serves `usage`, `monitor`, external `agents`, `commands`, `shortcuts`, `docker`, and `servers`.
   - Prints LAN URL, pairing token, and an ASCII QR code to stdout on startup.
   - If the GUI later opens while the port is already bound, the GUI detects `AddrInUse` cleanly and reports that an external panel server is already running.

---

## 3. Architecture & Dependencies

Follows `rust-terminal`'s DDD layout and lightweight philosophy:

```
src/panel/
├── mod.rs          # Public exports
├── domain.rs       # Wire DTOs (v1), PanelConfig, Shortcut/ShortcutAction, PairingInfo, errors
├── ports.rs        # PanelBridge trait (GUI vs headless capabilities), ShortcutStore trait
├── service.rs      # Snapshot aggregation, background pollers, event fan-out, action dispatch
└── server.rs       # std::net::TcpListener HTTP/1.1 + SSE server (zero async runtime bloat)
```

### Dependencies
- Add `serde_json = "1"` to `Cargo.toml`.
- No `tokio`, `axum`, or `tungstenite` required: a local LAN panel serves 1–3 devices, so `std::net::TcpListener` + thread-per-connection HTTP/1.1 + Server-Sent Events (`text/event-stream`) keeps compile times fast, binary size small, and avoids runtime conflicts with `winit`.
- Optional tiny QR generator (`qrcode` with `default-features = false`) for CLI ASCII QR and Settings QR rendering.

---

## 4. Pairing, Configuration & Security

### `config.toml`
```toml
[panel]
enabled = false
bind = "0.0.0.0"
port = 7842
token = "" # Auto-generated 32-byte random hex on first enable if empty
```

### `panel_shortcuts.toml`
Stored alongside `commands.toml` and `servers.toml` in the app config directory:
```toml
[[shortcuts]]
id = "open-spotify"
label = "Spotify"
group = "Apps"
icon = "music"
color = "green"
[shortcuts.action]
type = "open_app"
app = "Spotify"

[[shortcuts]]
id = "open-github"
label = "GitHub"
group = "Web"
icon = "globe"
[shortcuts.action]
type = "open_url"
url = "https://github.com"

[[shortcuts]]
id = "cargo-test"
label = "Run Tests"
group = "Dev"
icon = "terminal"
[shortcuts.action]
type = "run_command"
command = "cargo test --locked"
directory = "~/StudioProjects/rust-terminal"
in_terminal = true
```

### Pairing QR Payload
JSON encoded in the QR code scanned once by `second-panel-android`:
```json
{
  "v": 1,
  "host": "MacBook-Pro-6",
  "url": "http://192.168.1.42:7842",
  "token": "<64-char-hex>"
}
```

### Discovery & Daemon
- **mDNS / Bonjour:** advertises `_itsadri-panel._tcp` (TXT `v=1`, `host=<hostname>`) via `dns-sd` on macOS or `avahi-publish-service` on Linux whenever bound to a non-loopback address. Android clients can discover it with `NsdManager`.
- **QR Pairing:** rendered in Settings tab and as compact Unicode blocks in `--panel-server` stdout.
- **User Daemon:** `itsadri-terminal --install-panel-service` / `--uninstall-panel-service` manages a macOS LaunchAgent (`dev.itsadri.terminal-panel`) or Linux `systemd --user` unit (`itsadri-terminal-panel.service`).

### Security Rules
- Every `/api/v1/*` route except `GET /api/v1/health` requires `Authorization: Bearer <token>` verified in constant time.
- **No arbitrary shell execution endpoint.** The tablet can only trigger:
  - Pre-configured shortcut IDs (`panel_shortcuts.toml`)
  - Saved command IDs (`commands.toml`)
  - Saved Docker Compose directory IDs (`docker.toml`)
  - Saved server IDs / saved server command IDs (`servers.toml`)
  - Pending approval IDs (`allow` / `deny`)
  - Process signals (`SIGTERM` / `SIGKILL`) guarded by `MonitorError::ProtectedPid` (`pid > 1`).

---

## 5. HTTP + SSE API Contract (`v1`)

### Read & Stream Endpoints
| Method | Path | Auth | Description |
|---|---|---|---|
| `GET` | `/api/v1/health` | No | `{ "ok": true, "protocol": 1, "version": "0.1.0", "host": "...", "mode": "gui" \| "headless" }` |
| `GET` | `/api/v1/snapshot` | Yes | Full initial state: `host`, `usage`, `monitor`, `system`, `tabs`, `agents`, `approvals`, `commands`, `shortcuts`, `docker`, `servers`, `git` |
| `GET` | `/api/v1/usage?range=5h\|24h\|7d\|30d\|all` | Yes | Usage & subscription quotas (`quota_5h`, `quota_weekly`, tokens, cost, top models) |
| `GET` | `/api/v1/monitor?sort=cpu\|mem\|pid\|name&limit=30&q=` | Yes | CPU, cores, history, RAM/swap, disks, filtered/sorted processes |
| `GET` | `/api/v1/system` | Yes | Live host audio (volume/mute), battery, and now-playing media state |
| `GET` | `/api/v1/tabs` | Yes | Open GUI terminal tabs (title, CWD, active, bell, agent badge, tail lines) |
| `GET` | `/api/v1/tabs/{index}/tail?lines=40` | Yes | Last N non-empty output lines of a terminal tab |
| `GET` | `/api/v1/git` | Yes | Local Git repositories across configured `git_scan_roots` (branch, dirty, ahead/behind) |
| `GET` | `/api/v1/commands` | Yes | List all saved commands (`commands.toml`) |
| `GET` | `/api/v1/docker/containers/{id}/logs?tail=50` | Yes | Last N log lines of a local Docker container |
| `GET` | `/api/v1/servers/{id}/stacks/{stack}/logs?tail=50` | Yes | Last N log lines of an inspected remote VPS Compose stack over SSH |
| `GET` | `/api/v1/events` | Yes | **SSE stream** (`text/event-stream`) pushing live updates |

### SSE Event Types (`GET /api/v1/events`)
- `event: monitor` — every 2 s (CPU, memory, top N processes)
- `event: system` — every 5 s or after any system action (volume, mute, battery, now-playing)
- `event: tabs` — every 2 s in GUI mode (open tabs, active flag, bell, tail preview, agent badge)
- `event: agents` — every 2 s (active agents list + statuses + tab tail lines)
- `event: usage` — every 15 s or on manual refresh (5h + weekly quotas & token stats)
- `event: approval_requested` — immediate push when a `PreToolUse` hook connects
- `event: approval_dismissed` — immediate push when resolved elsewhere (e.g. GUI sidebar or ntfy)
- `event: commands` — on status/log change of saved commands
- `event: shortcuts` — immediately when shortcuts are created, updated, reordered, or deleted
- `event: docker` — every 5 s or on compose action change (compose dirs + running containers)
- `event: servers` — on server list / VPS inspection update
- `event: git` — every 15 s (when `git_scan_roots` is configured) or on manual refresh / repo action
- `event: ping` — every 15 s keep-alive

### Action Endpoints
| Method | Path | Body | Description |
|---|---|---|---|
| `POST` | `/api/v1/usage/refresh` | `{}` | Trigger immediate usage/quota rescan |
| `POST` | `/api/v1/monitor/processes/{pid}/signal` | `{ "signal": "term" \| "kill" }` | Send `SIGTERM` or `SIGKILL` |
| `POST` | `/api/v1/agents/approvals/{id}` | `{ "decision": "allow" \| "deny" }` | Resolve a live agent approval |
| `POST` | `/api/v1/agents/{pid}/stop` | `{}` | Send `SIGTERM` to an agent PID |
| `POST` | `/api/v1/commands` | `{ "name": "...", "command": "...", "directory": "..." }` | Create a saved command, persists & broadcasts `commands` |
| `PUT` | `/api/v1/commands/{id}` | `{ "name": "...", "command": "...", "directory": "..." }` | Update a saved command, persists & broadcasts `commands` |
| `DELETE` | `/api/v1/commands/{id}` | `{}` | Stop (if running) & delete a saved command, persists & broadcasts `commands` |
| `POST` | `/api/v1/commands/{id}/start` | `{}` | Start saved command |
| `POST` | `/api/v1/commands/{id}/stop` | `{}` | Stop running saved command |
| `GET` | `/api/v1/shortcuts` | `{}` | List all configured shortcuts (`panel_shortcuts.toml`) |
| `POST` | `/api/v1/shortcuts` | `ShortcutInput` | Create a new shortcut (auto-slugs `id` if omitted), persists & broadcasts `shortcuts` |
| `PUT` | `/api/v1/shortcuts/{id}` | `ShortcutInput` | Update an existing shortcut, persists & broadcasts `shortcuts` |
| `DELETE` | `/api/v1/shortcuts/{id}` | `{}` | Delete a shortcut, persists & broadcasts `shortcuts` |
| `POST` | `/api/v1/shortcuts/reorder` | `{ "ids": [...] }` | Reorder shortcuts grid, persists & broadcasts `shortcuts` |
| `POST` | `/api/v1/system/action` | `{ "op": "...", "value"?: 60, "text"?: "..." }` | Execute system control (`volume_up/down/mute/set`, `brightness_up/down`, `media_play_pause/next/prev`, `lock_screen`, `sleep_display`, `toggle_dnd`, `paste_text`, `keystroke`) |
| `POST` | `/api/v1/tabs/{index}/focus` | `{}` | Focus a GUI terminal tab and bring window to front |
| `POST` | `/api/v1/tabs/{index}/input` | `{ "key"?: "ctrl_c", "text"?: "y", "enter"?: true }` | Send quick key or text input to a GUI terminal tab |
| `POST` | `/api/v1/shortcuts/{id}/trigger` | `{}` | Execute typed shortcut (`open_app`, `open_url`, `run_command`, `system`) |
| `POST` | `/api/v1/docker/compose/{id}/action` | `{ "action": "up" \| "down" \| "restart" \| "rebuild" }` | Run Docker Compose action |
| `POST` | `/api/v1/git/refresh` | `{}` | Rescan configured `git_scan_roots` and broadcast `git` |
| `POST` | `/api/v1/git/action` | `{ "path": "...", "action": "fetch" \| "pull" \| "open_terminal" }` | Run Git action on a scanned repository |
| `POST` | `/api/v1/servers/{id}/inspect` | `{}` | Trigger non-interactive SSH VPS Compose stack inspection |
| `POST` | `/api/v1/servers/{id}/stacks/{stack}/action` | `{ "action": "up" \| "restart" \| "down" }` | Run Docker Compose action on an inspected remote VPS stack over SSH |
| `POST` | `/api/v1/servers/{id}/commands/{cmd_id}/run` | `{}` | Run a saved server command (in GUI tab if embedded, or non-interactive SSH) |

---

## 6. Phased Implementation Plan

### Phase 1 — Core Server & Headless Mode (`rust-terminal`)
- Add `serde_json` dependency.
- Create `src/panel/{mod,domain,ports,service,server}.rs` with unit + HTTP integration tests.
- Add `[panel]` section to `src/config/domain.rs` (auto-generate token, backwards-compatible defaults).
- Add `--panel-server` CLI mode in `src/main.rs`.
- Wire `usage`, `monitor`, `agents`, `commands`, `shortcuts`, `docker`, `servers` services.

### Phase 2 — GUI Integration (`rust-terminal`)
- Start `PanelServer` from `TerminalApp` when `config.panel.enabled` is true.
- Wire `PanelBridge` to live `ApprovalServer`, open terminal tabs (`in_terminal = true`), and live tab probes.
- Add a **Second Panel** block in the Settings tab (enable toggle, port, LAN URL, token copy/regenerate, QR code).

### Phase 3 — Android Companion App (`second-panel-android`)
- Pairing screen (QR scan + manual URL/token fallback + connection test).
- Tablet-first Jetpack Compose dashboard consuming `/api/v1/snapshot` + `/api/v1/events` (SSE):
  - Agent Quotas (5h / weekly rings)
  - Live Agents + prominent Approve / Deny cards
  - System Monitor (CPU/RAM gauges + process list)
  - Shortcuts & Commands deck (grid of action tiles)
  - Docker & Servers view
