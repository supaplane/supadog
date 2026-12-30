"""Agent-harness attribution: AO, T3 Code, OpenCode/OpenChamber, Claude, Codex.

Harness stores identify chats and worktrees, but shared agent servers pool memory.
We claim process trees once (never summing shared pools per chat) and only report
per-chat RSS when a unique process tree can be attributed.
"""
import datetime
import glob
import json
import os
import re
import sqlite3

from .collector import (
    app_label,
    bundle_key,
    process_maps,
    subtree,
    ancestors,
    workload_stats,
)
from .util import parse_iso_age_seconds, run, truncate


def _iso_from_epoch(value):
    if value is None:
        return None
    try:
        n = float(value)
        if n > 1e12:
            n = n / 1000.0
        return datetime.datetime.fromtimestamp(n, tz=datetime.timezone.utc).replace(microsecond=0).isoformat().replace("+00:00", "Z")
    except Exception:
        return None


def _read_sqlite(path, query, params=(), timeout=1.0):
    if not os.path.exists(path):
        return None, "missing"
    try:
        uri = "file:%s?mode=ro" % path
        conn = sqlite3.connect(uri, uri=True, timeout=timeout)
        conn.row_factory = sqlite3.Row
        try:
            rows = [dict(r) for r in conn.execute(query, params).fetchall()]
            return rows, None
        finally:
            conn.close()
    except Exception as exc:
        return None, str(exc)[:180]


def _argv0(cmd):
    parts = (cmd or "").split()
    return parts[0] if parts else ""


def _lsof_rollouts(pid, timeout=1.5):
    rc, out, _ = run(["lsof", "-p", str(pid), "-Fn"], timeout)
    if rc != 0:
        return []
    found = []
    for line in out.splitlines():
        if line.startswith("n") and "rollout-" in line and line.endswith(".jsonl"):
            found.append(line[1:])
    return found


def _lsof_cwd(pid, timeout=1.5):
    rc, out, _ = run(["lsof", "-a", "-p", str(pid), "-d", "cwd", "-Fn"], timeout)
    if rc != 0:
        return None
    for line in out.splitlines():
        if line.startswith("n"):
            return line[1:]
    return None


