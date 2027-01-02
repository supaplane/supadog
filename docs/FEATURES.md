# OSS feature matrix and clean-room rationale

Public metadata (GitHub REST API) and READMEs inspected **30 Dec 2026**. Stars are approximate and change daily. No source code, tests, UI strings, icons, or detection tables were copied; see [CLEAN_ROOM.md](CLEAN_ROOM.md).

## Higher-star and directly relevant projects

| Project | Stars / license | What it does | Ideas adopted into supadog |
|---|---:|---|---|
| [exelban/stats](https://github.com/exelban/stats) | 44.3k / MIT | macOS menu-bar monitor; CPU/GPU/RAM/disk/net/sensors; remote module via account | Broad metric vocabulary; pressure-first view |
| [netdata/netdata](https://github.com/netdata/netdata) | 82.1k / GPL-3.0+ | Per-second host metrics, alerts, parent/child | Explicit health/freshness states; avoid cloud coupling |
| [nicolargo/glances](https://github.com/nicolargo/glances) | 34.2k / LGPL-3.0 | Cross-platform monitor, client/server, web/REST | Localhost default + token auth; avoid broad process payloads |
| [aristocratos/btop](https://github.com/aristocratos/btop) | 35.9k / Apache-2.0 | Terminal monitor, process signals | Process tree aggregation |
| [htop-dev/htop](https://github.com/htop-dev/htop) | 8.5k / GPL-2.0+ | Process states/tree | Surface `U`/`Z` state clearly |
| [blitzreels/blitzclean](https://github.com/blitzreels/blitzclean) | 269 / MIT | Menu-bar resource monitor + cleanup; suspend/quit/revive apps; AI/Codex workers; project/simulator cleanup | Workload grouping, suspend-vs-quit distinction, review-before-force-quit, simulator/project lifecycle (future) |
| [vladkens/macmon](https://github.com/vladkens/macmon) | 2.3k / MIT | Apple Silicon TUI/JSON/Prometheus; memory-pressure level, swap, compressed/wired | Kernel pressure level + JSON/Prometheus-friendly snapshots |
| [jacklandrin/OnlySwitch](https://github.com/jacklandrin/OnlySwitch) | 6.1k / MIT | Menu-bar switches, system monitor, Codex/Claude usage, remote | Cross-device status + agent usage awareness |
| [Tekcify/ballast](https://github.com/Tekcify/ballast) | 23 / MIT | RAM monitor + helper grouping + heavy-job gate | Per-app helper grouping; admission gate concept |
| [Lukitaduarte/DevSweep](https://github.com/Lukitaduarte/DevSweep) | 14 / MIT | Finds stuck/orphaned dev processes and simulator data | Evidence-based “limbo”/stuck detection |
| [TriptoAfsin/dev-cleaner](https://github.com/TriptoAfsin/dev-cleaner) | 6 / MIT | Cleans dev caches/processes; orphaned MCP/LSP detection; AI harness leftovers | Orphan tree cleanup for agent helpers |
| [TomGranot/mac-memory-guard](https://github.com/TomGranot/mac-memory-guard) | 14 / MIT | Bash+launchd pressure alert; user picks top app to quit | Pressure-first trigger; launchd simplicity |
| [qwomg/SimWatchdog](https://github.com/qwomg/SimWatchdog) | 1 / MIT | Menu-bar app; shuts down simulators at low memory; optional biggest-app quit | Wedged-simulator auto-shutdown; custom-app protection |
| [geetpurwar/Watchdog](https://github.com/geetpurwar/Watchdog) | 0 / no license | Menu-bar memory chip; pauses/quits/saves Claude sessions | Auto-resume/pause concepts (future manual pause/resume) |
| [waleedrizwan/claude-ram-guard](https://github.com/waleedrizwan/claude-ram-guard) | 0 / MIT | SIGSTOP/SIGCONT all Claude Code sessions at critical pressure | Agent-aware pause path (future option; not enabled by default) |
| [bolstad/claude-vps-guard](https://github.com/bolstad/claude-vps-guard) | 0 / MIT | Per-session caps (Linux) + watchdog that freezes largest offender | Per-session memory accounting; PID age/identity checks |
| [fdsmith22/devmon](https://github.com/fdsmith22/devmon) | 4 / MIT | Auto-kills orphaned Node/Vite/Webpack dev servers | Orphan-node pattern (kept opt-in/detached-host only here to protect MCP) |
| [n-WN/oom](https://github.com/n-WN/oom) | 4 / no license | macOS OOM/performance watchdog daemon | Generic watchdog loop |
| [intelogroup/caproom](https://github.com/intelogroup/caproom) | 0 / MIT | Per-command caps / park-wake | Admission gate concept |
| [mcpware/ramroom](https://github.com/mcpware/ramroom) | 9 / MIT | Shared RAM queue for Claude Code/Codex heavy jobs | Gate/queue future direction |
| [EvilIrving/light-stats](https://github.com/EvilIrving/light-stats) | 31 / MIT | Menu-bar monitor with health score | Health score color metaphor |
| [sown-oss/MemStats](https://github.com/sown-oss/MemStats) | 14 / MIT | Menu-bar RAM/swap monitor | Per-app/per-user views |

## What supadog ships in v0.1

- Kernel pressure + free% + swap + compressor/wired + load per core
- Stuck (`U`) and zombie (`Z`) counts and grouped trees
- Agent attribution for AO, T3 Code, OpenCode/OpenChamber, Claude Code, Codex
- Shared-pool accounting (never sums pooled RSS per chat)
- Safe, revalidated cleanup actions with audit log and dry-run
- Read-only authenticated HTTP JSON API + remote peer client with fan-out
- Admission gate (`supadog gate -- <cmd>`)
- launchd/systemd installer, doctor, config, logs

## What the desktop app added

| Idea | Seen in | In supadog |
|---|---|---|
| Graphs made of small cells, one row per core | btop | Activity page and popover |
| A small panel in the menu bar | Stats | Popover with graphs and one cleanup button |
| Clearing developer caches, with review first | dev-cleaner, DevSweep | Disk page and `supadog disk` |
| Containers next to processes | Glances | Docker and services, tied to the chats that use them |
| Process tree under each program | btop, htop | A program opens to its processes, on Programs and on every reading |
| Network use per program | nethogs, bandwhich | Network reading, macOS only |
| History over hours | netdata | Activity over 1, 6 and 24 hours |
| What ran at a past moment | atop, below | Click a column on any graph: programs, processes, and the chats behind them, for a week |
| Tokens per chat and model, from the agents' own logs | ccusage | Tokens reading on Activity, and on each chat |
| Alert limits set on the graph itself | Grafana | Setup and Settings: two lines to drag over this Mac's own history, with recommended places for them |

What is not built yet is in the [issue tracker](https://github.com/supaplane/supadog/issues?q=is%3Aissue+label%3Aenhancement).

## Deliberately not auto-enabled (future candidates)

- Per-chat pause/resume (`SIGSTOP`/`SIGCONT`) — useful, but pauses can break in-flight agent turns.
- Project stop bundles (dev server + port + Docker + simulator) — high value; needs project adapters.
- Prometheus exporter — JSON snapshots already contain the data; a metrics endpoint can be added without changing the collector.
- Pre-tool admission hooks for Claude/Codex/AO — `supadog gate` provides the primitive today.

## Additional clean-room ideas from the watchdog audit (next layers)

- **Fused signals + hysteresis**: combine kernel pressure, swap-out rate/growth, available-memory floor, compressor/wired memory, and consecutive-sample confirmation; never hold state on static swap alone; log explicit reasons.
- **Host admission + queue/reserve**: extend `supadog gate` into an optional queue/reservation daemon for heavy builds/tests with learned per-tree peaks, fast-lane small jobs, and shared unused reservations.
- **Recovery + state**: persist action/resume metadata, reconcile on boot, thaw anything paused by supadog on crash/daemon exit, TTL locks instead of world-writable `/tmp`, and action caps per pass.
- **Identity discipline**: keep `(pid, start-time)` + session/worktree IDs, protect session leaders/foreground work/terminals/sshd/self, skip zombies, and clean orphan shells.
- **Testing**: fake-pressure and stress fixtures without inducing real OOM; dry-run every action; watcher heartbeat/restart checks.
- **Hard protection**: explicit never-touch allowlist for system UI, terminals, sshd, the watchdog itself, and configured apps; remote stays observe/notify only.
- **Gap confirmation**: no reviewed project documents AO or T3 integration; only ramroom documents first-class Codex support. These adapters are the differentiator for supadog.

## License policy

Reference projects include MIT, Apache-2.0, GPL-2.0+, GPL-3.0+, LGPL-3.0. geetpurwar/Watchdog and n-WN/oom have no license (treated as all-rights-reserved; behavior-only observations). supadog is an independent implementation under MIT; no copyleft or unlicensed code was read into or copied from. See [CLEAN_ROOM.md](CLEAN_ROOM.md).
