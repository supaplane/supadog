"""System metrics and process-tree helpers for macOS and Linux."""
import os
import re
import socket
import sys
import time

from .util import parse_etime, run, truncate

PRESSURE_LABELS = {0: "unknown", 1: "normal", 2: "warning", 4: "critical"}


def _parse_swap_macos(text):
    m = re.search(r"total = ([\d.]+)M\s+used = ([\d.]+)M\s+free = ([\d.]+)M", text)
    if not m:
        return 0.0, 0.0, 0.0
    total, used, free = (float(m.group(i)) / 1024.0 for i in (1, 2, 3))
    return used, total, free


def _parse_vm_stat(text):
    page_size = 16384
    m = re.search(r"page size of (\d+) bytes", text)
    if m:
        page_size = int(m.group(1))
    values = {}
    for line in text.splitlines():
        m = re.match(r'"?([A-Za-z][^:"]*)"?:\s+(\d+)', line.strip())
        if m:
            values[m.group(1).strip()] = int(m.group(2))
    multiplier = page_size / 1073741824.0
    return {
        "page_size": page_size,
        "free_gb": round(values.get("Pages free", 0) * multiplier, 3),
        "active_gb": round(values.get("Pages active", 0) * multiplier, 3),
        "inactive_gb": round(values.get("Pages inactive", 0) * multiplier, 3),
        "speculative_gb": round(values.get("Pages speculative", 0) * multiplier, 3),
        "wired_gb": round(values.get("Pages wired down", 0) * multiplier, 3),
        "compressor_gb": round(values.get("Pages occupied by compressor", 0) * multiplier, 3),
        "compressed_gb": round(values.get("Pages stored in compressor", 0) * multiplier, 3),
    }


def _macos_metrics():
    total_bytes = 0
    rc, out, _ = run(["sysctl", "-n", "hw.memsize"], 5)
    if rc == 0:
        try:
            total_bytes = int(out.strip())
        except Exception:
            pass

    pressure_level = None
    rc, out, _ = run(["sysctl", "-n", "kern.memorystatus_vm_pressure_level"], 5)
    if rc == 0:
        try:
            pressure_level = int(out.strip())
        except Exception:
            pass

    free_pct = None
    rc, out, _ = run(["sysctl", "-n", "kern.memorystatus_level"], 5)
    if rc == 0:
        try:
            free_pct = float(out.strip())
        except Exception:
            pass
    if free_pct is None:
        rc, out, _ = run(["memory_pressure", "-Q"], 10)
        m = re.search(r"free percentage:\s*([\d.]+)%", out or "")
        if m:
            free_pct = float(m.group(1))

    swap_used, swap_total, swap_free = 0.0, 0.0, 0.0
    rc, out, _ = run(["sysctl", "vm.swapusage"], 5)
    if rc == 0:
        swap_used, swap_total, swap_free = _parse_swap_macos(out)

    vm = {}
    rc, out, _ = run(["vm_stat"], 5)
    if rc == 0:
        vm = _parse_vm_stat(out)

    return {
        "total_gb": round(total_bytes / 1073741824.0, 2) if total_bytes else None,
        "free_pct": free_pct,
        "pressure_level": pressure_level,
        "pressure_label": PRESSURE_LABELS.get(pressure_level, "unknown") if pressure_level is not None else "unknown",
        "swap_used_gb": round(swap_used, 2),
        "swap_total_gb": round(swap_total, 2),
        "swap_free_gb": round(swap_free, 2),
        "vm": vm,
    }


def _linux_metrics():
    mem = {}
    try:
        with open("/proc/meminfo") as f:
            for line in f:
                parts = line.split()
                if len(parts) >= 2 and parts[0].endswith(":"):
                    try:
                        mem[parts[0][:-1]] = int(parts[1]) * 1024
                    except Exception:
                        pass
    except Exception:
        pass
    total = mem.get("MemTotal", 0)
    available = mem.get("MemAvailable", mem.get("MemFree", 0))
    swap_total = mem.get("SwapTotal", 0)
    swap_free = mem.get("SwapFree", 0)
    free_pct = (available / total * 100.0) if total else None
    pressure_level = None
    psi = {}
    try:
        with open("/proc/pressure/memory") as f:
            for line in f:
                for key in ("some", "full"):
                    if line.startswith(key + " "):
                        for token in line.split()[1:]:
                            if "=" in token:
                                k, v = token.split("=", 1)
                                psi[key + "_" + k] = float(v)
    except Exception:
        pass
    avg10 = psi.get("some_avg10")
    if avg10 is not None:
        pressure_level = 4 if avg10 >= 40 else 2 if avg10 >= 10 else 1
    return {
        "total_gb": round(total / 1073741824.0, 2) if total else None,
        "free_pct": round(free_pct, 1) if free_pct is not None else None,
        "pressure_level": pressure_level,
        "pressure_label": PRESSURE_LABELS.get(pressure_level, "unknown") if pressure_level is not None else "unknown",
        "swap_used_gb": round((swap_total - swap_free) / 1073741824.0, 2),
        "swap_total_gb": round(swap_total / 1073741824.0, 2),
        "swap_free_gb": round(swap_free / 1073741824.0, 2),
        "psi": psi,
    }


