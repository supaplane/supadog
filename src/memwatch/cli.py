"""Command-line interface for memwatch."""
import argparse
import getpass
import json
import os
import sys
import time

from . import __version__
from .actions import _ao_age_minutes
from .collector import classify, collect_metrics
from .config import (
    add_remote,
    create_token,
    list_tokens,
    load_config,
    load_remotes,
    load_tokens,
    remove_remote,
    revoke_token,
)
from .install import (
    install_service,
    service_status as get_service_status,
    uninstall_service,
)
from .remote import fetch_all, fetch_remote, remote_names
from .server import run_server
from .util import format_mb, read_json, truncate
from .watchdog import collect_status, run_check


def _print_status(status):
    m = status.get("metrics", {})
    mem = m.get("memory", {})
    procs = m.get("processes", {})
    load = m.get("load", {})
    print("%s  level=%s  %s" % (status.get("hostname"), status.get("level"), status.get("observed_at")))
    if status.get("reasons"):
        print("  reasons: %s" % ", ".join(status["reasons"]))
    print("  memory: free_pct=%s%% pressure=%s total=%sGB compressor=%sGB" % (
        mem.get("free_pct"), mem.get("pressure_label"), mem.get("total_gb"),
        (mem.get("vm", {}) or {}).get("compressor_gb", "-")))
    print("  swap: %.1f / %.1f GB used" % (mem.get("swap_used_gb") or 0.0, mem.get("swap_total_gb") or 0.0))
    print("  load: %s / %s / %s per_core=%s (%s CPUs)" % (
        load.get("1"), load.get("5"), load.get("15"), load.get("per_core"), m.get("cpu_count")))
    print("  processes: %d total, %d running, %d stuck, %d zombie" % (
        procs.get("total", 0), procs.get("running", 0), procs.get("stuck", 0), procs.get("zombie", 0)))
    if status.get("harnesses"):
        print("  harnesses: %s" % ", ".join("%s=%s" % (k, v) for k, v in sorted(status["harnesses"].items())))
    if status.get("stuck_groups"):
        print("  stuck/zombie groups:")
        for g in status["stuck_groups"][:5]:
            print("    %-22s stuck=%d zombie=%d rss=%sMB" % (
                g.get("root_label"), g.get("stuck", 0), g.get("zombie", 0),
                format_mb(g.get("rss_bytes", 0))))
    if status.get("workloads"):
        print("  top workloads:")
        for w in status["workloads"][:8]:
            flags = []
            if w.get("shared"):
                flags.append("shared")
            if w.get("stuck"):
                flags.append("stuck=%d" % w["stuck"])
            if w.get("zombie"):
                flags.append("zombie=%d" % w["zombie"])
            print("    %-13s %-10s %7sMB %3d procs %s %s" % (
                w.get("kind"), w.get("harness") or "-", format_mb(w.get("rss_bytes", 0)),
                w.get("process_count", 0), ",".join(flags), truncate(w.get("title"), 50)))
    if status.get("action_count"):
        print("  actions this pass: %d" % status["action_count"])
    if status.get("warnings"):
        for warning in status["warnings"][:5]:
            print("  warning: %s" % warning)


def _print_sessions(doc):
    sessions = doc.get("sessions", [])
    print("%-11s %-22s %-11s %8s %9s %-7s %-24s %s" % (
        "HARNESS", "ID", "STATE", "RSS MB", "REPORTED", "SHARED", "WORKTREE", "TITLE"))
    for s in sessions[:40]:
        rss = "-" if s.get("rss_mb") is None else "%.0f" % s["rss_mb"]
        reported = "-" if s.get("reported_rss_mb") is None else "%.0f" % s["reported_rss_mb"]
        worktree = os.path.basename((s.get("worktree") or "").rstrip("/")) or "-"
        print("%-11s %-22s %-11s %8s %9s %-7s %-24s %s" % (
            s.get("harness"), truncate(s.get("id"), 22), truncate(s.get("state") or "-", 11),
            rss, reported, "yes" if s.get("shared_pool") else "no",
            truncate(worktree, 24), truncate(s.get("title"), 60)))


