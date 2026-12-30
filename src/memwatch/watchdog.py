"""Snapshot builder and lock-protected watchdog check pass."""
import collections
import fcntl
import os
import time

from . import SCHEMA_VERSION, __version__
from .actions import run_actions
from .collector import classify, collect_metrics, stuck_zombie_groups
from .config import load_config
from .harnesses import collect_harnesses
from .util import append_jsonl, append_log, atomic_write_json, ensure_dir, now_iso, truncate


def collect_status(cfg=None, paths=None, execute_actions=False, dry=True, log_fn=None):
    if cfg is None:
        cfg, paths = load_config()
    metrics, rows = collect_metrics()
    metrics["observed_at"] = now_iso()
    level, reasons = classify(metrics, cfg)
    harness = collect_harnesses(rows, cfg)
    stuck_groups = stuck_zombie_groups(rows, limit=10)
    actions = []
    if execute_actions:
        actions = run_actions(metrics, rows, level, cfg, dry=dry, log_fn=log_fn)
    total_rss = sum(r["rss_bytes"] for r in rows)
    accounted = sum(w["rss_bytes"] for w in harness["workloads"])
    session_counts = collections.Counter()
    for s in harness["sessions"]:
        session_counts[s["harness"]] += 1
    status = {
        "schema_version": SCHEMA_VERSION,
        "service": "memwatch",
        "version": __version__,
        "observed_at": metrics.pop("observed_at"),
        "stale_after_seconds": cfg["daemon"]["stale_after_seconds"],
        "hostname": metrics["hostname"],
        "platform": metrics["platform"],
        "level": level,
        "reasons": reasons,
        "metrics": metrics,
        "stuck_groups": stuck_groups,
        "workloads": harness["workloads"][:15],
        "sessions_summary": dict(session_counts),
        "accounted": {
            "total_process_rss_mb": round(total_rss / 1048576.0, 1),
            "accounted_rss_mb": round(accounted / 1048576.0, 1),
            "unaccounted_rss_mb": round(max(0, total_rss - accounted) / 1048576.0, 1),
            "workload_count": len(harness["workloads"]),
        },
        "harnesses": harness["harnesses"],
        "warnings": harness["warnings"],
        "actions": actions,
        "action_count": len(actions),
    }
    return status, harness, rows


def write_snapshots(status, harness, cfg, paths):
    ensure_dir(paths["state_dir"])
    atomic_write_json(paths["status_file"], status, mode=0o600)
    doc = {
        "schema_version": SCHEMA_VERSION,
        "observed_at": status["observed_at"],
        "hostname": status["hostname"],
        "sessions": harness["sessions"],
        "workloads": harness["workloads"],
        "stuck_groups": status["stuck_groups"],
        "harnesses": harness["harnesses"],
        "warnings": harness["warnings"],
    }
    atomic_write_json(paths["sessions_file"], doc, mode=0o600)


def run_check(dry=False, verbose=False):
    cfg, paths = load_config()
    ensure_dir(paths["state_dir"])
    lockf = open(paths["lock_file"], "w")
    try:
        fcntl.flock(lockf, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except BlockingIOError:
        return 0
    try:
        lines = []

        def log_fn(msg):
            lines.append(msg)
            append_log(paths["log_file"], msg, echo=verbose)

        status, harness, _rows = collect_status(
            cfg, paths, execute_actions=True, dry=dry, log_fn=log_fn
        )
        write_snapshots(status, harness, cfg, paths)
        for act in status.get("actions", []):
            rec = dict(act)
            rec["observed_at"] = status["observed_at"]
            append_jsonl(paths["audit_file"], rec)
        met = status["metrics"]
        mem = met["memory"]
        procs = met["processes"]
        append_log(
            paths["log_file"],
            "%s free=%s%% swap=%.1f/%.1fGB load=%s/%s/%s procs=%d stuck=%d zombie=%d actions=%d%s" % (
                status["level"], mem.get("free_pct"),
                mem.get("swap_used_gb") or 0.0, mem.get("swap_total_gb") or 0.0,
                met["load"]["1"], met["load"]["5"], met["load"]["15"],
                procs["total"], procs["stuck"], procs["zombie"],
                status["action_count"], (" [" + "; ".join(status["reasons"]) + "]") if status["reasons"] else "",
            ),
            echo=verbose,
        )
        return 0
    except Exception as exc:
        append_log(paths["log_file"], "ERROR: %r" % (exc,), echo=True)
        return 1
    finally:
        try:
            fcntl.flock(lockf, fcntl.LOCK_UN)
        except Exception:
            pass
        lockf.close()
