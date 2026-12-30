//! Agent-harness attribution: AO, T3 Code, OpenCode/OpenChamber, Claude, Codex.
//! Each PID is claimed at most once; shared servers are charged once as a pool.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::collector::{
    ProcessRow, ancestors, app_label, bundle_key, process_maps, subtree, workload_stats,
};
use crate::config::cfg_i64;
use crate::util::{home_dir, run, truncate};

pub struct HarnessPaths {
    pub ao_cli: PathBuf,
    pub t3_db: PathBuf,
    pub opencode_db: PathBuf,
    pub codex_db: PathBuf,
    pub claude_sessions_dir: PathBuf,
}

impl HarnessPaths {
    pub fn defaults(cfg: &Value) -> Self {
        let home = home_dir();
        HarnessPaths {
            ao_cli: PathBuf::from(crate::config::cfg_str(
                cfg,
                &["harnesses", "ao_cli"],
                "/Applications/Agent Orchestrator.app/Contents/Resources/daemon/ao",
            )),
            t3_db: home.join(".t3/userdata/statev2.sqlite"),
            opencode_db: home.join(".local/share/opencode/opencode.db"),
            codex_db: home.join(".codex/state_5.sqlite"),
            claude_sessions_dir: home.join(".claude/sessions"),
        }
    }
}

pub fn iso_from_epoch_ms(value: f64) -> String {
    let secs = if value > 1e12 { value / 1000.0 } else { value };
    crate::util::iso_from_epoch(secs)
}

/// Read-only SQLite query via the system `sqlite3` CLI (`-readonly -json`).
/// Returns `(rows, error)` where missing DB yields `error = "missing"`.
pub fn read_sqlite(path: &Path, query: &str) -> (Option<Vec<Value>>, Option<String>) {
    if !path.exists() {
        return (None, Some("missing".into()));
    }
    let out = run(
        &[
            "sqlite3",
            "-readonly",
            "-json",
            &path.to_string_lossy(),
            query,
        ],
        6,
    );
    if out.code != 0 {
        return (
            None,
            Some(truncate(
                &if out.stderr.is_empty() {
                    out.stdout
                } else {
                    out.stderr
                },
                180,
            )),
        );
    }
    match serde_json::from_str::<Vec<Value>>(&out.stdout) {
        Ok(rows) => (Some(rows), None),
        Err(e) => (None, Some(truncate(&e.to_string(), 180))),
    }
}

