# Architecture

## Data flow

```
ps + sysctl/vm_stat/memory_pressure ─┐
harness stores (read-only SQLite/JSON) ├─► collect_status() ─► status.json / workloads.json
AO CLI (session top --json) ─────────┘          │
                                                  ├─► actions (local only, verified, audited)
                                                  │
supadog serve (GET only, snapshot reader) ◄──────┘
        ▲
        └── supadog remote / status <peer> (bearer token, HTTPS/Tailscale or SSH)
```

`supadog check` is the only worker. It takes a single-instance lock, builds one snapshot from `ps` + kernel counters + harness stores, classifies pressure/load/stuck/zombie state, runs safe actions if thresholds are crossed, writes snapshots atomically, and appends to the log/audit trail.

`supadog serve` never probes or mutates. It only reads `status.json` and `workloads.json` and adds a `stale`/`age_seconds` field.

## Health classification

Levels are `OK`, `WARN`, `EMERGENCY`. Reasons are explicit (for example `memory_pressure=critical`, `stuck=80>=80`, `swap_used_gb=34.0>=34.0`).

Primary signals:
- macOS: `kern.memorystatus_vm_pressure_level` (1 normal, 2 warning, 4 critical) and `kern.memorystatus_level` (available %)
- Linux: `/proc/pressure/memory` + `/proc/meminfo`
- Both: swap used, stuck (`U`) count, zombie (`Z`) count, load per core
- macOS diagnostics: `vm_stat` compressor/wired/free pages

Free RAM percentage alone is not enough on modern macOS; it is used with kernel pressure and swap.

## Workload attribution

Process rows come from one `ps` snapshot (`pid`, `ppid`, `%cpu`, `rss`, `etime`, `stat`, `command`). Process trees are mainstreamed once into workloads so RSS is never double counted.

Harness rules:
- **AO**: matches `ao pty-host <id>`, `ao agent-process supervise --session <id>`, and named `ao-chat-host` trees. Session metadata comes from `ao session top --json`. Leftover `ao-chat-host ... codex-pool` trees become one shared pool. AO-reported RSS for metadata-only sessions is shown separately (`reported_rss_mb`) because it can be a shared pool.
- **T3 Code**: threads from `~/.t3/userdata/statev2.sqlite` (`orchestration_v2_projection_threads`), and the T3 app/server process tree is charged once as a shared pool.
- **OpenCode/OpenChamber**: recent sessions from `~/.local/share/opencode/opencode.db` (`session_v2`), plus OpenChamber and standalone OpenCode process pools charged once. Per-chat token/cost fields are surfaced; per-chat RAM is not claimed because servers are shared.
- **Claude Code**: live metadata from `~/.claude/sessions/*.json`, cwd fallback via `lsof`, with each `claude` process tree (including MCP children) attributed to its session.
- **Codex**: recent threads from `~/.codex/state_5.sqlite`; standalone Codex app-servers are matched to open `rollout-*.jsonl` FDs. Ambiguous multi-thread servers become one shared pool.
- **Everything else**: rolled up by app bundle (helpers grouped under the owning `.app`).

Every workload reports `kind`, `harness`, `shared`, `rss_bytes`, `process_count`, `stuck`, `zombie`, `cpu`, and an attribution method (`process-tree`, `shared-pool`, `app-rollup`). The sum of workload RSS equals the unique process RSS.

## Action safety

- Every target process tree is snapshotted with PID + `ps lstart` start token + command.
- Before `SIGTERM`, identities are revalidated against a fresh `ps`; before `SIGKILL`, they are revalidated again.
- Simulator shutdown skips any runtime containing a custom app/test (`/data/Containers/Bundle/Application/`, `BetterFit`, `XCTest`, `XCUI`) or CPU activity; it targets wedged runtimes with many `U`/`Z` descendants and zero CPU.
- `simctl` commands are only killed when stuck/exiting for more than 2 minutes.
- AO session exits call AO’s own CLI, re-fetching `session get` immediately before `exit-agent`, and only act on `activity.state == idle`, non-working sessions older than the threshold with real resources.
- Emergency app closing requires HID idle time ≥ 300s and per-tree CPU below threshold.
- Detached AO hosts require `ppid == 1`, age ≥ 120s, and average CPU < 0.5.
- Dry-run logs every planned action without signalling.

Limitations: pooled servers cannot be split per chat accurately; per-session attribution is process-tree based. T3/internal harness schemas may change; missing or malformed stores are reported as `unavailable` or warnings instead of failing the pass.

## Disk space

`disk.rs` works from a fixed list of caches that their tools fill again, and never from a guess about a folder's name.

- Build output (`target`, `node_modules`, `.next`, `.turbo`, `.venv`) is offered only inside linked Git worktrees under agent folders, only when Git ignores it, when nothing in the worktree changed for two days, and when no process runs there.
- A cache written to in the last ten minutes, or whose tool is running, is listed but cannot be deleted.
- Docker volumes are never touched.
- Deleting plans again first and compares each item with the one that was confirmed. Anything that changed is skipped. Every deletion goes to the audit log as `free_disk_space`.

The walk uses the [`ignore`](https://crates.io/crates/ignore) crate, the parallel walker inside ripgrep.

## Desktop app

- `supadog-ui` holds the Fold tokens, components, graphs, marks and the storybook. `supadog-gpui` holds the pages.
- All reading happens off the UI thread. `pulse.rs` reads kernel counters directly every few seconds for the live graphs and starts no process.
- `processes.rs` groups processes by program and chat. While a reading is open and on screen, the window runs `ps` again every 4 seconds, and `nettop` for the network one. Names leave out arguments, which can hold secrets, and none of this is written to a snapshot or served.
- `history.rs` appends one record a minute to `history/<UTC day>.jsonl`: the ten largest programs by CPU and by memory, their largest processes, and every process that is a chat. `supadog check` and the window both call it, and whoever comes first in a minute writes. Mode 0600, kept for 7 days, no arguments, not served.
- `processes.rs` finds the agent behind a process by walking up to the nearest `claude`, `codex`, `opencode` and so on. A chat ID is only taken from a command line when it has the exact shape of one.
- `tokens.rs` reads the agents' logs: only lines with a count, and of those only times, counts, models, titles and folders. Logs grow at the end, so it remembers where it stopped (`token-counts.json`). The first look takes seconds on several GB, later ones well under a second. Copies of an answer count once, and helper chats count towards the chat that started them. It runs while Activity or Chats is on screen.
- A cleanup in the app follows the same path as the daemon: plan, confirm, check identity again, act, log.
- `SUPADOG_SNAPSHOT_ONLY=1` makes the app read saved files only. It then refuses every action. Tests and pictures use it.

## AI and MCP

- Each provider keeps its own entry, so changing provider never sends one provider's key to another.
- Plan providers run the vendor's own command line app without tools. Chat names become "Chat 1" and so on before sending, and are put back on this machine. Folders, command lines and process IDs are left out.
- The MCP server is read-only. Adding it to a tool changes one entry in that tool's config and keeps the rest.

## Remote API security

- Default bind is `127.0.0.1:8787`; non-loopback binds require at least one token.
- Tokens are 32-byte random URL-safe strings, stored as SHA-256 hashes. Verification is constant-time.
- Only `GET /v1/health`, `/v1/status`, `/v1/sessions`; all other methods return `405`.
- No CORS/cookies, no query-string tokens, `Cache-Control: no-store`.
- Snapshots omit command lines and prompts; actions are local-only.
- Recommended transport: Tailscale Serve (tailnet-only TLS) or SSH local port forwarding. Never Funnel.