def process_snapshot():
    """Return one parsed ps snapshot, sorted by PID."""
    rc, out, err = run(["ps", "-Ao", "pid=,ppid=,%cpu=,rss=,etime=,stat=,command="], 12)
    if rc != 0:
        raise RuntimeError("ps failed: %s" % (err or out))
    rows = []
    for line in out.splitlines():
        parts = line.strip().split(None, 6)
        if len(parts) < 7:
            continue
        try:
            rows.append({
                "pid": int(parts[0]),
                "ppid": int(parts[1]),
                "cpu": float(parts[2]),
                "rss_bytes": int(parts[3]) * 1024,
                "etime": parts[4],
                "etime_s": parse_etime(parts[4]),
                "stat": parts[5],
                "cmd": parts[6],
                "stuck": parts[5].startswith("U"),
                "zombie": parts[5].startswith("Z"),
                "running": parts[5].startswith("R"),
                "stopped": parts[5].startswith("T"),
            })
        except Exception:
            continue
    rows.sort(key=lambda r: r["pid"])
    return rows


def collect_metrics():
    load1, load5, load15 = os.getloadavg()
    cpu_count = os.cpu_count() or 1
    if sys.platform == "darwin":
        mem = _macos_metrics()
    else:
        mem = _linux_metrics()
    rows = process_snapshot()
    counts = {
        "total": len(rows),
        "running": sum(1 for r in rows if r["running"]),
        "stuck": sum(1 for r in rows if r["stuck"]),
        "zombie": sum(1 for r in rows if r["zombie"]),
        "stopped": sum(1 for r in rows if r["stopped"]),
        "sleeping": sum(1 for r in rows if r["stat"].startswith("S")),
    }
    return {
        "observed_at": None,  # filled by caller
        "hostname": socket.gethostname(),
        "platform": "macos" if sys.platform == "darwin" else "linux",
        "cpu_count": cpu_count,
        "load": {
            "1": round(load1, 2), "5": round(load5, 2), "15": round(load15, 2),
            "per_core": round(load1 / cpu_count, 2),
        },
        "memory": mem,
        "processes": counts,
        "accounted": {},
    }, rows


def classify(metrics, cfg):
    th = cfg["thresholds"]
    mem = metrics.get("memory", {})
    procs = metrics.get("processes", {})
    load = metrics.get("load", {})
    reasons = []
    level = "OK"

    def worse(new):
        nonlocal level
        order = {"OK": 0, "WARN": 1, "EMERGENCY": 2}
        if order[new] > order[level]:
            level = new

    pressure = mem.get("pressure_level")
    if pressure == 4:
        worse("EMERGENCY")
        reasons.append("memory_pressure=critical")
    elif pressure == 2:
        worse("WARN")
        reasons.append("memory_pressure=warning")

    free_pct = mem.get("free_pct")
    if free_pct is not None:
        if free_pct <= th["emergency_free_pct"]:
            worse("EMERGENCY")
            reasons.append("free_pct=%s<=%s" % (free_pct, th["emergency_free_pct"]))
        elif free_pct <= th["warn_free_pct"]:
            worse("WARN")
            reasons.append("free_pct=%s<=%s" % (free_pct, th["warn_free_pct"]))

    swap = mem.get("swap_used_gb") or 0.0
    if swap >= th["emergency_swap_gb"]:
        worse("EMERGENCY")
        reasons.append("swap_used_gb=%s>=%s" % (swap, th["emergency_swap_gb"]))
    elif swap >= th["warn_swap_gb"]:
        worse("WARN")
        reasons.append("swap_used_gb=%s>=%s" % (swap, th["warn_swap_gb"]))

    stuck = procs.get("stuck", 0)
    if stuck >= th["emergency_stuck"]:
        worse("EMERGENCY")
        reasons.append("stuck=%d>=%d" % (stuck, th["emergency_stuck"]))
    elif stuck >= th["warn_stuck"]:
        worse("WARN")
        reasons.append("stuck=%d>=%d" % (stuck, th["warn_stuck"]))

    zombie = procs.get("zombie", 0)
    if zombie >= th["emergency_zombie"]:
        worse("EMERGENCY")
        reasons.append("zombie=%d>=%d" % (zombie, th["emergency_zombie"]))
    elif zombie >= th["warn_zombie"]:
        worse("WARN")
        reasons.append("zombie=%d>=%d" % (zombie, th["warn_zombie"]))

    per_core = load.get("per_core", 0.0)
    if per_core >= th["emergency_load_per_core"]:
        worse("EMERGENCY")
        reasons.append("load_per_core=%s>=%s" % (per_core, th["emergency_load_per_core"]))
    elif per_core >= th["warn_load_per_core"]:
        worse("WARN")
        reasons.append("load_per_core=%s>=%s" % (per_core, th["warn_load_per_core"]))

    return level, reasons


