//! Snapshot builder and lock-protected watchdog check pass.

use std::collections::BTreeMap;
use std::fs::OpenOptions;

use serde_json::{Value, json};

use crate::actions::run_actions;
use crate::collector::{classify, collect_metrics, stuck_zombie_groups};
use crate::config::{Paths, cfg_bool, load_config};
use crate::harnesses::collect_harnesses;
use crate::util::{append_jsonl, append_log, atomic_write_json, ensure_dir, now_iso};

/// Apply privacy flags to a status/sessions document before it is stored or served.
/// Default: omit command lines and PIDs.
pub fn apply_privacy(status: &mut Value, cfg: &Value) {
    let include_pids = cfg_bool(&cfg["privacy"], &["include_pids"], false);
    let include_commands = cfg_bool(&cfg["privacy"], &["include_command_lines"], false);
    if !include_pids && let Some(wls) = status.get_mut("workloads").and_then(|w| w.as_array_mut()) {
        for w in wls {
            if let Some(obj) = w.as_object_mut() {
                obj.remove("pids");
            }
        }
    }
    if !include_commands {
        // Workload/session documents never carry raw command lines; stuck samples are
        // already redacted in `stuck_zombie_groups`. Nothing further to strip.
    }
    let _ = include_commands;
}

pub fn collect_status(
    cfg: &Value,
    execute_actions: bool,
    dry: bool,
    log: &mut dyn FnMut(&str),
) -> (Value, Value) {
    let (mut metrics, rows) = collect_metrics();
    let observed_at = now_iso();
    let (level, reasons) = classify(&metrics, cfg);
    let harness = collect_harnesses(rows.clone(), cfg);
    let include_pids = cfg_bool(&cfg["privacy"], &["include_pids"], false);
    let include_commands = cfg_bool(&cfg["privacy"], &["include_command_lines"], false);
    let stuck_groups = stuck_zombie_groups(&rows, 10, include_pids, include_commands);
    let actions = if execute_actions {
        run_actions(&metrics, &rows, &level, cfg, dry, log)
    } else {
        Vec::new()
    };
    let total_rss: i64 = rows.iter().map(|r| r.rss_bytes).sum();
    let workloads = harness["workloads"].as_array().cloned().unwrap_or_default();
    let accounted: i64 = workloads
        .iter()
        .map(|w| w["rss_bytes"].as_i64().unwrap_or(0))
        .sum();
    let mut session_counts: BTreeMap<String, i64> = BTreeMap::new();
    if let Some(sessions) = harness["sessions"].as_array() {
        for s in sessions {
            let key = s["harness"].as_str().unwrap_or("?").to_string();
            *session_counts.entry(key).or_insert(0) += 1;
        }
    }
    metrics.as_object_mut().map(|m| m.remove("accounted"));
    let mut status = json!({
        "schema_version": crate::util::SCHEMA_VERSION,
        "service": "supadog",
        "version": crate::util::VERSION,
        "observed_at": observed_at,
        "stale_after_seconds": crate::config::cfg_i64(&cfg["daemon"], &["stale_after_seconds"], 120),
        "hostname": metrics["hostname"].clone(),
        "platform": metrics["platform"].clone(),
        "level": level,
        "reasons": reasons,
        "metrics": metrics,
        "stuck_groups": stuck_groups,
        "workloads": workloads.iter().take(15).cloned().collect::<Vec<_>>(),
        "sessions_summary": session_counts,
        "accounted": {
            "total_process_rss_mb": (total_rss as f64 / 1_048_576.0 * 10.0).round() / 10.0,
            "accounted_rss_mb": (accounted as f64 / 1_048_576.0 * 10.0).round() / 10.0,
            "unaccounted_rss_mb": (((total_rss - accounted).max(0) as f64) / 1_048_576.0 * 10.0).round() / 10.0,
            "workload_count": workloads.len(),
        },
        "harnesses": harness["harnesses"].clone(),
        "warnings": harness["warnings"].clone(),
        "actions": actions,
        "action_count": actions_len(&harness, execute_actions),
    });
    // action_count reflects executed actions, not harness data.
    let action_count = status["actions"].as_array().map(|a| a.len()).unwrap_or(0);
    status["action_count"] = json!(action_count);
    apply_privacy(&mut status, cfg);
    (status, harness)
}