def _print_workloads(doc_or_list, limit=25):
    workloads = doc_or_list.get("workloads", []) if isinstance(doc_or_list, dict) else doc_or_list
    print("%-13s %-11s %-6s %9s %6s %5s %6s %5s %s" % (
        "KIND", "HARNESS", "SHARED", "RSS MB", "PROCS", "STUCK", "ZOMBIE", "CPU%", "TITLE"))
    for w in workloads[:limit]:
        print("%-13s %-11s %-6s %9.1f %6d %5d %6d %5.1f %s" % (
            w.get("kind"), w.get("harness") or "-", "yes" if w.get("shared") else "no",
            (w.get("rss_bytes") or 0) / 1048576.0, w.get("process_count", 0),
            w.get("stuck", 0), w.get("zombie", 0), w.get("cpu", 0.0),
            truncate(w.get("title"), 55)))


def _print_stuck(groups):
    if not groups:
        print("No stuck or zombie process groups.")
        return
    print("%-22s %-8s %6s %7s %9s %s" % ("ROOT", "PID", "STUCK", "ZOMBIE", "RSS MB", "SAMPLE"))
    for g in groups:
        print("%-22s %-8s %6d %7d %9.0f %s" % (
            g.get("root_label"), g.get("root_pid"), g.get("stuck", 0), g.get("zombie", 0),
            (g.get("rss_bytes") or 0) / 1048576.0,
            truncate((g.get("sample") or [""])[0], 60)))


def _remote_status(name=None, as_json=False, path="/v1/status"):
    if name:
        ok, data, err = fetch_remote(name, path)
        if not ok:
            if as_json:
                print(json.dumps({"ok": False, "remote": name, "error": err}, indent=2))
            else:
                print("remote %s failed: %s" % (name, err), file=sys.stderr)
            return 1
        if as_json:
            print(json.dumps(data, indent=2, sort_keys=True))
        elif path == "/v1/sessions":
            _print_workloads(data)
            print()
            _print_sessions(data)
        else:
            _print_status(data)
        return 0
    results = fetch_all(path)
    if as_json:
        print(json.dumps(results, indent=2, sort_keys=True))
    else:
        for remote, result in sorted(results.items()):
            if not result["ok"]:
                print("%-16s ERROR %s" % (remote, result["error"]))
                continue
            data = result["data"] or {}
            mem = (data.get("metrics", {}) or {}).get("memory", {})
            procs = (data.get("metrics", {}) or {}).get("processes", {})
            if path == "/v1/sessions":
                print("%-16s sessions=%d workloads=%d" % (
                    remote, len(data.get("sessions", [])), len(data.get("workloads", []))))
            else:
                print("%-16s %-9s free=%s%% swap=%.1fGB stuck=%d zombie=%d reasons=%s" % (
                    remote, data.get("level"), mem.get("free_pct"),
                    mem.get("swap_used_gb") or 0.0, procs.get("stuck", 0),
                    procs.get("zombie", 0), ",".join(data.get("reasons", []))))
    return 0 if all(r["ok"] for r in results.values()) else 2


def cmd_status(args):
    if args.remote:
        return _remote_status(args.remote, args.json, "/v1/status")
    cfg, paths = load_config()
    status, harness, _rows = collect_status(cfg, paths, execute_actions=False)
    status["sessions"] = harness["sessions"] if args.sessions else None
    if args.json:
        print(json.dumps(status, indent=2, sort_keys=True))
    else:
        _print_status(status)
    return 0


def cmd_sessions(args):
    if args.remote:
        return _remote_status(args.remote, args.json, "/v1/sessions")
    cfg, paths = load_config()
    status, harness, _rows = collect_status(cfg, paths, execute_actions=False)
    doc = {
        "schema_version": 1,
        "observed_at": status["observed_at"],
        "hostname": status["hostname"],
        "sessions": harness["sessions"],
        "workloads": harness["workloads"],
        "harnesses": harness["harnesses"],
        "warnings": harness["warnings"],
    }
    if args.json:
        print(json.dumps(doc, indent=2, sort_keys=True))
    else:
        _print_sessions(doc)
    return 0


def cmd_workloads(args):
    if args.remote:
        ok, data, err = fetch_remote(args.remote, "/v1/sessions")
        if not ok:
            print("remote %s failed: %s" % (args.remote, err), file=sys.stderr)
            return 1
    else:
        cfg, paths = load_config()
        _status, harness, _rows = collect_status(cfg, paths, execute_actions=False)
        data = {"workloads": harness["workloads"]}
    if args.json:
        print(json.dumps(data.get("workloads", []), indent=2, sort_keys=True))
    else:
        _print_workloads(data, args.limit)
    return 0


