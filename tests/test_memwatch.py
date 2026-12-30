import copy
import json
import os
import sys
import tempfile
import threading
import unittest
import urllib.error
import urllib.request

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(ROOT, "src"))

from memwatch import actions  # noqa: E402
from memwatch.collector import (  # noqa: E402
    _parse_swap_macos,
    _parse_vm_stat,
    app_label,
    classify,
    process_maps,
    stuck_zombie_groups,
    subtree,
)
from memwatch.config import (  # noqa: E402
    DEFAULT_CONFIG,
    add_remote,
    create_token,
    home_paths,
    load_remotes,
    remove_remote,
    revoke_token,
    verify_token,
)
from memwatch.harnesses import Attribution  # noqa: E402
from memwatch.server import make_server  # noqa: E402
from memwatch.util import atomic_write_json, parse_etime, token_hash  # noqa: E402


def base_metrics():
    return {
        "memory": {"pressure_level": 1, "free_pct": 50.0, "swap_used_gb": 2.0},
        "processes": {"stuck": 0, "zombie": 0},
        "load": {"per_core": 1.0},
    }


def fake_row(pid, ppid, rss_mb=10, cpu=0.0, stat="S", cmd="cmd"):
    return {
        "pid": pid, "ppid": ppid, "cpu": cpu, "rss_bytes": rss_mb * 1048576,
        "etime": "10:00", "etime_s": 600, "stat": stat, "cmd": cmd,
        "stuck": stat.startswith("U"), "zombie": stat.startswith("Z"),
        "running": stat.startswith("R"), "stopped": stat.startswith("T"),
    }


class ParseTests(unittest.TestCase):
    def test_etime(self):
        self.assertEqual(parse_etime("01:02:03"), 3723)
        self.assertEqual(parse_etime("2-01:00:00"), 2 * 86400 + 3600)
        self.assertEqual(parse_etime(""), 0)

    def test_swap_macos(self):
        used, total, free = _parse_swap_macos("total = 9216.00M  used = 1024.00M  free = 8192.00M  (encrypted)")
        self.assertAlmostEqual(used, 1.0)
        self.assertAlmostEqual(total, 9.0)
        self.assertAlmostEqual(free, 8.0)

    def test_vm_stat(self):
        text = "Mach Virtual Memory Statistics: (page size of 16384 bytes)\nPages free: 1024.\nPages wired down: 512.\nPages occupied by compressor: 256.\n"
        out = _parse_vm_stat(text)
        self.assertEqual(out["page_size"], 16384)
        self.assertAlmostEqual(out["free_gb"], 0.016)
        self.assertAlmostEqual(out["wired_gb"], 0.008)
        self.assertAlmostEqual(out["compressor_gb"], 0.004)


class ClassifyTests(unittest.TestCase):
    def test_ok(self):
        level, reasons = classify(base_metrics(), DEFAULT_CONFIG)
        self.assertEqual(level, "OK")
        self.assertEqual(reasons, [])

    def test_pressure_levels(self):
        m = base_metrics()
        m["memory"]["pressure_level"] = 2
        self.assertEqual(classify(m, DEFAULT_CONFIG)[0], "WARN")
        m["memory"]["pressure_level"] = 4
        self.assertEqual(classify(m, DEFAULT_CONFIG)[0], "EMERGENCY")

    def test_free_and_stuck(self):
        m = base_metrics()
        m["memory"]["free_pct"] = 5
        self.assertEqual(classify(m, DEFAULT_CONFIG)[0], "EMERGENCY")
        m = base_metrics()
        m["processes"]["stuck"] = 90
        self.assertEqual(classify(m, DEFAULT_CONFIG)[0], "EMERGENCY")
        m = base_metrics()
        m["processes"]["zombie"] = 35
        self.assertEqual(classify(m, DEFAULT_CONFIG)[0], "WARN")
        m = base_metrics()
        m["load"]["per_core"] = 25
        self.assertEqual(classify(m, DEFAULT_CONFIG)[0], "EMERGENCY")


class ProcessTests(unittest.TestCase):
    def test_tree_and_stuck_groups(self):
        rows = [
            fake_row(1, 0, cmd="launchd"),
            fake_row(10, 1, stat="U", cmd="launchd_sim /iOS"),
            fake_row(11, 10, stat="Us", cmd="backboardd"),
            fake_row(12, 10, stat="Z", cmd="<defunct>"),
            fake_row(20, 1, cmd="other"),
        ]
        by, ch = process_maps(rows)
        self.assertEqual(sorted(subtree(10, ch)), [10, 11, 12])
        groups = stuck_zombie_groups(rows)
        self.assertEqual(len(groups), 1)
        self.assertEqual(groups[0]["stuck"], 2)
        self.assertEqual(groups[0]["zombie"], 1)

    def test_app_label(self):
        self.assertEqual(app_label("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome --x"), "Google Chrome")
        self.assertEqual(app_label("/usr/bin/python3 script.py"), "python3")
        self.assertEqual(app_label("launchd_sim /x"), "iOS Simulator")