fn argv0(cmd: &str) -> &str {
    cmd.split_whitespace().next().unwrap_or("")
}
fn basename(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn lsof_paths(pid: i32, timeout_s: f64, cwd_only: bool) -> Vec<String> {
    let args: Vec<String> = if cwd_only {
        vec![
            "lsof".into(),
            "-a".into(),
            "-p".into(),
            pid.to_string(),
            "-d".into(),
            "cwd".into(),
            "-Fn".into(),
        ]
    } else {
        vec!["lsof".into(), "-p".into(), pid.to_string(), "-Fn".into()]
    };
    let out = crate::util::run_owned(args, timeout_s.max(1.0) as u64 + 1);
    if out.code != 0 {
        return Vec::new();
    }
    out.stdout
        .lines()
        .filter(|l| l.starts_with('n'))
        .map(|l| l[1..].to_string())
        .collect()
}

pub struct Attribution {
    pub rows: Vec<ProcessRow>,
    pub cfg: Value,
    pub paths: HarnessPaths,
    pub by: HashMap<i32, ProcessRow>,
    pub ch: HashMap<i32, Vec<i32>>,
    pub assigned: HashSet<i32>,
    pub workloads: Vec<Value>,
    pub sessions: Vec<Value>,
    pub warnings: Vec<String>,
    pub harnesses: BTreeMap<String, String>,
}

impl Attribution {
    pub fn new(rows: Vec<ProcessRow>, cfg: Value) -> Self {
        let paths = HarnessPaths::defaults(&cfg);
        Self::with_paths(rows, cfg, paths)
    }

    pub fn with_paths(rows: Vec<ProcessRow>, cfg: Value, paths: HarnessPaths) -> Self {
        let (by, ch) = process_maps(&rows);
        Attribution {
            rows,
            cfg,
            paths,
            by,
            ch,
            assigned: HashSet::new(),
            workloads: Vec::new(),
            sessions: Vec::new(),
            warnings: Vec::new(),
            harnesses: BTreeMap::new(),
        }
    }

    fn unassigned(&self, pids: &[i32]) -> Vec<i32> {
        let mut seen = HashSet::new();
        pids.iter()
            .copied()
            .filter(|p| self.by.contains_key(p) && !self.assigned.contains(p) && seen.insert(*p))
            .collect()
    }

    fn ancestor_assigned(&self, pid: i32) -> bool {
        ancestors(pid, &self.by)
            .iter()
            .any(|a| self.assigned.contains(a))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn claim(
        &mut self,
        pids: &[i32],
        kind: &str,
        harness: Option<&str>,
        session_id: &str,
        title: &str,
        shared: bool,
        state: Option<&str>,
        worktree: Option<&str>,
        attribution: &str,
        extra: Option<Value>,
    ) -> Option<Value> {
        let unique = self.unassigned(pids);
        if unique.is_empty() {
            return None;
        }
        for p in &unique {
            self.assigned.insert(*p);
        }
        let stats = workload_stats(&unique, &self.by);
        let mut wl = json!({
            "kind": kind, "harness": harness, "id": session_id,
            "title": truncate(title, 120), "shared": shared, "state": state,
            "worktree": worktree, "attribution": attribution,
            "rss_bytes": stats.rss_bytes, "rss_mb": (stats.rss_bytes as f64 / 1_048_576.0 * 10.0).round() / 10.0,
            "cpu": stats.cpu, "process_count": stats.process_count,
            "stuck": stats.stuck, "zombie": stats.zombie, "pids": stats.pids,
        });
        if let Some(Value::Object(extra_map)) = extra {
            for (k, v) in extra_map {
                wl[k] = v;
            }
        }
        self.workloads.push(wl.clone());
        Some(wl)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn add_session(
        &mut self,
        harness: &str,
        session_id: &str,
        title: &str,
        state: Option<&str>,
        worktree: Option<&str>,
        rss_bytes: Option<i64>,
        shared_pool: bool,
        reported_rss_bytes: Option<i64>,
        updated_at: Option<String>,
        extra: Option<Value>,
    ) -> Value {
        let mut item = json!({
            "harness": harness, "id": session_id, "title": truncate(title, 120),
            "state": state, "worktree": worktree,
            "rss_bytes": rss_bytes, "rss_mb": rss_bytes.map(|b| (b as f64 / 1_048_576.0 * 10.0).round() / 10.0),
            "reported_rss_bytes": reported_rss_bytes,
            "reported_rss_mb": reported_rss_bytes.map(|b| (b as f64 / 1_048_576.0 * 10.0).round() / 10.0),
            "shared_pool": shared_pool, "updated_at": updated_at,
        });
        if let Some(Value::Object(extra_map)) = extra {
            for (k, v) in extra_map {
                item[k] = v;
            }
        }
        self.sessions.push(item.clone());
        item
    }

    // ---- AO ---------------------------------------------------------------
    pub fn collect_ao(&mut self) {
        let timeout =
            crate::config::cfg_f64(&self.cfg, &["harnesses", "ao_timeout_s"], 10.0) as u64;
        let mut info: BTreeMap<String, Value> = BTreeMap::new();
        if self.paths.ao_cli.exists() {
            let out = run(
                &[
                    &self.paths.ao_cli.to_string_lossy(),
                    "session",
                    "top",
                    "--json",
                ],
                timeout + 10,
            );
            if out.code == 0 {
                match serde_json::from_str::<Value>(&out.stdout) {
                    Ok(parsed) => {
                        if let Some(data) = parsed.get("data").and_then(|d| d.as_array()) {
                            for s in data {
                                if let Some(id) = s.get("id").and_then(|v| v.as_str()) {
                                    info.insert(id.to_string(), s.clone());
                                }
                            }
                        }
                        self.harnesses.insert("ao".into(), "ok".into());
                    }
                    Err(e) => {
                        self.harnesses.insert(
                            "ao".into(),
                            format!("parse-error: {}", truncate(&e.to_string(), 100)),
                        );
                    }
                }
            } else {
                self.harnesses.insert(
                    "ao".into(),
                    format!(
                        "unavailable: {}",
                        truncate(
                            &if out.stderr.is_empty() {
                                out.stdout
                            } else {
                                out.stderr
                            },
                            100
                        )
                    ),
                );
            }
        } else {
            self.harnesses.insert("ao".into(), "missing-cli".into());
        }

        let mut roots_by_sid: BTreeMap<String, Vec<i32>> = BTreeMap::new();
        for r in &self.rows {
            if let Some(sid) = ao_session_id(&r.cmd)
                && info.contains_key(&sid)
            {
                roots_by_sid.entry(sid).or_default().push(r.pid);
            }
        }
        let mut handled: HashSet<String> = HashSet::new();
        for (sid, roots) in &roots_by_sid {
            let mut pids = Vec::new();
            for root in roots {
                pids.extend(subtree(*root, &self.ch));
            }
            let s = info.get(sid).cloned().unwrap_or(Value::Null);
            let state = ao_state(&s);
            if let Some(wl) = self.claim(
                &pids,
                "ao",
                Some("ao"),
                sid,
                s.get("displayName").and_then(|v| v.as_str()).unwrap_or(sid),
                false,
                state.as_deref(),
                None,
                "process-tree",
                None,
            ) {
                self.add_session("ao", sid, s.get("displayName").and_then(|v| v.as_str()).unwrap_or(sid), state.as_deref(), None,
                    wl["rss_bytes"].as_i64(), false, None,
                    s.get("activity").and_then(|a| a.get("lastActivityAt")).and_then(|v| v.as_str()).map(|x| x.to_string()),
                    Some(json!({"project": s.get("projectId").cloned().unwrap_or(Value::Null), "status": s.get("status").cloned().unwrap_or(Value::Null)})));
                handled.insert(sid.clone());
            }
        }
        for (sid, s) in &info {
            if handled.contains(sid) {
                continue;
            }
            if s.get("rssBytes").and_then(|v| v.as_i64()).unwrap_or(0) == 0
                && s.get("processCount").and_then(|v| v.as_i64()).unwrap_or(0) == 0
            {
                continue;
            }
            self.add_session("ao", sid, s.get("displayName").and_then(|v| v.as_str()).unwrap_or(sid), ao_state(s).as_deref(), None,
                None, true, s.get("rssBytes").and_then(|v| v.as_i64()),
                s.get("activity").and_then(|a| a.get("lastActivityAt")).and_then(|v| v.as_str()).map(|x| x.to_string()),
                Some(json!({"project": s.get("projectId").cloned().unwrap_or(Value::Null), "status": s.get("status").cloned().unwrap_or(Value::Null),
                            "reported_process_count": s.get("processCount").cloned().unwrap_or(Value::Null),
                            "note": "AO reports pooled RSS; not summed per chat"})));
        }
        let mut pool_pids = Vec::new();
        for r in &self.rows {
            if r.cmd.contains("ao-chat-host")
                && !self.assigned.contains(&r.pid)
                && !self.ancestor_assigned(r.pid)
            {
                pool_pids.extend(subtree(r.pid, &self.ch));
            }
        }
        if !pool_pids.is_empty() {
            self.claim(
                &pool_pids,
                "pool",
                Some("ao"),
                "ao-pool",
                "AO shared agent pool",
                true,
                None,
                None,
                "shared-pool",
                None,
            );
        }
    }

    // ---- T3 ---------------------------------------------------------------
    pub fn collect_t3(&mut self) {
        let max_sessions = cfg_i64(&self.cfg, &["harnesses", "max_sessions"], 30);
        let query = format!(
            "SELECT thread_id, project_id, title, default_provider, provider_instance_id, updated_at, payload_json FROM orchestration_v2_projection_threads WHERE deleted_at IS NULL ORDER BY updated_at DESC LIMIT {max_sessions}"
        );
        let (rows, err) = read_sqlite(&self.paths.t3_db, &query);
        let rows = match (rows, err) {
            (Some(r), _) => {
                self.harnesses.insert("t3".into(), "ok".into());
                r
            }
            (None, Some(e)) => {
                self.harnesses
                    .insert("t3".into(), format!("unavailable: {}", truncate(&e, 100)));
                Vec::new()
            }
            _ => Vec::new(),
        };
        for row in &rows {
            let payload: Value = row
                .get("payload_json")
                .and_then(|v| v.as_str())
                .and_then(|s| serde_json::from_str(s).ok())
                .unwrap_or(json!({}));
            let worktree = payload
                .get("worktreePath")
                .and_then(|v| v.as_str())
                .or_else(|| payload.get("worktree").and_then(|v| v.as_str()))
                .or_else(|| payload.get("cwd").and_then(|v| v.as_str()))
                .map(|s| s.to_string());
            self.add_session("t3",
                row.get("thread_id").and_then(|v| v.as_str()).unwrap_or(""),
                row.get("title").and_then(|v| v.as_str()).or_else(|| payload.get("title").and_then(|v| v.as_str())).unwrap_or("T3 thread"),
                payload.get("status").and_then(|v| v.as_str()),
                worktree.as_deref(), None, true, None,
                row.get("updated_at").and_then(|v| v.as_str()).map(|s| s.to_string()),
                Some(json!({"project": row.get("project_id").cloned().unwrap_or(Value::Null),
                            "provider": row.get("provider_instance_id").cloned().unwrap_or_else(|| row.get("default_provider").cloned().unwrap_or(Value::Null)),
                            "note": "T3 does not expose per-thread RAM; T3 server tree is charged once"})));
        }
        let mut pool_pids = Vec::new();
        for r in &self.rows {
            if (r.cmd.contains("T3 Code (Beta).app")
                || r.cmd.contains("apps/server/dist/bin.mjs")
                || r.cmd.contains("t3code-v2"))
                && !self.ancestor_assigned(r.pid)
            {
                pool_pids.extend(subtree(r.pid, &self.ch));
            }
        }
        if !pool_pids.is_empty() {
            self.claim(
                &pool_pids,
                "pool",
                Some("t3"),
                "t3-pool",
                "T3 Code shared agent pool",
                true,
                None,
                None,
                "shared-pool",
                None,
            );
        }
    }

    // ---- OpenCode / OpenChamber --------------------------------------------
    pub fn collect_opencode(&mut self) {
        let max_sessions = cfg_i64(&self.cfg, &["harnesses", "max_sessions"], 30);
        let query = format!(
            "SELECT id, project_id, title, directory, agent, model, cost, tokens_input, tokens_output, tokens_reasoning, tokens_cache_read, time_created, time_updated, time_busy, time_idle FROM session_v2 ORDER BY time_updated DESC LIMIT {max_sessions}"
        );
        let (rows, err) = read_sqlite(&self.paths.opencode_db, &query);
        let rows = match (rows, err) {
            (Some(r), _) => {
                self.harnesses.insert("opencode".into(), "ok".into());
                r
            }
            (None, Some(e)) => {
                self.harnesses.insert(
                    "opencode".into(),
                    format!("unavailable: {}", truncate(&e, 100)),
                );
                Vec::new()
            }
            _ => Vec::new(),
        };
        for row in &rows {
            let busy = row.get("time_busy").and_then(|v| v.as_f64()).unwrap_or(0.0) != 0.0;
            self.add_session("opencode",
                row.get("id").and_then(|v| v.as_str()).unwrap_or(""),
                row.get("title").and_then(|v| v.as_str()).unwrap_or("OpenCode session"),
                Some(if busy { "busy" } else { "idle" }),
                row.get("directory").and_then(|v| v.as_str()), None, true, None,
                row.get("time_updated").and_then(|v| v.as_f64()).map(iso_from_epoch_ms),
                Some(json!({"project": row.get("project_id").cloned().unwrap_or(Value::Null), "agent": row.get("agent").cloned().unwrap_or(Value::Null),
                            "model": row.get("model").cloned().unwrap_or(Value::Null), "cost": row.get("cost").cloned().unwrap_or(Value::Null),
                            "tokens_input": row.get("tokens_input").cloned().unwrap_or(Value::Null), "tokens_output": row.get("tokens_output").cloned().unwrap_or(Value::Null),
                            "note": "OpenCode/OpenChamber share a server; RAM is pooled, token/cost usage is per chat"})));
        }
        let mut oc_pids = Vec::new();
        for r in &self.rows {
            if (r.cmd.contains("OpenChamber.app/Contents/MacOS/OpenChamber")
                || r.cmd.contains("OpenChamber Server"))
                && !self.ancestor_assigned(r.pid)
            {
                oc_pids.extend(subtree(r.pid, &self.ch));
            }
        }
        if !oc_pids.is_empty() {
            self.claim(
                &oc_pids,
                "pool",
                Some("openchamber"),
                "openchamber-pool",
                "OpenChamber shared agent pool",
                true,
                None,
                None,
                "shared-pool",
                None,
            );
        }
        let mut op_pids = Vec::new();
        for r in &self.rows {
            let name = basename(argv0(&r.cmd));
            if (name == "OpenCode"
                || name == "opencode"
                || name == "opencode.exe"
                || r.cmd.contains("opencode serve"))
                && !self.ancestor_assigned(r.pid)
                && !self.assigned.contains(&r.pid)
            {
                op_pids.extend(subtree(r.pid, &self.ch));
            }
        }
        if !op_pids.is_empty() {
            self.claim(
                &op_pids,
                "pool",
                Some("opencode"),
                "opencode-pool",
                "OpenCode shared agent pool",
                true,
                None,
                None,
                "shared-pool",
                None,
            );
        }
    }

    // ---- Claude -------------------------------------------------------------
    pub fn collect_claude(&mut self) {
        let mut info_by_pid: HashMap<i32, Value> = HashMap::new();
        if let Ok(entries) = std::fs::read_dir(&self.paths.claude_sessions_dir) {
            for entry in entries.flatten() {
                if entry.path().extension().is_some_and(|e| e == "json")
                    && let Ok(text) = std::fs::read_to_string(entry.path())
                    && let Ok(value) = serde_json::from_str::<Value>(&text)
                    && let Some(pid) = value.get("pid").and_then(|v| v.as_i64())
                {
                    info_by_pid.insert(pid as i32, value);
                }
            }
        }
        self.harnesses.insert(
            "claude".into(),
            if info_by_pid.is_empty() {
                "no-live-metadata".into()
            } else {
                "ok".into()
            },
        );
        let max_lsof = cfg_i64(&self.cfg, &["harnesses", "max_lsof_processes"], 8) as usize;
        let lsof_timeout = crate::config::cfg_f64(&self.cfg, &["harnesses", "lsof_timeout_s"], 1.5);
        let mut lsof_budget = max_lsof;
        let pids: Vec<i32> = self.rows.iter().map(|r| r.pid).collect();
        for pid in pids {
            let r = self.by[&pid].clone();
            if basename(argv0(&r.cmd)) != "claude" {
                continue;
            }
            if self.assigned.contains(&pid) || self.ancestor_assigned(pid) {
                continue;
            }
            let info = info_by_pid.get(&pid).cloned().unwrap_or(json!({}));
            let sid = info
                .get("sessionId")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .unwrap_or_else(|| format!("claude-{pid}"));
            let mut cwd = info
                .get("cwd")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            if cwd.is_none() && lsof_budget > 0 {
                lsof_budget -= 1;
                cwd = lsof_paths(pid, lsof_timeout, true).into_iter().next();
            }
            let title = info
                .get("name")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    cwd.as_ref()
                        .map(|c| basename(c.trim_end_matches('/')).to_string())
                })
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| sid.clone());
            let state = info
                .get("state")
                .and_then(|v| v.as_str())
                .or_else(|| info.get("kind").and_then(|v| v.as_str()))
                .map(|s| s.to_string())
                .unwrap_or_else(|| {
                    if r.cpu > 0.0 {
                        "busy".into()
                    } else {
                        "idle".into()
                    }
                });
            if let Some(wl) = self.claim(
                &subtree(pid, &self.ch),
                "claude",
                Some("claude"),
                &sid,
                &title,
                false,
                Some(&state),
                cwd.as_deref(),
                "process-tree",
                None,
            ) {
                self.add_session("claude", &sid, &title, Some(&state), cwd.as_deref(), wl["rss_bytes"].as_i64(), false, None, None,
                    Some(json!({"busy": info.get("busy").cloned().unwrap_or(Value::Null), "note": "process tree is per Claude session"})));
            }
        }
    }

    // ---- Codex ---------------------------------------------------------------
    pub fn collect_codex(&mut self) {
        let max_sessions = cfg_i64(&self.cfg, &["harnesses", "max_sessions"], 30);
        let query = format!(
            "SELECT id, title, cwd, rollout_path, updated_at, model, tokens_used, archived FROM threads WHERE archived = 0 ORDER BY updated_at DESC LIMIT {max_sessions}"
        );
        let (rows, err) = read_sqlite(&self.paths.codex_db, &query);
        let rows = match (rows, err) {
            (Some(r), _) => {
                self.harnesses.insert("codex".into(), "ok".into());
                r
            }
            (None, Some(e)) => {
                self.harnesses.insert(
                    "codex".into(),
                    format!("unavailable: {}", truncate(&e, 100)),
                );
                Vec::new()
            }
            _ => Vec::new(),
        };
        let mut by_rollout: HashMap<String, Value> = HashMap::new();
        for row in &rows {
            if let Some(rp) = row.get("rollout_path").and_then(|v| v.as_str()) {
                by_rollout.insert(rp.to_string(), row.clone());
            }
            self.add_session("codex",
                row.get("id").and_then(|v| v.as_str()).unwrap_or(""),
                row.get("title").and_then(|v| v.as_str()).unwrap_or("Codex thread"),
                None, row.get("cwd").and_then(|v| v.as_str()), None, true, None,
                row.get("updated_at").and_then(|v| v.as_f64()).map(iso_from_epoch_ms),
                Some(json!({"model": row.get("model").cloned().unwrap_or(Value::Null), "tokens_used": row.get("tokens_used").cloned().unwrap_or(Value::Null),
                            "note": "Codex app-server can host multiple threads; RAM attributed only when a standalone tree is unambiguous"})));
        }
        let max_lsof = cfg_i64(&self.cfg, &["harnesses", "max_lsof_processes"], 8) as usize;
        let lsof_timeout = crate::config::cfg_f64(&self.cfg, &["harnesses", "lsof_timeout_s"], 1.5);
        let mut lsof_budget = max_lsof;
        let pids: Vec<i32> = self.rows.iter().map(|r| r.pid).collect();
        for pid in pids {
            let r = self.by[&pid].clone();
            if basename(argv0(&r.cmd)) != "codex" {
                continue;
            }
            if self.assigned.contains(&pid) || self.ancestor_assigned(pid) {
                continue;
            }
            let mut rollouts = Vec::new();
            if lsof_budget > 0 {
                lsof_budget -= 1;
                rollouts = lsof_paths(pid, lsof_timeout, false)
                    .into_iter()
                    .filter(|p| p.contains("rollout-") && p.ends_with(".jsonl"))
                    .collect();
            }
            let matched: Vec<&Value> = rollouts.iter().filter_map(|p| by_rollout.get(p)).collect();
            if matched.len() == 1 {
                let row = matched[0].clone();
                let sid = row
                    .get("id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let title = row
                    .get("title")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Codex thread")
                    .to_string();
                if let Some(wl) = self.claim(
                    &subtree(pid, &self.ch),
                    "codex",
                    Some("codex"),
                    &sid,
                    &title,
                    false,
                    Some(if r.cpu > 0.0 { "busy" } else { "idle" }),
                    row.get("cwd").and_then(|v| v.as_str()),
                    "process-tree",
                    None,
                ) {
                    self.add_session(
                        "codex",
                        &sid,
                        &title,
                        None,
                        row.get("cwd").and_then(|v| v.as_str()),
                        wl["rss_bytes"].as_i64(),
                        false,
                        None,
                        row.get("updated_at")
                            .and_then(|v| v.as_f64())
                            .map(iso_from_epoch_ms),
                        Some(json!({"note": "matched by open rollout transcript"})),
                    );
                }
            } else {
                self.claim(
                    &subtree(pid, &self.ch),
                    "pool",
                    Some("codex"),
                    &format!("codex-pool-{pid}"),
                    "Codex shared pool",
                    true,
                    None,
                    None,
                    "shared-pool",
                    None,
                );
            }
        }
        let mut remaining = Vec::new();
        for r in &self.rows {
            if basename(argv0(&r.cmd)) == "codex"
                && !self.assigned.contains(&r.pid)
                && !self.ancestor_assigned(r.pid)
            {
                remaining.extend(subtree(r.pid, &self.ch));
            }
        }
        if !remaining.is_empty() {
            self.claim(
                &remaining,
                "pool",
                Some("codex"),
                "codex-pool",
                "Codex shared pool",
                true,
                None,
                None,
                "shared-pool",
                None,
            );
        }
    }

    // ---- Generic apps ----------------------------------------------------------
    pub fn collect_apps(&mut self) {
        let mut groups: BTreeMap<String, Vec<i32>> = BTreeMap::new();
        for r in &self.rows {
            if self.assigned.contains(&r.pid) {
                continue;
            }
            let key = bundle_key(&r.cmd).unwrap_or_else(|| app_label(&r.cmd));
            groups.entry(key).or_default().push(r.pid);
        }
        let mut ordered: Vec<(String, Vec<i32>)> = groups.into_iter().collect();
        ordered.sort_by_key(|(_, pids)| {
            -pids
                .iter()
                .map(|p| self.by.get(p).map(|r| r.rss_bytes).unwrap_or(0))
                .sum::<i64>()
        });
        for (key, pids) in ordered {
            let extra = if key.starts_with('/') {
                Some(json!({"bundle": key}))
            } else {
                None
            };
            let title = if key.starts_with('/') {
                app_label(&key)
            } else {
                key.clone()
            };
            self.claim(
                &pids,
                "app",
                None,
                &key,
                &title,
                true,
                None,
                None,
                "app-rollup",
                extra,
            );
        }
    }
}

pub fn ao_session_id(cmd: &str) -> Option<String> {
    // Patterns: `ao agent-process supervise … --session <id>`, `ao pty-host <id>`, `ao-chat-host <id>`.
    if let Some(idx) = cmd.find("--session ") {
        let rest = &cmd[idx + 10..];
        let id: String = rest.chars().take_while(|c| !c.is_whitespace()).collect();
        if !id.is_empty() && cmd.contains("agent-process supervise") {
            return Some(id);
        }
    }
    if let Some(idx) = cmd.find("ao pty-host ") {
        let rest = &cmd[idx + 12..];
        let id: String = rest.chars().take_while(|c| !c.is_whitespace()).collect();
        if !id.is_empty() {
            return Some(id);
        }
    }
    if let Some(idx) = cmd.find("ao-chat-host ") {
        let rest = &cmd[idx + 13..];
        let id: String = rest.chars().take_while(|c| !c.is_whitespace()).collect();
        if !id.is_empty() {
            return Some(id);
        }
    }
    None
}

pub fn ao_state(session: &Value) -> Option<String> {
    session
        .get("activity")
        .and_then(|a| a.get("state"))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .or_else(|| {
            session
                .get("status")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
        })
}

pub fn collect_harnesses(rows: Vec<ProcessRow>, cfg: &Value) -> Value {
    let mut attr = Attribution::new(rows, cfg.clone());
    run_adapters(&mut attr);
    finish(attr)
}

pub fn run_adapters(attr: &mut Attribution) {
    // Order is part of the accounting contract.
    type AdapterStep = fn(&mut Attribution);
    let steps: Vec<(&str, AdapterStep)> = vec![
        ("collect_ao", Attribution::collect_ao),
        ("collect_t3", Attribution::collect_t3),
        ("collect_opencode", Attribution::collect_opencode),
        ("collect_claude", Attribution::collect_claude),
        ("collect_codex", Attribution::collect_codex),
        ("collect_apps", Attribution::collect_apps),
    ];
    for (name, step) in steps {
        // Each adapter is isolated: a failure becomes a warning, others still run.
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| step(attr)));
        if result.is_err() {
            attr.warnings.push(format!("{name}: adapter failed"));
        }
    }
}