# ---- process-tree helpers -------------------------------------------------

def process_maps(rows):
    by = {r["pid"]: r for r in rows}
    children = {}
    for r in rows:
        children.setdefault(r["ppid"], []).append(r["pid"])
    return by, children


def subtree(pid, children, seen=None):
    if seen is None:
        seen = set()
    if pid in seen:
        return []
    seen.add(pid)
    result = [pid]
    for child in children.get(pid, []):
        result += subtree(child, children, seen)
    return result


def ancestors(pid, by):
    result = []
    seen = set()
    cur = pid
    while cur in by and cur not in seen:
        seen.add(cur)
        ppid = by[cur]["ppid"]
        if ppid not in by or ppid == cur:
            break
        result.append(ppid)
        cur = ppid
    return result


def root_ancestor(pid, by):
    cur = pid
    seen = set()
    while cur in by and by[cur]["ppid"] in by and by[cur]["ppid"] != cur and cur not in seen:
        seen.add(cur)
        cur = by[cur]["ppid"]
    return cur


def workload_stats(pids, by):
    unique = [p for p in dict.fromkeys(pids) if p in by]
    return {
        "rss_bytes": sum(by[p]["rss_bytes"] for p in unique),
        "cpu": round(sum(by[p]["cpu"] for p in unique), 1),
        "process_count": len(unique),
        "stuck": sum(1 for p in unique if by[p]["stuck"]),
        "zombie": sum(1 for p in unique if by[p]["zombie"]),
        "pids": unique,
    }


APP_RE = re.compile(r"(?:/System)?/Applications/([^/]+)\.app/")
BUNDLE_RE = re.compile(r"(/Applications/[^/]+\.app/)")


def app_label(cmd):
    m = APP_RE.search(cmd or "")
    if m:
        return m.group(1)
    if "launchd_sim" in (cmd or ""):
        return "iOS Simulator"
    base = os.path.basename((cmd or "").split()[0]) if (cmd or "").split() else "unknown"
    return base[:48] or "unknown"


def bundle_key(cmd):
    m = BUNDLE_RE.search(cmd or "")
    if m:
        return m.group(1)
    return None


def stuck_zombie_groups(rows, limit=10):
    by, children = process_maps(rows)
    groups = {}
    for r in rows:
        if not (r["stuck"] or r["zombie"]):
            continue
        root = root_ancestor(r["pid"], by)
        g = groups.setdefault(root, {
            "root_pid": root,
            "root_label": app_label(by[root]["cmd"]) if root in by else "unknown",
            "stuck": 0,
            "zombie": 0,
            "rss_bytes": 0,
            "sample": [],
        })
        if r["stuck"]:
            g["stuck"] += 1
            g["rss_bytes"] += r["rss_bytes"]
        else:
            g["zombie"] += 1
        if len(g["sample"]) < 2:
            g["sample"].append(truncate(r["cmd"], 120))
    out = sorted(groups.values(), key=lambda g: (-(g["stuck"] + g["zombie"]), -g["rss_bytes"]))
    return out[:limit]
