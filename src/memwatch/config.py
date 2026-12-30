"""Configuration, token store, and remote peer store."""
import copy
import hmac
import json
import os
import secrets
import time

from .util import atomic_write_json, ensure_dir, now_iso, read_json, token_hash

DEFAULT_CONFIG = {
    "thresholds": {
        "warn_free_pct": 18.0,
        "emergency_free_pct": 8.0,
        "warn_swap_gb": 24.0,
        "emergency_swap_gb": 34.0,
        "warn_stuck": 30,
        "emergency_stuck": 80,
        "warn_zombie": 30,
        "emergency_zombie": 80,
        "warn_load_per_core": 8.0,
        "emergency_load_per_core": 24.0,
    },
    "actions": {
        "detached_host_min_age_s": 120,
        "simulator_stuck_threshold": 5,
        "idle_ao_minutes": 30,
        "idle_ao_emergency_minutes": 10,
        "max_ao_exits_per_pass": 6,
        "emergency_close_idle_apps": True,
        "hid_idle_required_s": 300,
        "max_app_cpu": 5.0,
    },
    "daemon": {
        "start_interval_seconds": 30,
        "stale_after_seconds": 120,
    },
    "server": {
        "bind": "127.0.0.1",
        "port": 8787,
    },
    "harnesses": {
        "ao_cli": "/Applications/Agent Orchestrator.app/Contents/Resources/daemon/ao",
        "ao_timeout_s": 10,
        "sqlite_timeout_s": 1.0,
        "max_sessions": 30,
        "lsof_timeout_s": 1.5,
        "max_lsof_processes": 8,
    },
    "privacy": {
        "include_command_lines": False,
        "include_pids": False,
    },
    "known_idle_apps": [
        "/Applications/Firefox.app/Contents/MacOS/firefox",
        "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        "/Applications/Home Assistant.app/Contents/MacOS/Home Assistant",
        "/Applications/Grok Bot.app/Contents/MacOS/Grok Bot",
        "/Applications/LM Studio.app/Contents/MacOS/LM Studio",
        "/Applications/Docker.app/Contents/MacOS/com.docker.backend",
        "/Applications/Docker.app/Contents/MacOS/Docker Desktop.app/Contents/MacOS/Docker Desktop",
    ],
}


def home_paths():
    home = os.path.expanduser("~")
    config_dir = os.environ.get("MEMWATCH_CONFIG_DIR", os.path.join(home, ".config", "memwatch"))
    state_dir = os.environ.get("MEMWATCH_STATE_DIR", os.path.join(home, ".local", "state", "memwatch"))
    return {
        "home": home,
        "config_dir": config_dir,
        "state_dir": state_dir,
        "config_file": os.path.join(config_dir, "config.json"),
        "tokens_file": os.path.join(state_dir, "tokens.json"),
        "remotes_file": os.path.join(config_dir, "remotes.json"),
        "status_file": os.path.join(state_dir, "status.json"),
        "sessions_file": os.path.join(state_dir, "workloads.json"),
        "log_file": os.path.join(state_dir, "memwatch.log"),
        "audit_file": os.path.join(state_dir, "audit.jsonl"),
        "lock_file": os.path.join(state_dir, "memwatch.lock"),
    }


def deep_merge(base, overrides):
    out = copy.deepcopy(base)
    if not isinstance(overrides, dict):
        return out
    for k, v in overrides.items():
        if isinstance(v, dict) and isinstance(out.get(k), dict):
            out[k] = deep_merge(out[k], v)
        else:
            out[k] = copy.deepcopy(v)
    return out


def load_config():
    paths = home_paths()
    user = read_json(paths["config_file"], {}) or {}
    return deep_merge(DEFAULT_CONFIG, user), paths


def save_config(cfg):
    paths = home_paths()
    ensure_dir(paths["config_dir"])
    atomic_write_json(paths["config_file"], cfg, mode=0o600)


def load_tokens():
    paths = home_paths()
    data = read_json(paths["tokens_file"], {}) or {}
    return data if isinstance(data, dict) else {}


def create_token(name):
    paths = home_paths()
    ensure_dir(paths["state_dir"])
    tokens = load_tokens()
    token = secrets.token_urlsafe(32)
    tokens[name] = {
        "hash": token_hash(token),
        "created_at": now_iso(),
        "last_used_at": None,
    }
    atomic_write_json(paths["tokens_file"], tokens, mode=0o600)
    return token


def revoke_token(name):
    paths = home_paths()
    tokens = load_tokens()
    existed = name in tokens
    tokens.pop(name, None)
    atomic_write_json(paths["tokens_file"], tokens, mode=0o600)
    return existed


def list_tokens():
    tokens = load_tokens()
    return [
        {"name": name, "created_at": info.get("created_at"), "last_used_at": info.get("last_used_at")}
        for name, info in sorted(tokens.items())
    ]


def verify_token(token):
    if not token:
        return None
    digest = token_hash(token)
    tokens = load_tokens()
    matched = None
    for name, info in tokens.items():
        if hmac.compare_digest(digest, info.get("hash", "")):
            matched = name
    if matched:
        # Best-effort last_used_at update; failure must not break auth.
        try:
            paths = home_paths()
            tokens[matched]["last_used_at"] = now_iso()
            atomic_write_json(paths["tokens_file"], tokens, mode=0o600)
        except Exception:
            pass
    return matched


def load_remotes():
    paths = home_paths()
    data = read_json(paths["remotes_file"], {}) or {}
    return data if isinstance(data, dict) else {}


def save_remotes(remotes):
    paths = home_paths()
    ensure_dir(paths["config_dir"])
    atomic_write_json(paths["remotes_file"], remotes, mode=0o600)


def add_remote(name, url, token):
    remotes = load_remotes()
    remotes[name] = {"url": url.rstrip("/"), "token": token, "added_at": now_iso()}
    save_remotes(remotes)


def remove_remote(name):
    remotes = load_remotes()
    existed = name in remotes
    remotes.pop(name, None)
    save_remotes(remotes)
    return existed