class Attribution:
    def __init__(self, rows, cfg, warnings=None):
        self.rows = rows
        self.cfg = cfg
        self.by, self.ch = process_maps(rows)
        self.assigned = set()
        self.workloads = []
        self.sessions = []
        self.warnings = warnings if warnings is not None else []
        self.harnesses = {}

    def _unassigned_pids(self, pids):
        return [p for p in dict.fromkeys(pids) if p in self.by and p not in self.assigned]

    def _ancestor_assigned(self, pid):
        return any(a in self.assigned for a in ancestors(pid, self.by))

    def claim(self, pids, kind, harness, session_id=None, title=None, shared=False,
              state=None, worktree=None, attribution="process-tree", extra=None):
        unique = self._unassigned_pids(pids)
        if not unique:
            return None
        self.assigned.update(unique)
        stats = workload_stats(unique, self.by)
        wl = {
            "kind": kind,
            "harness": harness,
            "id": session_id or kind,
            "title": truncate(title or session_id or kind, 120),
            "shared": bool(shared),
            "state": state,
            "worktree": worktree,
            "attribution": attribution,
            "rss_bytes": stats["rss_bytes"],
            "rss_mb": round(stats["rss_bytes"] / 1048576.0, 1),
            "cpu": stats["cpu"],
            "process_count": stats["process_count"],
            "stuck": stats["stuck"],
            "zombie": stats["zombie"],
        }
        if extra:
            wl.update(extra)
        self.workloads.append(wl)
        return wl

    def add_session(self, harness, session_id, title, state=None, worktree=None,
                    rss_bytes=None, shared_pool=True, reported_rss_bytes=None,
                    updated_at=None, extra=None):
        item = {
            "harness": harness,
            "id": session_id,
            "title": truncate(title or session_id, 120),
            "state": state,
            "worktree": worktree,
            "rss_bytes": rss_bytes,
            "rss_mb": round(rss_bytes / 1048576.0, 1) if rss_bytes is not None else None,
            "reported_rss_mb": round(reported_rss_bytes / 1048576.0, 1) if reported_rss_bytes is not None else None,
            "shared_pool": bool(shared_pool),
            "updated_at": updated_at,
        }
        if extra:
            item.update(extra)
        self.sessions.append(item)
        return item

    # ---- Agent Orchestrator ------------------------------------------------
    def collect_ao(self):
        hcfg = self.cfg["harnesses"]
        ao_cli = hcfg["ao_cli"]
        info = {}
        if os.path.exists(ao_cli):
            rc, out, err = run([ao_cli, "session", "top", "--json"], hcfg["ao_timeout_s"])
            if rc == 0:
                try:
                    for s in json.loads(out).get("data", []):
                        info[s["id"]] = s
                    self.harnesses["ao"] = "ok"
                except Exception as exc:
                    self.harnesses["ao"] = "parse-error: %s" % str(exc)[:100]
            else:
                self.harnesses["ao"] = "unavailable: %s" % (err or out)[:100]
        else:
            self.harnesses["ao"] = "missing-cli"

        roots_by_sid = {}
        patterns = [
            r"ao\s+agent-process\s+supervise\b.*--session\s+([^\s]+)",
            r"ao\s+pty-host\s+([^\s]+)",
            r"ao-chat-host\s+([^\s]+)",
        ]
        for r in self.rows:
            cmd = r["cmd"]
            for pat in patterns:
                m = re.search(pat, cmd)
                if not m:
                    continue
                sid = m.group(1)
                if sid in info:
                    roots_by_sid.setdefault(sid, set()).add(r["pid"])
                    break
        handled = set()
        for sid in sorted(roots_by_sid):
            pids = []
            for root in sorted(roots_by_sid[sid]):
                pids += subtree(root, self.ch)
            s = info.get(sid, {})
            act = s.get("activity") if isinstance(s.get("activity"), dict) else {}
            wl = self.claim(pids, "ao", "ao", sid, s.get("displayName") or sid,
                            shared=False, state=act.get("state") or s.get("status"),
                            attribution="process-tree")
            if wl:
                self.add_session("ao", sid, s.get("displayName") or sid,
                                 state=act.get("state") or s.get("status"),
                                 rss_bytes=wl["rss_bytes"], shared_pool=False,
                                 updated_at=act.get("lastActivityAt"),
                                 extra={"project": s.get("projectId"), "status": s.get("status")})
                handled.add(sid)

        # Metadata-only or idle AO sessions; reported RSS can be a shared pool.
        for sid, s in info.items():
            if sid in handled:
                continue
            act = s.get("activity") if isinstance(s.get("activity"), dict) else {}
            state = act.get("state") or s.get("status")
            if not (s.get("rssBytes") or s.get("processCount")):
                continue  # exited/metadata-only sessions with no reclaimable resources
            self.add_session(
                "ao", sid, s.get("displayName") or sid,
                state=act.get("state") or s.get("status"),
                rss_bytes=None,
                reported_rss_bytes=s.get("rssBytes"),
                shared_pool=True,
                updated_at=act.get("lastActivityAt"),
                extra={
                    "project": s.get("projectId"),
                    "status": s.get("status"),
                    "reported_process_count": s.get("processCount"),
                    "note": "AO reports pooled RSS; not summed per chat",
                },
            )

        # Leftover chat-host trees (usually shared codex/claude pools) charged once.
        pool_roots = []
        for r in self.rows:
            if "ao-chat-host" in r["cmd"] and r["pid"] not in self.assigned:
                if not self._ancestor_assigned(r["pid"]):
                    pool_roots.append(r["pid"])
        if pool_roots:
            pids = []
            for root in pool_roots:
                pids += subtree(root, self.ch)
            self.claim(pids, "pool", "ao", "ao-pool", "AO shared agent pool", shared=True,
                       attribution="shared-pool")

    # ---- T3 Code -----------------------------------------------------------
    def collect_t3(self):
        hcfg = self.cfg["harnesses"]
        db = os.path.expanduser("~/.t3/userdata/statev2.sqlite")
        rows, err = _read_sqlite(
            db,
            "SELECT thread_id, project_id, title, default_provider, provider_instance_id, "
            "updated_at, payload_json FROM orchestration_v2_projection_threads "
            "WHERE deleted_at IS NULL ORDER BY updated_at DESC LIMIT ?",
            (hcfg["max_sessions"],), hcfg["sqlite_timeout_s"],
        )
        if err and rows is None:
            self.harnesses["t3"] = "unavailable: %s" % err
            rows = []
        else:
            self.harnesses["t3"] = "ok"
        for row in rows or []:
            payload = {}
            try:
                payload = json.loads(row.get("payload_json") or "{}")
            except Exception:
                pass
            worktree = payload.get("worktreePath") or payload.get("worktree") or payload.get("cwd")
            self.add_session(
                "t3", row.get("thread_id"), row.get("title") or payload.get("title") or "T3 thread",
                state=payload.get("status") or None,
                worktree=worktree,
                rss_bytes=None, shared_pool=True,
                updated_at=row.get("updated_at"),
                extra={
                    "project": row.get("project_id"),
                    "provider": row.get("provider_instance_id") or row.get("default_provider"),
                    "note": "T3 does not expose per-thread RAM; T3 server tree is charged once",
                },
            )
        t3_roots = []
        for r in self.rows:
            if ("T3 Code (Beta).app" in r["cmd"] or "apps/server/dist/bin.mjs" in r["cmd"]
                    or "t3code-v2" in r["cmd"]):
                if not self._ancestor_assigned(r["pid"]):
                    t3_roots.append(r["pid"])
        if t3_roots:
            pids = []
            for root in t3_roots:
                pids += subtree(root, self.ch)
            self.claim(pids, "pool", "t3", "t3-pool", "T3 Code shared agent pool",
                       shared=True, attribution="shared-pool")

    # ---- OpenCode / OpenChamber -------------------------------------------
    def collect_opencode(self):
        hcfg = self.cfg["harnesses"]
        db = os.path.expanduser("~/.local/share/opencode/opencode.db")
        rows, err = _read_sqlite(
            db,
            "SELECT id, project_id, title, directory, agent, model, cost, "
            "tokens_input, tokens_output, tokens_reasoning, tokens_cache_read, "
            "time_created, time_updated, time_busy, time_idle "
            "FROM session_v2 ORDER BY time_updated DESC LIMIT ?",
            (hcfg["max_sessions"],), hcfg["sqlite_timeout_s"],
        )
        if err and rows is None:
            self.harnesses["opencode"] = "unavailable: %s" % err
            rows = []
        else:
            self.harnesses["opencode"] = "ok"
        for row in rows or []:
            busy = bool(row.get("time_busy"))
            self.add_session(
                "opencode", row.get("id"), row.get("title") or "OpenCode session",
                state="busy" if busy else "idle",
                worktree=row.get("directory"),
                rss_bytes=None, shared_pool=True,
                updated_at=_iso_from_epoch(row.get("time_updated")),
                extra={
                    "project": row.get("project_id"),
                    "agent": row.get("agent"),
                    "model": row.get("model"),
                    "cost": row.get("cost"),
                    "tokens_input": row.get("tokens_input"),
                    "tokens_output": row.get("tokens_output"),
                    "note": "OpenCode/OpenChamber share a server; RAM is pooled, token/cost usage is per chat",
                },
            )
        # OpenChamber app tree first (it owns an embedded OpenCode)
        oc_roots = [r["pid"] for r in self.rows
                    if ("OpenChamber.app/Contents/MacOS/OpenChamber" in r["cmd"]
                        or "OpenChamber Server" in r["cmd"])
                    and not self._ancestor_assigned(r["pid"])]
        if oc_roots:
            pids = []
            for root in oc_roots:
                pids += subtree(root, self.ch)
            self.claim(pids, "pool", "openchamber", "openchamber-pool",
                       "OpenChamber shared agent pool", shared=True, attribution="shared-pool")
        # Standalone OpenCode server
        op_roots = []
        for r in self.rows:
            argv0 = os.path.basename(_argv0(r["cmd"]))
            if (argv0 in ("OpenCode", "opencode", "opencode.exe")
                    or "opencode serve" in r["cmd"]):
                if not self._ancestor_assigned(r["pid"]) and r["pid"] not in self.assigned:
                    op_roots.append(r["pid"])
        if op_roots:
            pids = []
            for root in op_roots:
                pids += subtree(root, self.ch)
            self.claim(pids, "pool", "opencode", "opencode-pool",
                       "OpenCode shared agent pool", shared=True, attribution="shared-pool")

    # ---- Claude Code -------------------------------------------------------
    def collect_claude(self):
        hcfg = self.cfg["harnesses"]
        info_by_pid = {}
        for path in glob.glob(os.path.expanduser("~/.claude/sessions/*.json")):
            try:
                with open(path) as f:
                    d = json.load(f)
                if isinstance(d, dict) and d.get("pid"):
                    info_by_pid[int(d["pid"])] = d
            except Exception:
                pass
        self.harnesses["claude"] = "ok" if info_by_pid else "no-live-metadata"
        lsof_budget = [hcfg["max_lsof_processes"]]
        for r in self.rows:
            argv0 = os.path.basename(_argv0(r["cmd"]))
            if argv0 != "claude":
                continue
            if r["pid"] in self.assigned or self._ancestor_assigned(r["pid"]):
                continue
            info = info_by_pid.get(r["pid"], {})
            sid = info.get("sessionId") or ("claude-%d" % r["pid"])
            cwd = info.get("cwd")
            if not cwd and lsof_budget[0] > 0:
                lsof_budget[0] -= 1
                cwd = _lsof_cwd(r["pid"], hcfg["lsof_timeout_s"])
            title = info.get("name") or (os.path.basename(cwd.rstrip("/")) if cwd else "") or sid
            state = info.get("state") or info.get("kind") or ("busy" if r["cpu"] > 0 else "idle")
            wl = self.claim(subtree(r["pid"], self.ch), "claude", "claude", sid, title,
                            shared=False, state=state, worktree=cwd, attribution="process-tree")
            if wl:
                self.add_session("claude", sid, title, state=state, worktree=cwd,
                                 rss_bytes=wl["rss_bytes"], shared_pool=False,
                                 updated_at=None,
                                 extra={"busy": info.get("busy"), "note": "process tree is per Claude session"})

    # ---- Codex -------------------------------------------------------------
    def collect_codex(self):
        hcfg = self.cfg["harnesses"]
        db = os.path.expanduser("~/.codex/state_5.sqlite")
        rows, err = _read_sqlite(
            db,
            "SELECT id, title, cwd, rollout_path, updated_at, model, tokens_used, archived "
            "FROM threads WHERE archived = 0 ORDER BY updated_at DESC LIMIT ?",
            (hcfg["max_sessions"],), hcfg["sqlite_timeout_s"],
        )
        if err and rows is None:
            self.harnesses["codex"] = "unavailable: %s" % err
            rows = []
        else:
            self.harnesses["codex"] = "ok"
        by_rollout = {}
        for row in rows or []:
            rp = row.get("rollout_path")
            if rp:
                by_rollout[rp] = row
            self.add_session(
                "codex", row.get("id"), row.get("title") or "Codex thread",
                state=None, worktree=row.get("cwd"),
                rss_bytes=None, shared_pool=True,
                updated_at=_iso_from_epoch(row.get("updated_at")),
                extra={
                    "model": row.get("model"),
                    "tokens_used": row.get("tokens_used"),
                    "note": "Codex app-server can host multiple threads; RAM attributed only when a standalone tree is unambiguous",
                },
            )
        lsof_budget = [hcfg["max_lsof_processes"]]
        for r in self.rows:
            argv0 = os.path.basename(_argv0(r["cmd"]))
            if argv0 != "codex":
                continue
            if r["pid"] in self.assigned or self._ancestor_assigned(r["pid"]):
                continue
            rollouts = []
            if lsof_budget[0] > 0:
                lsof_budget[0] -= 1
                rollouts = _lsof_rollouts(r["pid"], hcfg["lsof_timeout_s"])
            matched = [by_rollout[p] for p in rollouts if p in by_rollout]
            if len(matched) == 1:
                row = matched[0]
                sid = row.get("id")
                title = row.get("title") or "Codex thread"
                wl = self.claim(subtree(r["pid"], self.ch), "codex", "codex", sid, title,
                                shared=False, state="busy" if r["cpu"] > 0 else "idle",
                                worktree=row.get("cwd"), attribution="process-tree")
                if wl:
                    self.add_session("codex", sid, title, worktree=row.get("cwd"),
                                     rss_bytes=wl["rss_bytes"], shared_pool=False,
                                     updated_at=_iso_from_epoch(row.get("updated_at")),
                                     extra={"note": "matched by open rollout transcript"})
            else:
                self.claim(subtree(r["pid"], self.ch), "pool", "codex",
                           "codex-pool-%d" % r["pid"], "Codex shared pool",
                           shared=True, attribution="shared-pool")
        # Any remaining codex processes under an unclaimed parent are pooled once.
        remaining = []
        for r in self.rows:
            if os.path.basename(_argv0(r["cmd"])) == "codex" and r["pid"] not in self.assigned:
                if not self._ancestor_assigned(r["pid"]):
                    remaining.append(r["pid"])
        if remaining:
            pids = []
            for root in remaining:
                pids += subtree(root, self.ch)
            self.claim(pids, "pool", "codex", "codex-pool", "Codex shared pool",
                       shared=True, attribution="shared-pool")

    # ---- Generic apps and final rollup ------------------------------------
    def collect_apps(self):
        groups = {}
        for r in self.rows:
            if r["pid"] in self.assigned:
                continue
            key = bundle_key(r["cmd"]) or app_label(r["cmd"])
            groups.setdefault(key, []).append(r["pid"])
        for key, pids in sorted(groups.items(), key=lambda kv: -sum(self.by.get(p, {}).get("rss_bytes", 0) for p in kv[1])):
            extra = {}
            if key.startswith("/"):
                extra["bundle"] = key
            self.claim(pids, "app", None, key, app_label(key) if key.startswith("/") else key,
                       shared=True, attribution="app-rollup", extra=extra)


def collect_harnesses(rows, cfg):
    attr = Attribution(rows, cfg)
    for method in (attr.collect_ao, attr.collect_t3, attr.collect_opencode,
                   attr.collect_claude, attr.collect_codex, attr.collect_apps):
        try:
            method()
        except Exception as exc:
            attr.warnings.append("%s: %s" % (method.__name__, str(exc)[:180]))
    attr.workloads.sort(key=lambda w: -w["rss_bytes"])
    attr.sessions.sort(key=lambda s: (-(s.get("rss_bytes") or 0), -(s.get("reported_rss_bytes") or 0)))
    return {
        "sessions": attr.sessions,
        "workloads": attr.workloads,
        "harnesses": attr.harnesses,
        "warnings": attr.warnings,
    }
