"""Read-only JSON HTTP API. It only serves snapshots written by `memwatch check`."""
import hmac
import json
import os
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

from .config import load_config, load_tokens, verify_token
from .util import parse_iso_age_seconds, read_json


def _is_loopback(bind):
    return bind in ("127.0.0.1", "localhost", "::1")


class MemwatchHTTPServer(ThreadingHTTPServer):
    daemon_threads = True
    allow_reuse_address = True


def make_server(bind, port, cfg, paths):
    if not load_tokens() and not _is_loopback(bind):
        raise RuntimeError(
            "Refusing non-loopback bind without tokens. Run `memwatch token create <device>` first."
        )

    class Handler(BaseHTTPRequestHandler):
        server_version = "memwatch"
        sys_version = ""

        def log_message(self, fmt, *args):
            return

        def _send(self, status, body):
            payload = json.dumps(body, sort_keys=True).encode("utf-8")
            self.send_response(status)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(payload)))
            self.send_header("Cache-Control", "no-store")
            self.end_headers()
            try:
                self.wfile.write(payload)
            except Exception:
                pass

        def _authorized(self):
            tokens = load_tokens()
            if not tokens:
                # Loopback without configured tokens is local-only convenience.
                host = self.server.server_address[0]
                return _is_loopback(host)
            header = self.headers.get("Authorization", "")
            if not header.startswith("Bearer "):
                return False
            return bool(verify_token(header[7:].strip()))

        def do_GET(self):  # noqa: N802
            path = self.path.split("?", 1)[0]
            if path == "/v1/health":
                if not self._authorized():
                    self._send(401, {"error": "unauthorized"})
                    return
                self._send(200, {"service": "memwatch", "status": "ok"})
                return
            if path not in ("/v1/status", "/v1/sessions"):
                self._send(404, {"error": "not_found"})
                return
            if not self._authorized():
                self._send(401, {"error": "unauthorized"})
                return
            file_key = "status_file" if path == "/v1/status" else "sessions_file"
            data = read_json(paths[file_key])
            if data is None:
                self._send(503, {"error": "snapshot_unavailable", "hint": "run `memwatch check` first"})
                return
            age = parse_iso_age_seconds(data.get("observed_at"))
            stale_after = int(cfg["daemon"]["stale_after_seconds"])
            data = dict(data)
            data["stale"] = bool(age is None or age > stale_after)
            data["age_seconds"] = round(age, 1) if age is not None else None
            self._send(200, data)

        def do_POST(self):  # noqa: N802
            self._send(405, {"error": "read_only_api"})

        do_PUT = do_POST
        do_PATCH = do_POST
        do_DELETE = do_POST

    return MemwatchHTTPServer((bind, int(port)), Handler)


def run_server(bind=None, port=None, verbose=False):
    cfg, paths = load_config()
    bind = bind or cfg["server"]["bind"]
    port = port or cfg["server"]["port"]
    server = make_server(bind, port, cfg, paths)
    print("memwatch API listening on http://%s:%d (read-only)" % (bind, int(port)), flush=True)
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass
    finally:
        server.server_close()
    return 0
