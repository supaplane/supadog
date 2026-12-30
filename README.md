# memwatch

Memory, load, stuck-process, and agent-chat watchdog for macOS and Linux. It watches the signals that actually precede a freeze, identifies **which agent chats/workloads own the memory**, and only auto-trims clearly safe/stuck work.

Built by [echoHello](https://github.com/echohello-dev). Written clean-room from public feature descriptions; see [docs/CLEAN_ROOM.md](docs/CLEAN_ROOM.md).

## Features

- **Pressure-first health signal** — reads macOS `kern.memorystatus_vm_pressure_level` (normal/warning/critical) and `kern.memorystatus_level`, plus swap, compressed/wired memory, load per core, and Linux PSI/memory stats.
- **Stuck + zombie detection** — counts `U` (uninterruptible) and `Z` (zombie) processes and groups them by owning tree, so wedged simulator runtimes are obvious.
- **Agent-harness attribution** — maps chat/session resource use for:
  - Agent Orchestrator (`ao session top --json` + `ao pty-host`/`agent-process` trees)
  - T3 Code (`statev2.sqlite` threads + T3 process pool)
  - OpenCode/OpenChamber (`opencode.db` sessions + shared server pools)
  - Claude Code (`~/.claude/sessions/*.json` + process trees)
  - Codex (`~/.codex/state_5.sqlite` + open rollout transcripts)
- **No double-counted pools** — shared Codex/OpenCode/T3/AO servers are charged **once** as a pool. Per-chat RSS is only shown when a unique process tree can be attributed; otherwise the UI says shared/pooled.
- **Safe action ladder**
  - Always: terminate stuck `simctl` commands and genuinely wedged iOS Simulator runtimes (skips simulators with a custom app/test or CPU activity), plus detached AO `chat-host` trees.
  - WARN: also exits idle AO sessions older than 30 minutes (10 minutes only in severe emergency) via AO’s own CLI, revalidating state first.
  - EMERGENCY: also closes known idle desktop apps when HID input has been idle for 5+ minutes.
  - Every process kill revalidates **PID + start time + command** before `SIGTERM`, then again before `SIGKILL`.
- **Read-only remote status** — `memwatch serve` exposes `GET /v1/health`, `/v1/status`, `/v1/sessions` from snapshots on `127.0.0.1`, authenticated by per-device bearer tokens. Mutations are local-only. Put it behind Tailscale Serve or an SSH tunnel; no Funnel.
- **Remote client** — `memwatch remote add <name> <url> --token-stdin`, then `memwatch status <name>`, `memwatch workloads <name>`, `memwatch stuck <name>`, or `memwatch remote status` to fan out to all peers.
- **Admission gate** — `memwatch gate -- <command>` waits while memory/load is EMERGENCY, then runs the command.
- **No third-party dependencies** — Python 3.9+ standard library only.

## Quick start

```bash
git clone https://github.com/echohello-dev/memwatch.git
cd memwatch
./memwatch doctor
./memwatch status
./memwatch workloads          # process groups by chat/app/pool
./memwatch sessions           # chat metadata + per-chat attribution
./memwatch stuck              # U/Z process groups
./memwatch check --dry-run --verbose
./memwatch install            # launchd (macOS) or systemd (Linux)
```

`install` copies to `~/.local/share/memwatch`, links `~/.local/bin/memwatch`, and installs a daemon (`io.echohello.memwatch`) that runs `check` every 30 seconds.

Use `./memwatch install --with-server` to also install the read-only API service on `127.0.0.1:8787`.

## Remote devices

**Host (this Mac):**

```bash
memwatch token create laptop
memwatch serve --bind 127.0.0.1 --port 8787
# recommended: expose only over your tailnet with TLS
tailscale serve --bg --https=8787 http://127.0.0.1:8787
```

**Client (another device):**

```bash
printf '%s' "$TOKEN" | memwatch remote add armbook https://armbook-pro.tailnet.ts.net:8787 --token-stdin
memwatch status armbook
memwatch remote status
```

Notes:
- Tokens are stored **hashed** on the host; the token is shown once when created.
- The server never runs probes or actions; it only serves the latest `check` snapshot and flags stale snapshots.
- Do **not** use Tailscale Funnel or bind `0.0.0.0`. Without Tailscale, use `ssh -L 127.0.0.1:8787:127.0.0.1:8787 host`.
- Remote snapshots exclude command lines, prompts, environment variables, and file contents.

## Commands

| Command | Purpose |
|---|---|
| `memwatch status [remote] [--json]` | Current health + top workloads |
| `memwatch sessions [remote] [--json]` | Chat/session list with RSS/pooled flags |
| `memwatch workloads [remote] [--json]` | Process workloads grouped by chat/app/pool |
| `memwatch stuck [remote] [--json]` | Stuck (`U`) and zombie (`Z`) groups |
| `memwatch check [--dry-run] [--verbose]` | One watchdog pass (daemon entry point) |
| `memwatch serve [--bind] [--port]` | Read-only JSON API |
| `memwatch token create/list/revoke` | Manage per-device remote tokens |
| `memwatch remote add/list/remove/status` | Manage/query remote peers |
| `memwatch gate -- <command>` | Wait out EMERGENCY pressure, then exec |
| `memwatch doctor` | Check install, harnesses, and service state |
| `memwatch install [--with-server]` | Install daemon services |
| `memwatch uninstall` | Remove daemon services |
| `memwatch config` | Print effective config + paths |

## Configuration

Config: `~/.config/memwatch/config.json` (optional; defaults are used if absent).  
State/logs: `~/.local/state/memwatch/` (`status.json`, `workloads.json`, `memwatch.log`, `audit.jsonl`, `tokens.json`).

Key thresholds:

```json
{
  "thresholds": {
    "warn_free_pct": 18,
    "emergency_free_pct": 8,
    "warn_swap_gb": 24,
    "emergency_swap_gb": 34,
    "warn_stuck": 30,
    "emergency_stuck": 80,
    "warn_zombie": 30,
    "emergency_zombie": 80,
    "warn_load_per_core": 8,
    "emergency_load_per_core": 24
  }
}
```

Also configurable: idle AO minutes, max AO exits per pass, detached-host age, simulator stuck threshold, known idle desktop apps, harness paths, SQLite timeout, and privacy flags.

## Design notes

See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for the collector/attribution/action/API design and [docs/FEATURES.md](docs/FEATURES.md) for the OSS feature matrix and clean-room rationale.

## License

MIT