class ActionTests(unittest.TestCase):
    def setUp(self):
        self.cfg = copy.deepcopy(DEFAULT_CONFIG)
        self.cfg["thresholds"]["warn_stuck"] = 10**9
        self.ident = actions._identity_map
        actions._identity_map = lambda: {
            p: ("start", "cmd") for p in (100, 101, 102, 103, 104, 105, 110, 111, 112, 113, 114, 115, 200)
        }

    def tearDown(self):
        actions._identity_map = self.ident

    def test_wedged_simulator_dry_run(self):
        rows = [fake_row(100, 1, cmd="launchd_sim /Users/x/CoreSimulator/Devices/A/data/var/run/launchd_bootstrap.plist")]
        for i in range(5):
            rows.append(fake_row(101 + i, 100, stat="U", cmd="simruntime/daemon"))
        rows.append(fake_row(110, 1, cmd="launchd_sim /Users/x/CoreSimulator/Devices/B/data/var/run/launchd_bootstrap.plist"))
        for i in range(5):
            rows.append(fake_row(111 + i, 110, stat="Z", cmd="<defunct>"))
        rows.append(fake_row(111, 110, stat="U", cmd="/data/Containers/Bundle/Application/BetterFit.app/BetterFit"))
        logs = []
        acts = actions.cleanup_stuck_simulators(rows, self.cfg, dry=True, log_fn=logs.append)
        self.assertEqual(len(acts), 1)
        self.assertEqual(acts[0]["action"], "kill_wedged_simulator")
        self.assertTrue(any("DRY-RUN" in line for line in logs))

    def test_stuck_simctl_dry_run(self):
        rows = [fake_row(200, 1, stat="UN", cmd="/Library/Developer/PrivateFrameworks/CoreSimulator.framework/Versions/A/Resources/bin/simctl delete ABC")]
        rows[0]["etime_s"] = 300
        acts = actions.cleanup_stuck_simulators(rows, self.cfg, dry=True)
        self.assertEqual(len(acts), 1)
        self.assertEqual(acts[0]["action"], "kill_stuck_simctl")


class AttributionTests(unittest.TestCase):
    def test_unique_claim_and_shared_pool(self):
        rows = [
            fake_row(1, 0, rss_mb=1, cmd="launchd"),
            fake_row(10, 1, rss_mb=100, cmd="ao-chat-host hash /x codex-pool"),
            fake_row(11, 10, rss_mb=200, cmd="codex app-server"),
            fake_row(20, 1, rss_mb=50, cmd="ao agent-process supervise --session s1 -- /x"),
            fake_row(21, 20, rss_mb=25, cmd="codex app-server"),
        ]
        attr = Attribution(rows, DEFAULT_CONFIG)
        wl1 = attr.claim(subtree(10, attr.ch), "pool", "ao", "pool", "pool", shared=True)
        self.assertEqual(wl1["rss_bytes"], 300 * 1048576)
        self.assertEqual(wl1["process_count"], 2)
        self.assertIsNone(attr.claim(subtree(10, attr.ch), "pool", "ao", "pool2", "pool2"))
        wl2 = attr.claim(subtree(20, attr.ch), "ao", "ao", "s1", "chat")
        self.assertEqual(wl2["process_count"], 2)
        self.assertEqual(wl2["rss_bytes"], 75 * 1048576)
        self.assertEqual(sum(w["rss_bytes"] for w in attr.workloads), 375 * 1048576)


class ConfigAndServerTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        os.environ["MEMWATCH_STATE_DIR"] = os.path.join(self.tmp.name, "state")
        os.environ["MEMWATCH_CONFIG_DIR"] = os.path.join(self.tmp.name, "config")

    def tearDown(self):
        self.tmp.cleanup()
        os.environ.pop("MEMWATCH_STATE_DIR", None)
        os.environ.pop("MEMWATCH_CONFIG_DIR", None)

    def test_tokens(self):
        tok = create_token("laptop")
        self.assertEqual(token_hash(tok), token_hash(tok))
        self.assertEqual(len(tok), 43)
        self.assertEqual(verify_token(tok), "laptop")
        self.assertIsNone(verify_token("wrong"))
        self.assertTrue(revoke_token("laptop"))
        self.assertIsNone(verify_token(tok))

    def test_remotes(self):
        add_remote("peer", "http://127.0.0.1:8787/", "secret")
        self.assertEqual(load_remotes()["peer"]["url"], "http://127.0.0.1:8787")
        self.assertTrue(remove_remote("peer"))
        self.assertEqual(load_remotes(), {})

    def test_read_only_api(self):
        paths = home_paths()
        os.makedirs(paths["state_dir"], exist_ok=True)
        tok = create_token("test")
        atomic_write_json(paths["status_file"], {"observed_at": "2026-12-30T00:00:00Z", "level": "OK"})
        atomic_write_json(paths["sessions_file"], {"sessions": [], "workloads": []})
        cfg = copy.deepcopy(DEFAULT_CONFIG)
        srv = make_server("127.0.0.1", 0, cfg, paths)
        port = srv.server_address[1]
        thread = threading.Thread(target=srv.serve_forever, daemon=True)
        thread.start()
        base = "http://127.0.0.1:%d" % port
        try:
            with self.assertRaises(urllib.error.HTTPError) as cm:
                urllib.request.urlopen(base + "/v1/status", timeout=2)
            self.assertEqual(cm.exception.code, 401)
            req = urllib.request.Request(base + "/v1/health", headers={"Authorization": "Bearer " + tok})
            self.assertEqual(json.loads(urllib.request.urlopen(req, timeout=2).read())["status"], "ok")
            req = urllib.request.Request(base + "/v1/status", headers={"Authorization": "Bearer " + tok})
            body = json.loads(urllib.request.urlopen(req, timeout=2).read())
            self.assertIn("stale", body)
            req = urllib.request.Request(base + "/v1/status", data=b"{}", headers={"Authorization": "Bearer " + tok})
            with self.assertRaises(urllib.error.HTTPError) as cm:
                urllib.request.urlopen(req, timeout=2)
            self.assertEqual(cm.exception.code, 405)
        finally:
            srv.shutdown()
            srv.server_close()


if __name__ == "__main__":
    unittest.main()