def cmd_stuck(args):
    if args.remote:
        ok, data, err = fetch_remote(args.remote, "/v1/status")
        if not ok:
            print("remote %s failed: %s" % (args.remote, err), file=sys.stderr)
            return 1
        groups = data.get("stuck_groups", [])
    else:
        cfg, paths = load_config()
        status, _harness, _rows = collect_status(cfg, paths, execute_actions=False)
        groups = status.get("stuck_groups", [])
    if args.json:
        print(json.dumps(groups, indent=2, sort_keys=True))
    else:
        _print_stuck(groups)
    return 0


def cmd_check(args):
    return run_check(dry=args.dry_run, verbose=args.verbose)


def cmd_serve(args):
    return run_server(bind=args.bind, port=args.port, verbose=args.verbose)


def cmd_token(args):
    if args.token_command == "create":
        token = create_token(args.name)
        print(token)
        print("Stored hashed token %r. Give this token to the device once; it is not shown again." % args.name,
              file=sys.stderr)
        return 0
    if args.token_command == "list":
        print(json.dumps(list_tokens(), indent=2))
        return 0
    if args.token_command == "revoke":
        existed = revoke_token(args.name)
        print("revoked %s" % args.name if existed else "token not found: %s" % args.name)
        return 0 if existed else 1
    return 1


def cmd_remote(args):
    if args.remote_command == "add":
        if args.token_stdin:
            token = sys.stdin.read().strip()
        elif args.token:
            token = args.token
        elif not sys.stdin.isatty():
            token = sys.stdin.read().strip()
        else:
            token = getpass.getpass("remote token: ")
        if not token:
            print("token required", file=sys.stderr)
            return 2
        add_remote(args.name, args.url, token)
        print("added remote %s -> %s" % (args.name, args.url))
        return 0
    if args.remote_command == "list":
        print(json.dumps({k: {"url": v.get("url"), "added_at": v.get("added_at")}
                          for k, v in load_remotes().items()}, indent=2))
        return 0
    if args.remote_command == "remove":
        existed = remove_remote(args.name)
        print("removed %s" % args.name if existed else "not found: %s" % args.name)
        return 0 if existed else 1
    if args.remote_command == "status":
        return _remote_status(args.name, args.json, "/v1/status")
    return 1


def cmd_gate(args):
    cfg, _paths = load_config()
    cmd = list(args.command or [])
    if cmd and cmd[0] == "--":
        cmd = cmd[1:]
    if not cmd:
        print("usage: memwatch gate [--max-wait N] -- <command...>", file=sys.stderr)
        return 2
    deadline = time.time() + args.max_wait
    while True:
        metrics, _rows = collect_metrics()
        level, reasons = classify(metrics, cfg)
        if level != "EMERGENCY":
            break
        if time.time() >= deadline:
            print("memwatch gate: pressure still EMERGENCY after %ss; running anyway" % args.max_wait,
                  file=sys.stderr)
            break
        print("memwatch gate: waiting (%s)..." % ", ".join(reasons), file=sys.stderr)
        time.sleep(max(1.0, args.poll))
    os.execvp(cmd[0], cmd)
    return 0


def cmd_doctor(args):
    cfg, paths = load_config()
    checks = []
    checks.append(("platform", sys.platform, "macOS/Linux supported"))
    checks.append(("python", sys.version.split()[0], sys.executable))
    for name, path in [("config", paths["config_file"]), ("status", paths["status_file"]),
                       ("sessions", paths["sessions_file"]), ("tokens", paths["tokens_file"]),
                       ("remotes", paths["remotes_file"]),
                       ("ao_cli", cfg["harnesses"]["ao_cli"]),
                       ("t3_db", os.path.expanduser("~/.t3/userdata/statev2.sqlite")),
                       ("opencode_db", os.path.expanduser("~/.local/share/opencode/opencode.db")),
                       ("codex_db", os.path.expanduser("~/.codex/state_5.sqlite"))]:
        checks.append((name, "present" if os.path.exists(path) else "missing", path))
    token_count = len(load_tokens())
    checks.append(("tokens", token_count, "%d device token(s)" % token_count))
    for svc in get_service_status():
        checks.append(("service:" + svc["label"], "loaded" if svc["loaded"] else "not-loaded", svc["detail"]))
    if args.json:
        print(json.dumps([{"check": a, "value": b, "detail": c} for a, b, c in checks], indent=2))
    else:
        for a, b, c in checks:
            print("%-22s %-12s %s" % (a, b, c))
    return 0


def cmd_install(args):
    cfg, paths = load_config()
    result = install_service(cfg, paths, with_server=args.with_server)
    print(json.dumps(result, indent=2))
    return 0


