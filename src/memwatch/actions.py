"""Safe, verified cleanup actions and action ladder."""
import datetime
import json
import os
import re
import signal
import time

from .collector import process_maps, subtree
from .util import parse_etime, run, truncate


def _identity_map():
    """Return pid -> (start_token, command) using ps lstart."""
    rc, out, _ = run(["ps", "-Ao", "pid=,lstart=,command="], 12)
    if rc != 0:
        return {}
    result = {}
    for line in out.splitlines():
        parts = line.strip().split(None, 6)
        if len(parts) < 7:
            continue
        try:
            pid = int(parts[0])
            start = " ".join(parts[1:6])
            result[pid] = (start, parts[6])
        except Exception:
            continue
    return result


def _verify(current, expected):
    verified = []
    for pid, (start, _cmd) in expected.items():
        cur = current.get(pid)
        if cur and cur[0] == start:
            verified.append(pid)
    return verified


def kill_tree(pids, reason, dry=False, log_fn=None):
    """Terminate a process tree with PID-start revalidation before each signal."""
    pids = [p for p in dict.fromkeys(pids) if p and p != os.getpid()]
    if not pids:
        return None
    ids = _identity_map()
    expected = {p: ids[p] for p in pids if p in ids}
    if not expected:
        return None
    current = _identity_map()
    verified = [p for p in _verify(current, expected)]
    if not verified:
        return None
    if dry:
        if log_fn:
            log_fn("DRY-RUN would kill %d procs (%s)" % (len(verified), reason))
        return {"action": "kill_tree", "dry_run": True, "reason": reason,
                "pid_count": len(verified), "pid_preview": sorted(verified)[:8]}
    for p in verified:
        try:
            os.kill(p, signal.SIGTERM)
        except (ProcessLookupError, PermissionError):
            pass
    time.sleep(2)
    survivors = _verify(_identity_map(), {p: expected[p] for p in verified})
    for p in survivors:
        try:
            os.kill(p, signal.SIGKILL)
        except (ProcessLookupError, PermissionError):
            pass
    if survivors:
        time.sleep(1)
    if log_fn:
        log_fn("killed %d procs (%s)" % (len(verified), reason))
    return {"action": "kill_tree", "reason": reason, "pid_count": len(verified),
            "pid_preview": sorted(verified)[:8]}


def cleanup_stuck_simulators(rows, cfg, dry=False, log_fn=None):
    actions = []
    by, ch = process_maps(rows)
    threshold = cfg["actions"]["simulator_stuck_threshold"]

    # Stuck simctl commands (delete/create/etc.) older than two minutes.
    for r in rows:
        cmd = r["cmd"]
        if "/bin/simctl " in cmd and cmd.lstrip().startswith("/Library/Developer/"):
            if r["etime_s"] > 120 and (r["stat"].startswith("U") or r["stat"].startswith("?")):
                rec = kill_tree(subtree(r["pid"], ch), "stuck simctl %d" % r["pid"], dry, log_fn)
                if rec:
                    rec["action"] = "kill_stuck_simctl"
                    actions.append(rec)

    # Wedged simulator runtimes: many U/Z processes, no app/test, no CPU.
    roots = [r for r in rows if "launchd_sim" in r["cmd"] and "/CoreSimulator/Devices/" in r["cmd"]]
    for root in roots:
        pids = subtree(root["pid"], ch)
        procs = [by[p] for p in pids if p in by]
        stuck = sum(1 for p in procs if p["stuck"])
        zombie = sum(1 for p in procs if p["zombie"])
        maxcpu = max([p["cpu"] for p in procs] or [0.0])
        custom = any(
            "/data/Containers/Bundle/Application/" in p["cmd"]
            or "BetterFit" in p["cmd"]
            or "XCTest" in p["cmd"]
            or "xctest" in p["cmd"]
            or "XCUI" in p["cmd"]
            for p in procs
        )
        if stuck + zombie >= threshold and not custom and maxcpu < 2.0:
            rec = kill_tree(pids, "wedged simulator root=%d stuck=%d zombie=%d" %
                            (root["pid"], stuck, zombie), dry, log_fn)
            if rec:
                rec["action"] = "kill_wedged_simulator"
                rec["stuck"] = stuck
                rec["zombie"] = zombie
                actions.append(rec)
    return actions


def cleanup_detached_ao_hosts(rows, cfg, dry=False, log_fn=None):
    actions = []
    by, ch = process_maps(rows)
    min_age = cfg["actions"]["detached_host_min_age_s"]
    roots = [r for r in rows
             if "ao-chat-host" in r["cmd"] and r["ppid"] == 1
             and r["cpu"] < 0.5 and r["etime_s"] >= min_age]
    for root in roots:
        rec = kill_tree(subtree(root["pid"], ch), "detached AO chat-host %d" % root["pid"], dry, log_fn)
        if rec:
            rec["action"] = "kill_detached_ao_host"
            actions.append(rec)
    return actions


