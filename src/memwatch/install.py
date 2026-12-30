"""Install/uninstall the memwatch daemon (launchd on macOS, systemd on Linux)."""
import os
import plistlib
import shutil
import sys

from .util import ensure_dir, run

LABEL = "io.echohello.memwatch"
SERVER_LABEL = "io.echohello.memwatch.server"
LAUNCH_AGENT_DIR = os.path.expanduser("~/Library/LaunchAgents")
SYSTEMD_DIR = os.path.expanduser("~/.config/systemd/user")


def repo_root():
    return os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))


def install_root():
    return os.path.expanduser("~/.local/share/memwatch")


def _launch_agent_path(label):
    return os.path.join(LAUNCH_AGENT_DIR, label + ".plist")


def _write_plist(path, label, args, cfg, keep_alive=False, run_at_load=True):
    ensure_dir(LAUNCH_AGENT_DIR)
    data = {
        "Label": label,
        "ProgramArguments": args,
        "RunAtLoad": bool(run_at_load),
        "Nice": 10,
        "ProcessType": "Background",
        "LowPriorityIO": True,
        "EnvironmentVariables": {
            "PATH": "/usr/bin:/bin:/usr/sbin:/sbin:/usr/local/bin:/opt/homebrew/bin"
        },
        "StandardOutPath": os.path.expanduser("~/.local/state/memwatch/launchd-%s.out.log" % label),
        "StandardErrorPath": os.path.expanduser("~/.local/state/memwatch/launchd-%s.err.log" % label),
    }
    if keep_alive:
        data["KeepAlive"] = True
    else:
        data["StartInterval"] = int(cfg["daemon"]["start_interval_seconds"])
    with open(path, "wb") as f:
        plistlib.dump(data, f)
    try:
        os.chmod(path, 0o644)
    except Exception:
        pass
    return data


def _launchctl(*args):
    return run(["launchctl"] + list(args), 15)


def _gui_domain():
    return "gui/%d" % os.getuid()


def install_service(cfg, paths, with_server=False):
    src_root = repo_root()
    dest = install_root()
    ensure_dir(dest)
    ensure_dir(paths["state_dir"])
    # Copy launcher + package into the stable install location.
    shutil.copy2(os.path.join(src_root, "memwatch"), os.path.join(dest, "memwatch"))
    shutil.copytree(os.path.join(src_root, "src", "memwatch"),
                    os.path.join(dest, "src", "memwatch"), dirs_exist_ok=True)
    for optional in ("LICENSE", "README.md"):
        p = os.path.join(src_root, optional)
        if os.path.exists(p):
            shutil.copy2(p, os.path.join(dest, optional))
    launcher = os.path.join(dest, "memwatch")
    try:
        os.chmod(launcher, 0o755)
    except Exception:
        pass
    bin_dir = os.path.expanduser("~/.local/bin")
    ensure_dir(bin_dir)
    link = os.path.join(bin_dir, "memwatch")
    try:
        if os.path.islink(link) or os.path.exists(link):
            os.remove(link)
        os.symlink(launcher, link)
    except Exception:
        pass

    python = "/usr/bin/python3" if os.path.exists("/usr/bin/python3") else sys.executable
    results = []
    if sys.platform == "darwin":
        check_args = [python, launcher, "check"]
        for label, args, keep in [(LABEL, check_args, False), (SERVER_LABEL, [python, launcher, "serve"], True)]:
            if label == SERVER_LABEL and not with_server:
                _launchctl("bootout", "%s/%s" % (_gui_domain(), label))
                try:
                    os.remove(_launch_agent_path(label))
                except FileNotFoundError:
                    pass
                continue
            path = _launch_agent_path(label)
            _write_plist(path, label, args, cfg, keep_alive=keep)
            _launchctl("bootout", "%s/%s" % (_gui_domain(), label))
            rc, out, err = _launchctl("bootstrap", _gui_domain(), path)
            results.append((label, rc, (err or out).strip()[:160]))
            _launchctl("enable", "%s/%s" % (_gui_domain(), label))
            _launchctl("kickstart", "-k", "%s/%s" % (_gui_domain(), label))
    else:
        ensure_dir(SYSTEMD_DIR)
        unit = "[Unit]\nDescription=memwatch watchdog\n\n[Service]\nType=oneshot\nExecStart=%s %s check\n" % (python, launcher)
        timer = "[Unit]\nDescription=memwatch timer\n\n[Timer]\nOnBootSec=20s\nOnUnitActiveSec=%ds\n\n[Install]\nWantedBy=timers.target\n" % int(cfg["daemon"]["start_interval_seconds"])
        with open(os.path.join(SYSTEMD_DIR, "memwatch.service"), "w") as f:
            f.write(unit)
        with open(os.path.join(SYSTEMD_DIR, "memwatch.timer"), "w") as f:
            f.write(timer)
        run(["systemctl", "--user", "daemon-reload"], 10)
        rc, out, err = run(["systemctl", "--user", "enable", "--now", "memwatch.timer"], 10)
        results.append(("memwatch.timer", rc, (err or out).strip()[:160]))
    return {"installed_at": dest, "launcher": launcher, "link": link, "results": results,
            "with_server": with_server}


def uninstall_service():
    results = []
    if sys.platform == "darwin":
        for label in (LABEL, SERVER_LABEL):
            rc, out, err = _launchctl("bootout", "%s/%s" % (_gui_domain(), label))
            path = _launch_agent_path(label)
            try:
                os.remove(path)
            except FileNotFoundError:
                pass
            results.append((label, rc))
    else:
        rc, out, err = run(["systemctl", "--user", "disable", "--now", "memwatch.timer"], 10)
        results.append(("memwatch.timer", rc))
    return results


def service_status():
    rows = []
    if sys.platform == "darwin":
        for label in (LABEL, SERVER_LABEL):
            rc, out, err = _launchctl("print", "%s/%s" % (_gui_domain(), label))
            rows.append({"label": label, "loaded": rc == 0,
                         "detail": "" if rc == 0 else (err or out).strip()[:120]})
    else:
        rc, out, err = run(["systemctl", "--user", "is-active", "memwatch.timer"], 10)
        rows.append({"label": "memwatch.timer", "loaded": rc == 0 and out.strip() == "active",
                     "detail": out.strip() or err.strip()})
    return rows