pub fn finish(mut attr: Attribution) -> Value {
    attr.workloads.sort_by(|a, b| {
        b["rss_bytes"]
            .as_i64()
            .unwrap_or(0)
            .cmp(&a["rss_bytes"].as_i64().unwrap_or(0))
    });
    attr.sessions.sort_by(|a, b| {
        let rss = |s: &Value| s["rss_bytes"].as_i64().unwrap_or(0);
        let rep = |s: &Value| s["reported_rss_bytes"].as_i64().unwrap_or(0);
        rss(b).cmp(&rss(a)).then_with(|| rep(b).cmp(&rep(a)))
    });
    json!({
        "sessions": attr.sessions, "workloads": attr.workloads,
        "harnesses": attr.harnesses, "warnings": attr.warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collector::ProcessRow;
    use crate::config::default_config;

    fn row(pid: i32, ppid: i32, rss_mb: i64, cmd: &str) -> ProcessRow {
        ProcessRow::new(pid, ppid, 0.0, rss_mb * 1_048_576, "10:00", "S", cmd)
    }

    #[test]
    fn unique_claim_and_shared_pool() {
        let rows = vec![
            row(1, 0, 1, "launchd"),
            row(10, 1, 100, "ao-chat-host hash /x codex-pool"),
            row(11, 10, 200, "codex app-server"),
            row(20, 1, 50, "ao agent-process supervise --session s1 -- /x"),
            row(21, 20, 25, "codex app-server"),
        ];
        let ch = process_maps(&rows).1;
        let pids = subtree(10, &ch);
        let mut attr = Attribution::new(rows, default_config());
        let wl1 = attr
            .claim(
                &pids,
                "pool",
                Some("ao"),
                "pool",
                "pool",
                true,
                None,
                None,
                "shared-pool",
                None,
            )
            .unwrap();
        assert_eq!(wl1["rss_bytes"], json!(300 * 1_048_576));
        assert_eq!(wl1["process_count"], json!(2));
    }

    #[test]
    fn overlapping_claim_is_noop() {
        let rows = vec![
            row(1, 0, 1, "launchd"),
            row(10, 1, 100, "a"),
            row(11, 10, 50, "b"),
        ];
        let ch = process_maps(&rows).1;
        let mut attr = Attribution::new(rows, default_config());
        assert!(
            attr.claim(
                &subtree(10, &ch),
                "app",
                None,
                "a",
                "a",
                true,
                None,
                None,
                "app-rollup",
                None
            )
            .is_some()
        );
        assert!(
            attr.claim(
                &subtree(10, &ch),
                "app",
                None,
                "b",
                "b",
                true,
                None,
                None,
                "app-rollup",
                None
            )
            .is_none()
        );
        let total: i64 = attr
            .workloads
            .iter()
            .map(|w| w["rss_bytes"].as_i64().unwrap())
            .sum();
        assert_eq!(total, 150 * 1_048_576);
    }
}
