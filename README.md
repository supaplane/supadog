# supadog

Memory, load, stuck-process, and agent-chat watchdog for macOS and Linux. It watches the signals that actually precede a freeze, identifies **which agent chats/workloads own the memory**, and only auto-trims clearly safe/stuck work.

Built by [Supaplane](https://github.com/supaplane). Native Rust implementation with a GPUI desktop app. Written clean-room from documented behaviour; see [docs/CLEAN_ROOM.md](docs/CLEAN_ROOM.md).

## Features

- **Pressure-first health signal** — reads macOS `kern.memorystatus_vm_pressure_level` (normal/warning/critical) and `kern.memorystatus_level`, plus swap, compressed/wired memory, load per core, and Linux PSI/memory stats.
- **Stuck + zombie detection** — counts `U` (uninterruptible) and `Z` (zombie) processes and groups them by owning tree, so wedged simulator runtimes are obvious.
- **Agent-harness attribution** — maps chat/session resource use for Agent Orchestrator, T3 Code, OpenCode/OpenChamber, Claude Code, and Codex.
- **No double-counted pools** — shared servers are charged **once** as a pool. Per-chat RSS is only shown when a unique process tree can be attributed; otherwise the UI says shared/pooled.
- **Safe action ladder** — stuck `simctl` and wedged simulator cleanup, detached AO host cleanup, idle AO session exits via AO's own CLI, and emergency idle-app closing behind an HID-idle gate. Every kill revalidates **PID + start time + command** before `SIGTERM` and again before `SIGKILL`. Dry-run never signals.
- **Desktop and menu bar app**: a GPUI window that opens on what you can clean up, plus a small popover in the menu bar. See [Desktop app](#desktop-app).
- **Disk space**: finds caches, old build output in agent worktrees, unused Docker images and unavailable simulators. Lists first, deletes only what you confirm, and checks each item again right before deleting it.
- **Docker, databases and dev servers**: containers, ports, memory and CPU, with the chats that started or use them.
- **Advice from your own AI**: use a plan you already pay for (Claude, ChatGPT, Muse) or your own API key. Optional and off until you choose one.
- **MCP server**: `supadog mcp` gives your coding tools six read-only tools. The app can add it to them for you.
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
./target/release/supadog-desktop            # desktop and menu bar app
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
| `supadog disk [--json]` | What can be deleted, with sizes and IDs |
| `supadog disk clean <id>... [--safe] [--yes]` | Delete listed items. Without `--yes` it only shows them |
| `supadog disk big [folder] [--json]` | Biggest folders and files |
| `supadog check [--dry-run] [--verbose]` | One watchdog pass (daemon entry point) |
| `supadog serve [--bind] [--port]` | Read-only JSON API |
| `supadog token create/list/revoke` | Manage per-device remote tokens |
| `supadog remote add/list/remove/status` | Manage/query remote peers |
| `supadog gate -- <command>` | Wait out EMERGENCY pressure, then exec |
| `supadog doctor` | Check install, harnesses, and service state |
| `supadog install [--with-server]` | Install daemon services |
| `supadog uninstall` | Remove daemon services |
| `supadog config` | Print effective config + paths |
| `supadog mcp` | MCP server over standard input and output |

## Desktop app

```bash
sh scripts/bundle-macos.sh       # builds target/Supadog.app
open target/Supadog.app
```

| Page | What it is for |
|---|---|
| Clean up | What is frozen or left over, and one button to clear it |
| Chats, Programs | Who holds memory and CPU. A server shared by several chats is counted once |
| Docker and services | Containers, databases, model servers and dev servers, with the chats that use them |
| Disk | Free space, what can be deleted, and the biggest folders and files |
| Activity | CPU per core, memory, network and swap, live or over 1, 6 or 24 hours, with your limits drawn in. Click any graph for the programs behind it, and a program for its processes. Also the tokens your coding agents used, over up to 7 days |
| Machines | Other computers running supadog. Look only |
| AI and MCP | Choose a model for advice, and add supadog to your coding tools |
| Doctor, Settings | Checks with fixes; limits you drag on a graph of this Mac's history, with recommended ones; automatic cleanup, sounds, appearance, and setup again |

The four readings on Clean up and the graphs in the popover open the same close-up. Escape goes back one step.

### Looking back

Click a column in a graph to see that moment: the programs that ran, also ones that have closed since, their processes, the chat that ran each process, and the chats at work with the tokens they used. Without a moment picked, the 1, 6 and 24 hour views list everything from that time.

- Programs are written down once a minute by the watchdog, and by the app while it is open. Records start when this version first runs and are kept for a week, at about 8 MB a day on a busy Mac. They hold names, never arguments, are readable by you alone, and are never served to other machines.
- Tokens come from the logs Claude Code, Codex, OpenCode, Muse and Pi already keep, so the last week is there from the start. supadog takes only times, counts, model names, chat titles and folders from them. Other agents, such as Cursor, Gemini and Grok, are not counted yet.
- Claude Code names its chat on the command line, so its processes can be tied to the exact chat. For Codex and most others only the tool is known.

The dog in the menu bar pricks its ear when something can be cleaned up or memory runs low. In the menu bar, click for the popover and right-click for the menu. The icon can show memory or CPU next to it (Settings).

Shortcuts: `Cmd-1` to `Cmd-9` open the pages in sidebar order, `Cmd-,` opens Settings, `Cmd-R` refreshes, `Esc` closes a question or a selection, `Cmd-W` hides the window, `Cmd-Q` quits.

## AI and MCP

Advice works with the signed-in Claude, ChatGPT (Codex) and Muse apps on your computer, with an API key for Anthropic, OpenAI, Muse, Gemini, Grok, MiniMax or OpenRouter, with Ollama or LM Studio on this machine, or with any server that speaks the OpenAI format. Chat names are replaced before anything is sent. Folders, command lines and process IDs are never sent. An answer is only text: it can never start a cleanup.

With an Anthropic key the default model is Claude Opus 5.6, which needs 30-day data retention. If your organisation has zero data retention, choose Claude Opus 5.5.

`supadog mcp` offers `supadog_status`, `supadog_sessions`, `supadog_stuck`, `supadog_runtime`, `supadog_dry_run` and `supadog_disk`. None of them changes anything. Run `supadog install` first, so that the command stays in one place.

## Development

```bash
cargo test --workspace
cargo run -p supadog-ui --features storybook --bin supadog-storybook   # every component, in every state
cargo run -p supadog-gpui --features shots -- --shots pictures          # every page, drawn without a window
```

The mark is drawn by `scripts/make-logo.py`: every radius and gap in it is a power of the golden ratio.

The look follows Supaplane's Fold design system. Tokens, components, icons and graphs live in `crates/supadog-ui`. Where the brand marks come from, and their licences, is in [NOTICE.md](crates/supadog-ui/assets/brands/NOTICE.md).

## Configuration

Config: `~/.config/supadog/config.json` (optional; defaults apply when absent). State/logs: `~/.local/state/supadog/` (`status.json`, `workloads.json`, `supadog.log`, `audit.jsonl`, `tokens.json`, `token-counts.json`, `history/`, `supadog.lock`). Overrides: `SUPADOG_CONFIG_DIR`, `SUPADOG_STATE_DIR`.

## Design notes

See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md), [docs/FEATURES.md](docs/FEATURES.md), and [docs/CLEAN_ROOM.md](docs/CLEAN_ROOM.md).

## License

MIT. Copyright (c) 2026 Supaplane. See [LICENSE](LICENSE).
