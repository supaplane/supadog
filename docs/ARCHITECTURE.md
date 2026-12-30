# Architecture

## Data flow

```
ps + sysctl/vm_stat/memory_pressure ─┐
harness stores (read-only SQLite/JSON) ├─► collect_status() ─► status.json / workloads.json
AO CLI (session top --json) ─────────┘          │
                                                  ├─► actions (local only, verified, audited)
                                                  │
memwatch serve (GET only, snapshot reader) ◄──────┘
        ▲
        └── memwatch remote / status <peer> (bearer token, HTTPS/Tailscale or SSH)
```

`memwatch check` is the only worker. It takes a single-instance lock, builds one snapshot from `ps` + kernel counters + harness stores, classifies pressure/load/stuck/zombie state, runs safe actions if thresholds are crossed, writes snapshots atomically, and appends to the log/audit trail.

`memwatch serve` never probes or mutates. It only reads `status.json` and `workloads.json` and adds a `stale`/`age_seconds` field.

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

## Remote API security

- Default bind is `127.0.0.1:8787`; non-loopback binds require at least one token.
- Tokens are 32-byte random URL-safe strings, stored as SHA-256 hashes. Verification is constant-time.
- Only `GET /v1/health`, `/v1/status`, `/v1/sessions`; all other methods return `405`.
- No CORS/cookies, no query-string tokens, `Cache-Control: no-store`.
- Snapshots omit command lines and prompts; actions are local-only.
- Recommended transport: Tailscale Serve (tailnet-only TLS) or SSH local port forwarding. Never Funnel.