fn actions_len(_harness: &Value, _execute: bool) -> usize {
    0
}

pub fn write_snapshots(status: &Value, harness: &Value, paths: &Paths) {
    ensure_dir(&paths.state_dir);
    atomic_write_json(&paths.status_file, status);
    let doc = json!({
        "schema_version": crate::util::SCHEMA_VERSION,
        "observed_at": status["observed_at"].clone(),
        "hostname": status["hostname"].clone(),
        "sessions": harness["sessions"].clone(),
        "workloads": harness["workloads"].clone(),
        "stuck_groups": status["stuck_groups"].clone(),
        "harnesses": harness["harnesses"].clone(),
        "warnings": harness["warnings"].clone(),
    });
    atomic_write_json(&paths.sessions_file, &doc);
}

/// Single-instance lock file handle; a second pass is a no-op.
pub struct CheckLock {
    _file: std::fs::File,
}

pub fn try_lock(paths: &Paths) -> Option<CheckLock> {
    ensure_dir(&paths.state_dir);
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&paths.lock_file)
        .ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::io::AsRawFd;
        unsafe extern "C" {
            fn flock(fd: i32, op: i32) -> i32;
        }
        const LOCK_EX_NB: i32 = 2 | 4; // LOCK_EX | LOCK_NB
        let rc = unsafe { flock(file.as_raw_fd(), LOCK_EX_NB) };
        if rc != 0 {
            return None;
        }
    }
    Some(CheckLock { _file: file })
}

pub fn run_check(dry: bool, verbose: bool) -> i32 {
    let (cfg, paths) = load_config();
    run_check_with(&cfg, &paths, dry, verbose)
}

pub fn run_check_with(cfg: &Value, paths: &Paths, dry: bool, verbose: bool) -> i32 {
    ensure_dir(&paths.state_dir);
    let _lock = match try_lock(paths) {
        Some(l) => l,
        None => return 0,
    };
    let log_path = paths.log_file.clone();
    let mut log_fn = |msg: &str| append_log(&log_path, msg, verbose);
    let (status, harness) = collect_status(cfg, true, dry, &mut log_fn);
    write_snapshots(&status, &harness, paths);
    if let Some(actions) = status["actions"].as_array() {
        for act in actions {
            let mut rec = act.clone();
            rec["observed_at"] = status["observed_at"].clone();
            append_jsonl(&paths.audit_file, &rec);
        }
    }
    let met = &status["metrics"];
    let mem = &met["memory"];
    let procs = &met["processes"];
    let reasons = status["reasons"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|r| r.as_str())
                .collect::<Vec<_>>()
                .join("; ")
        })
        .unwrap_or_default();
    append_log(
        &paths.log_file,
        &format!(
            "{} free={}% swap={:.1}/{:.1}GB load={}/{}/{} procs={} stuck={} zombie={} actions={}{}",
            status["level"].as_str().unwrap_or("?"),
            mem["free_pct"]
                .as_f64()
                .map(|v| v.to_string())
                .unwrap_or_else(|| "-".into()),
            mem["swap_used_gb"].as_f64().unwrap_or(0.0),
            mem["swap_total_gb"].as_f64().unwrap_or(0.0),
            met["load"]["1"],
            met["load"]["5"],
            met["load"]["15"],
            procs["total"],
            procs["stuck"],
            procs["zombie"],
            status["action_count"],
            if reasons.is_empty() {
                String::new()
            } else {
                format!(" [{reasons}]")
            },
        ),
        verbose,
    );
    0
}
