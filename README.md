# supadog

Memory, load, stuck-process, and agent-chat watchdog for macOS and Linux. It watches the signals that actually precede a freeze, identifies **which agent chats/workloads own the memory**, and only auto-trims clearly safe/stuck work.

Built by [Supaplane](https://github.com/supaplane). Native Rust implementation with a GPUI desktop app. Written clean-room from documented behaviour; see [docs/CLEAN_ROOM.md](docs/CLEAN_ROOM.md).

## Features

- **Pressure-first health signal** — reads macOS `kern.memorystatus_vm_pressure_level` (normal/warning/critical) and `kern.memorystatus_level`, plus swap, compressed/wired memory, load per core, and Linux PSI/memory stats.
- **Stuck + zombie detection** — counts `U` (uninterruptible) and `Z` (zombie) processes and groups them by owning tree, so wedged simulator runtimes are obvious.
- **Agent-harness attribution** — maps chat/session resource use for Agent Orchestrator, T3 Code, OpenCode/OpenChamber, Claude Code, and Codex.
- **No double-counted pools** — shared servers are charged **once** as a pool. Per-chat RSS is only shown when a unique process tree can be attributed; otherwise the UI says shared/pooled.
- **Safe action ladder** — stuck `simctl` and wedged simulator cleanup, detached AO host cleanup, idle AO session exits via AO's own CLI, and emergency idle-app closing behind an HID-idle gate. Every kill revalidates **PID + start time + command** before `SIGTERM` and again before `SIGKILL`. Dry-run never signals.
- **Native desktop app** — a GPUI window (health, workloads, sessions, stuck groups, remote peers, dry-run cleanup preview with explicit confirmation, doctor) that polls off the UI thread.
- **Read-only remote status** — `supadog serve` exposes `GET /v1/health`, `/v1/status`, `/v1/sessions` from snapshots on `127.0.0.1`, authenticated by per-device bearer tokens (stored hashed). Mutations are local-only. Put it behind Tailscale Serve or an SSH tunnel; no Funnel.
- **Admission gate** — `supadog gate -- <command>` waits while pressure is EMERGENCY, then runs the command.

## Quick start

```bash
export PATH="$HOME/.cargo/bin:$PATH"
cargo build --release -p supadog-cli -p supadog-gpui
./target/release/supadog doctor
./target/release/supadog status
./target/release/supadog workloads
./target/release/supadog sessions
./target/release/supadog stuck
./target/release/supadog check --dry-run --verbose
./target/release/supadog install            # launchd (macOS) or systemd (Linux)
./target/release/supadog-desktop            # native GPUI window
```

`install` copies the Rust binary to `~/.local/share/supadog`, links `~/.local/bin/supadog`, and installs a daemon (`io.supaplane.supadog`) that runs `check` every 30 seconds. Use `supadog install --with-server` to also install the read-only API service (`io.supaplane.supadog.server`) on `127.0.0.1:8787`.

## Remote devices

```bash
# Host:
supadog token create laptop
supadog serve --bind 127.0.0.1 --port 8787
tailscale serve --bg --https=8787 http://127.0.0.1:8787

# Client:
printf '%s' "$TOKEN" | supadog remote add armbook https://armbook-pro.tailnet.ts.net:8787 --token-stdin
supadog status armbook
supadog remote status
```

Tokens are shown once and stored **hashed** on the host. The server never runs probes or actions; remote views are observe-only. Snapshots omit prompts, environment variables, and file contents; command lines and PIDs are omitted unless `privacy` flags opt in locally.

## Commands

| Command | Purpose |
|---|---|
| `supadog status [remote] [--json]` | Current health + top workloads |
| `supadog sessions [remote] [--json]` | Chat/session list with RSS/pooled flags |
| `supadog workloads [remote] [--json]` | Process workloads grouped by chat/app/pool |
| `supadog stuck [remote] [--json]` | Stuck (`U`) and zombie (`Z`) groups |
| `supadog check [--dry-run] [--verbose]` | One watchdog pass (daemon entry point) |
| `supadog serve [--bind] [--port]` | Read-only JSON API |
| `supadog token create/list/revoke` | Manage per-device remote tokens |
| `supadog remote add/list/remove/status` | Manage/query remote peers |
| `supadog gate -- <command>` | Wait out EMERGENCY pressure, then exec |
| `supadog doctor` | Check install, harnesses, and service state |
| `supadog install [--with-server]` | Install daemon services |
| `supadog uninstall` | Remove daemon services |
| `supadog config` | Print effective config + paths |

Desktop shortcuts: `Cmd-R` refresh, `Cmd-1…6` switch views, `Esc` clear selection, `Cmd-Q` quit.

## Configuration

Config: `~/.config/supadog/config.json` (optional; defaults apply when absent). State/logs: `~/.local/state/supadog/` (`status.json`, `workloads.json`, `supadog.log`, `audit.jsonl`, `tokens.json`, `supadog.lock`). Overrides: `SUPADOG_CONFIG_DIR`, `SUPADOG_STATE_DIR`.

## Design notes

See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md), [docs/FEATURES.md](docs/FEATURES.md), and [docs/CLEAN_ROOM.md](docs/CLEAN_ROOM.md).

## License

MIT. Copyright (c) 2026 Supaplane. See [LICENSE](LICENSE).
