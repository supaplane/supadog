"""Shared helpers: process execution, atomic JSON, time, tokens, logging."""
import datetime
import hashlib
import json
import os
import subprocess
import time


def now_iso():
    return datetime.datetime.now(datetime.timezone.utc).replace(microsecond=0).isoformat().replace("+00:00", "Z")


def parse_iso_age_seconds(value):
    if not value:
        return None
    try:
        text = value.replace("Z", "+00:00")
        dt = datetime.datetime.fromisoformat(text)
        if dt.tzinfo is None:
            dt = dt.replace(tzinfo=datetime.timezone.utc)
        return max(0.0, (datetime.datetime.now(datetime.timezone.utc) - dt).total_seconds())
    except Exception:
        return None


def parse_etime(et):
    """Convert ps etime ([[dd-]hh:]mm:ss) to seconds."""
    if not et:
        return 0
    days = 0
    if "-" in et:
        a, et = et.split("-", 1)
        try:
            days = int(a)
        except Exception:
            days = 0
    parts = et.split(":")
    try:
        nums = [int(x) for x in parts]
    except Exception:
        return 0
    seconds = 0
    for x in nums:
        seconds = seconds * 60 + x
    return days * 86400 + seconds


def run(args, timeout=10, env=None):
    """Run a command safely; return (returncode, stdout, stderr)."""
    try:
        p = subprocess.run(
            args,
            capture_output=True,
            text=True,
            timeout=timeout,
            env=env,
            errors="replace",
        )
        return p.returncode, p.stdout, p.stderr
    except Exception as exc:  # timeout, missing binary, permission
        return 1, "", str(exc)


def ensure_dir(path, mode=0o700):
    os.makedirs(path, exist_ok=True)
    try:
        os.chmod(path, mode)
    except Exception:
        pass


def atomic_write_json(path, data, mode=0o600):
    ensure_dir(os.path.dirname(path))
    tmp = "%s.tmp.%d" % (path, os.getpid())
    with open(tmp, "w") as f:
        json.dump(data, f, indent=2, sort_keys=True)
        f.write("\n")
    try:
        os.chmod(tmp, mode)
    except Exception:
        pass
    os.replace(tmp, path)


def read_json(path, default=None):
    try:
        with open(path, "r") as f:
            return json.load(f)
    except Exception:
        return default


def append_jsonl(path, data, max_bytes=4 * 1024 * 1024):
    ensure_dir(os.path.dirname(path))
    try:
        if os.path.exists(path) and os.path.getsize(path) > max_bytes:
            with open(path, "r", errors="ignore") as f:
                lines = f.readlines()[-500:]
            with open(path, "w") as f:
                f.writelines(lines)
    except Exception:
        pass
    try:
        with open(path, "a") as f:
            f.write(json.dumps(data, sort_keys=True) + "\n")
    except Exception:
        pass


def append_log(path, message, max_bytes=2 * 1024 * 1024, echo=False):
    ensure_dir(os.path.dirname(path))
    try:
        if os.path.exists(path) and os.path.getsize(path) > max_bytes:
            with open(path, "r", errors="ignore") as f:
                lines = f.readlines()[-1000:]
            with open(path, "w") as f:
                f.writelines(lines)
    except Exception:
        pass
    line = "[%s] %s" % (now_iso(), message)
    try:
        with open(path, "a") as f:
            f.write(line + "\n")
    except Exception:
        pass
    if echo:
        print(line, flush=True)


def token_hash(token):
    return hashlib.sha256(token.encode("utf-8")).hexdigest()


def format_mb(num_bytes):
    if num_bytes is None:
        return "-"
    return "%.0f" % (num_bytes / 1048576.0)


def format_gb(num_bytes):
    if num_bytes is None:
        return "-"
    return "%.2f" % (num_bytes / 1073741824.0)


def truncate(text, limit=100):
    text = " ".join((text or "").split())
    return text if len(text) <= limit else text[: limit - 1] + "…"


def json_safe_pids(value, limit=4):
    """Return a short PID preview for local debugging only."""
    return list(value or [])[:limit]