def cmd_uninstall(args):
    result = uninstall_service()
    print(json.dumps({"results": result}, indent=2))
    return 0


def cmd_config(args):
    cfg, paths = load_config()
    print(json.dumps({"config": cfg, "paths": paths}, indent=2, sort_keys=True))
    return 0


def build_parser():
    ap = argparse.ArgumentParser(prog="memwatch", description="Memory, load, stuck-process, and agent-chat watchdog")
    ap.add_argument("--version", action="version", version="memwatch %s" % __version__)
    sub = ap.add_subparsers(dest="command", required=True)

    p = sub.add_parser("status", help="show current host status (or a remote)")
    p.add_argument("remote", nargs="?", help="remote peer name (omit for local)")
    p.add_argument("--json", action="store_true")
    p.add_argument("--sessions", action="store_true", help="include session list in JSON output")
    p.set_defaults(func=cmd_status)

    p = sub.add_parser("sessions", help="show chat/session attribution")
    p.add_argument("remote", nargs="?", help="remote peer name (omit for local)")
    p.add_argument("--json", action="store_true")
    p.set_defaults(func=cmd_sessions)

    p = sub.add_parser("workloads", help="show process workloads grouped by chat/app/pool")
    p.add_argument("remote", nargs="?", help="remote peer name (omit for local)")
    p.add_argument("--json", action="store_true")
    p.add_argument("--limit", type=int, default=25)
    p.set_defaults(func=cmd_workloads)

    p = sub.add_parser("stuck", help="show stuck (U) and zombie (Z) process groups")
    p.add_argument("remote", nargs="?", help="remote peer name (omit for local)")
    p.add_argument("--json", action="store_true")
    p.set_defaults(func=cmd_stuck)

    p = sub.add_parser("check", help="run one watchdog pass (used by launchd/systemd)")
    p.add_argument("--dry-run", action="store_true")
    p.add_argument("--verbose", action="store_true")
    p.set_defaults(func=cmd_check)

    p = sub.add_parser("serve", help="run the read-only JSON API")
    p.add_argument("--bind", default=None)
    p.add_argument("--port", type=int, default=None)
    p.add_argument("--verbose", action="store_true")
    p.set_defaults(func=cmd_serve)

    p = sub.add_parser("token", help="manage remote API bearer tokens")
    tsub = p.add_subparsers(dest="token_command", required=True)
    t = tsub.add_parser("create")
    t.add_argument("name")
    t.set_defaults(func=cmd_token)
    t = tsub.add_parser("list")
    t.set_defaults(func=cmd_token)
    t = tsub.add_parser("revoke")
    t.add_argument("name")
    t.set_defaults(func=cmd_token)

    p = sub.add_parser("remote", help="manage/query remote memwatch peers")
    rsub = p.add_subparsers(dest="remote_command", required=True)
    r = rsub.add_parser("add")
    r.add_argument("name")
    r.add_argument("url")
    r.add_argument("--token", default=None)
    r.add_argument("--token-stdin", action="store_true")
    r.set_defaults(func=cmd_remote)
    r = rsub.add_parser("list")
    r.set_defaults(func=cmd_remote)
    r = rsub.add_parser("remove")
    r.add_argument("name")
    r.set_defaults(func=cmd_remote)
    r = rsub.add_parser("status")
    r.add_argument("name", nargs="?", default=None)
    r.add_argument("--json", action="store_true")
    r.set_defaults(func=cmd_remote)

    p = sub.add_parser("gate", help="wait while EMERGENCY, then run a command")
    p.add_argument("--max-wait", type=float, default=300.0)
    p.add_argument("--poll", type=float, default=10.0)
    p.add_argument("command", nargs=argparse.REMAINDER)
    p.set_defaults(func=cmd_gate)

    p = sub.add_parser("doctor", help="check local installation and harness availability")
    p.add_argument("--json", action="store_true")
    p.set_defaults(func=cmd_doctor)

    p = sub.add_parser("install", help="install launchd/systemd daemon and CLI")
    p.add_argument("--with-server", action="store_true", help="also install the read-only API service")
    p.set_defaults(func=cmd_install)

    p = sub.add_parser("uninstall", help="remove daemon services")
    p.set_defaults(func=cmd_uninstall)

    p = sub.add_parser("config", help="print effective config and paths")
    p.set_defaults(func=cmd_config)
    return ap


def main(argv=None):
    parser = build_parser()
    args = parser.parse_args(argv)
    return args.func(args)
