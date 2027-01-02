//! Snapshot builder and lock-protected watchdog check pass.

use std::collections::BTreeMap;
use std::fs::OpenOptions;

use serde_json::{Value, json};

use crate::actions::run_actions;
use crate::collector::{ProcessRow, classify, collect_metrics, stuck_zombie_groups};
use crate::config::{Paths, cfg_bool, load_config};
use crate::harnesses::collect_harnesses;
use crate::util::{append_jsonl, append_log, atomic_write_json, ensure_dir, now_iso};

/// Remove a field from every object in `doc[list]`.
fn strip_field(doc: &mut Value, list: &str, field: &str) {
    for item in doc
        .get_mut(list)
        .and_then(|v| v.as_array_mut())
        .into_iter()
        .flatten()
    {
        if let Some(obj) = item.as_object_mut() {
            obj.remove(field);
        }
    }
}

/// Apply privacy flags to a status/sessions document before it is stored or served.
/// Default: omit PIDs. Raw command lines never reach these documents; stuck-process samples are
/// redacted where they are collected.
pub fn apply_privacy(status: &mut Value, cfg: &Value) {
    if cfg_bool(&cfg["privacy"], &["include_pids"], false) {
        return;
    }
    strip_field(status, "workloads", "pids");
    strip_field(status, "actions", "pid_preview");
}

/// One full look at the machine, with the raw rows kept for follow-up work in the same process.
pub struct Pass {
    pub metrics: Value,
    pub rows: Vec<ProcessRow>,
    pub level: String,
    pub status: Value,
    pub harness: Value,
    /// Action records with full detail, for the local audit log.
    pub actions: Vec<Value>,
}

pub fn collect_status(
    cfg: &Value,
    execute_actions: bool,
    dry: bool,
    log: &mut dyn FnMut(&str),
) -> (Value, Value) {
    let pass = collect_pass(cfg, execute_actions, dry, log);
    (pass.status, pass.harness)
}

pub fn collect_pass(
    cfg: &Value,
    execute_actions: bool,
    dry: bool,
    log: &mut dyn FnMut(&str),
) -> Pass {
    let (metrics, rows) = collect_metrics();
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
    let mut warnings = harness["warnings"].as_array().cloned().unwrap_or_default();
    if let Some(error) = metrics["processes"]["error"].as_str() {
        warnings.push(json!(format!("process list unavailable: {error}")));
    }
    let mut shown_metrics = metrics.clone();
    if let Some(m) = shown_metrics.as_object_mut() {
        m.remove("accounted");
    }
    let action_count = actions.len();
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
        "metrics": shown_metrics,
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
        "warnings": warnings,
        "actions": actions.clone(),
        "action_count": action_count,
    });
    apply_privacy(&mut status, cfg);
    Pass {
        metrics,
        rows,
        level,
        status,
        harness,
        actions,
    }
}

pub fn write_snapshots(status: &Value, harness: &Value, cfg: &Value, paths: &Paths) {
    ensure_dir(&paths.state_dir);
    atomic_write_json(&paths.status_file, status);
    let mut doc = json!({
        "schema_version": crate::util::SCHEMA_VERSION,
        "observed_at": status["observed_at"].clone(),
        "hostname": status["hostname"].clone(),
        "sessions": harness["sessions"].clone(),
        "workloads": harness["workloads"].clone(),
        "stuck_groups": status["stuck_groups"].clone(),
        "harnesses": harness["harnesses"].clone(),
        "warnings": harness["warnings"].clone(),
    });
    // This file is what `/v1/sessions` serves to other machines.
    apply_privacy(&mut doc, cfg);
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
    let pass = collect_pass(cfg, true, dry, &mut log_fn);
    let status = &pass.status;
    write_snapshots(status, &pass.harness, cfg, paths);
    crate::history::record(paths, &pass.rows, &pass.harness["workloads"]);
    for mut rec in pass.actions {
        rec["observed_at"] = status["observed_at"].clone();
        append_jsonl(&paths.audit_file, &rec);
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
            "{} free={}% swap={:.1}/{:.1}GB load={}/{}/{} cpu={}% procs={} stuck={} zombie={} actions={}{}",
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
            met["cpu"]["used_pct"]
                .as_f64()
                .map(|v| v.to_string())
                .unwrap_or_else(|| "-".into()),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_documents_omit_pids_by_default() {
        let doc = json!({
            "workloads": [{"title": "a", "pids": [1, 2]}],
            "actions": [{"action": "kill_tree", "pid_preview": [3]}],
        });
        let mut hidden = doc.clone();
        apply_privacy(&mut hidden, &crate::config::default_config());
        assert!(hidden["workloads"][0].get("pids").is_none());
        assert!(hidden["actions"][0].get("pid_preview").is_none());

        // The sessions file is written from the raw harness data, so it is checked on its own.
        let dir = crate::config::tempfile_dir::TempDir::new();
        let paths = crate::config::paths_in(&dir.path);
        let harness = json!({"workloads": [{"title": "a", "pids": [1, 2]}], "sessions": []});
        write_snapshots(
            &json!({}),
            &harness,
            &crate::config::default_config(),
            &paths,
        );
        let text = std::fs::read_to_string(&paths.sessions_file).unwrap();
        assert!(text.contains("\"title\""));
        assert!(!text.contains("pids"));

        let mut shown = doc.clone();
        apply_privacy(&mut shown, &json!({"privacy": {"include_pids": true}}));
        assert_eq!(shown, doc);
    }
}