def _ao_age_minutes(activity):
    if not isinstance(activity, dict):
        return None
    value = activity.get("lastActivityAt")
    if not value:
        return None
    try:
        dt = datetime.datetime.fromisoformat(value.replace("Z", "+00:00"))
        return (datetime.datetime.now(datetime.timezone.utc) - dt).total_seconds() / 60.0
    except Exception:
        return None


def exit_idle_ao_sessions(metrics, level, cfg, dry=False, log_fn=None):
    actions = []
    ao_cli = cfg["harnesses"]["ao_cli"]
    timeout = cfg["harnesses"]["ao_timeout_s"]
    if not os.path.exists(ao_cli):
        return actions
    rc, out, err = run([ao_cli, "session", "top", "--json"], timeout + 10)
    if rc != 0:
        if log_fn:
            log_fn("AO session top failed: %s" % (err or out)[:140])
        return actions
    try:
        data = json.loads(out).get("data", [])
    except Exception as exc:
        if log_fn:
            log_fn("AO session top parse failed: %s" % exc)
        return actions
    free_pct = (metrics.get("memory", {}).get("free_pct") or 100.0)
    stuck = metrics.get("processes", {}).get("stuck", 0)
    if level == "EMERGENCY" and (free_pct <= 5 or stuck >= 80):
        min_age = float(cfg["actions"]["idle_ao_emergency_minutes"])
    else:
        min_age = float(cfg["actions"]["idle_ao_minutes"])
    max_sessions = int(cfg["actions"]["max_ao_exits_per_pass"])
    targets = []
    for s in data:
        act = s.get("activity") if isinstance(s.get("activity"), dict) else {}
        if act.get("state") != "idle" or s.get("status") == "working":
            continue
        if not (s.get("rssBytes") or s.get("processCount")):
            continue  # no live resources to reclaim (also skips broken metadata-only sessions)
        age = _ao_age_minutes(act)
        if age is not None and age >= min_age:
            targets.append((s["id"], age))
    targets.sort(key=lambda x: -x[1])
    for sid, age in targets[:max_sessions]:
        if dry:
            if log_fn:
                log_fn("DRY-RUN would exit idle AO session %s (idle %.1fm)" % (sid, age))
            continue
        rc2, out2, err2 = run([ao_cli, "session", "get", sid, "--json"], timeout)
        if rc2 != 0:
            if log_fn:
                log_fn("AO session get %s failed: %s" % (sid, (err2 or out2)[:120]))
            continue
        try:
            sess = json.loads(out2).get("session", {})
            act = sess.get("activity") if isinstance(sess.get("activity"), dict) else {}
            age2 = _ao_age_minutes(act)
            if act.get("state") != "idle" or sess.get("status") == "working" or (age2 is not None and age2 < min_age):
                if log_fn:
                    log_fn("AO session %s no longer idle; skipped" % sid)
                continue
        except Exception:
            continue
        rc3, out3, err3 = run([ao_cli, "session", "exit-agent", sid, "--json"], timeout + 10)
        if rc3 == 0:
            actions.append({"action": "exit_idle_ao_session", "session": sid, "idle_minutes": round(age, 1)})
            if log_fn:
                log_fn("exited idle AO session %s (idle %.1fm)" % (sid, age))
        else:
            if log_fn:
                log_fn("AO exit-agent %s failed: %s" % (sid, (err3 or out3)[:120]))
    return actions


def _hid_idle_seconds():
    rc, out, _ = run(["ioreg", "-c", "IOHIDSystem"], 5)
    m = re.search(r'"HIDIdleTime"\s*=\s*(\d+)', out or "")
    if m:
        return int(m.group(1)) / 1e9
    return 0.0


def emergency_close_idle_apps(rows, cfg, dry=False, log_fn=None):
    actions = []
    if not cfg["actions"].get("emergency_close_idle_apps", True):
        return actions
    if _hid_idle_seconds() < float(cfg["actions"]["hid_idle_required_s"]):
        return actions
    by, ch = process_maps(rows)
    max_cpu = float(cfg["actions"]["max_app_cpu"])
    for pattern in cfg.get("known_idle_apps", []):
        matches = [r for r in rows if r["cmd"].startswith(pattern)]
        for root in matches:
            pids = subtree(root["pid"], ch)
            procs = [by[p] for p in pids if p in by]
            if procs and max(p["cpu"] for p in procs) < max_cpu:
                rec = kill_tree(pids, "idle app %s" % os.path.basename(pattern), dry, log_fn)
                if rec:
                    rec["action"] = "close_idle_app"
                    rec["app"] = os.path.basename(pattern)
                    actions.append(rec)
    return actions


def run_actions(metrics, rows, level, cfg, dry=False, log_fn=None):
    actions = []
    actions += cleanup_stuck_simulators(rows, cfg, dry, log_fn)
    actions += cleanup_detached_ao_hosts(rows, cfg, dry, log_fn)
    if level in ("WARN", "EMERGENCY"):
        actions += exit_idle_ao_sessions(metrics, level, cfg, dry, log_fn)
    if level == "EMERGENCY":
        actions += emergency_close_idle_apps(rows, cfg, dry, log_fn)
    return actions
