"""Remote peer client for the read-only memwatch API."""
import json
import urllib.error
import urllib.request

from .config import load_remotes


def fetch_json(url, token, path="/v1/status", timeout=6):
    target = url.rstrip("/") + path
    req = urllib.request.Request(target, method="GET")
    if token:
        req.add_header("Authorization", "Bearer " + token)
    req.add_header("Accept", "application/json")
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            raw = resp.read()
            return True, json.loads(raw.decode("utf-8")), None
    except urllib.error.HTTPError as exc:
        try:
            body = json.loads(exc.read().decode("utf-8"))
        except Exception:
            body = {}
        return False, body, "HTTP %s" % exc.code
    except Exception as exc:
        return False, {}, str(exc)[:180]


def remote_names():
    return sorted(load_remotes().keys())


def fetch_remote(name, path="/v1/status", timeout=6):
    remotes = load_remotes()
    if name not in remotes:
        return False, {}, "unknown remote: %s" % name
    peer = remotes[name]
    return fetch_json(peer.get("url"), peer.get("token"), path, timeout)


def fetch_all(path="/v1/status", timeout=6):
    results = {}
    for name, peer in sorted(load_remotes().items()):
        ok, data, err = fetch_json(peer.get("url"), peer.get("token"), path, timeout)
        results[name] = {"ok": ok, "error": err, "data": data if ok else None}
    return results
