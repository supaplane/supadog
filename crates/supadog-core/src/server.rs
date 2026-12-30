//! Read-only JSON HTTP API. It only serves snapshots written by `supadog check`.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::thread;

use serde_json::{Value, json};

use crate::config::{Paths, cfg_i64, load_tokens, verify_token};
use crate::util::{parse_iso_age_seconds, read_json};

pub fn is_loopback(bind: &str) -> bool {
    matches!(bind, "127.0.0.1" | "localhost" | "::1")
}

pub struct ServerConfig {
    pub bind: String,
    pub port: u16,
    pub stale_after_seconds: i64,
}

pub fn handle_request(
    method: &str,
    raw_path: &str,
    auth_header: Option<&str>,
    cfg: &Value,
    paths: &Paths,
) -> (u16, Value) {
    let path = raw_path.split('?').next().unwrap_or(raw_path);
    if method != "GET" {
        return (405, json!({"error": "read_only_api"}));
    }
    match path {
        "/v1/health" => {
            if !authorized(auth_header, paths) {
                return (401, json!({"error": "unauthorized"}));
            }
            (200, json!({"service": "supadog", "status": "ok"}))
        }
        "/v1/status" | "/v1/sessions" => {
            if !authorized(auth_header, paths) {
                return (401, json!({"error": "unauthorized"}));
            }
            let file = if path == "/v1/status" {
                &paths.status_file
            } else {
                &paths.sessions_file
            };
            match read_json(file) {
                None => (
                    503,
                    json!({"error": "snapshot_unavailable", "hint": "run `supadog check` first"}),
                ),
                Some(data) => {
                    let age = data
                        .get("observed_at")
                        .and_then(|v| v.as_str())
                        .and_then(parse_iso_age_seconds);
                    let stale_after = cfg_i64(&cfg["daemon"], &["stale_after_seconds"], 120);
                    let mut out = data;
                    out["stale"] =
                        json!(age.is_none() || age.unwrap_or(f64::MAX) > stale_after as f64);
                    out["age_seconds"] = match age {
                        Some(a) => json!((a * 10.0).round() / 10.0),
                        None => Value::Null,
                    };
                    (200, out)
                }
            }
        }
        _ => (404, json!({"error": "not_found"})),
    }
}

fn authorized(auth_header: Option<&str>, paths: &Paths) -> bool {
    let tokens = load_tokens(paths);
    if tokens.is_empty() {
        // Loopback-only convenience is enforced at bind time; see `check_bind`.
        return true;
    }
    match auth_header {
        Some(header) if header.starts_with("Bearer ") => {
            verify_token(paths, header[7..].trim()).is_some()
        }
        _ => false,
    }
}

/// Refuse a non-loopback bind without tokens. Loopback with no tokens allows local reads.
pub fn check_bind(bind: &str, paths: &Paths) -> Result<(), String> {
    if load_tokens(paths).is_empty() && !is_loopback(bind) {
        return Err(
            "Refusing non-loopback bind without tokens. Run `supadog token create <device>` first."
                .into(),
        );
    }
    Ok(())
}

pub fn run_server(bind: &str, port: u16, cfg: Value, paths: Paths) -> i32 {
    if let Err(e) = check_bind(bind, &paths) {
        eprintln!("{e}");
        return 1;
    }
    let listener = match TcpListener::bind((bind, port)) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("cannot listen on {bind}:{port}: {e}");
            return 1;
        }
    };
    println!("supadog API listening on http://{bind}:{port} (read-only)");
    for stream in listener.incoming() {
        match stream {
            Ok(stream) => {
                let cfg = cfg.clone();
                let paths = Paths {
                    home: paths.home.clone(),
                    config_dir: paths.config_dir.clone(),
                    state_dir: paths.state_dir.clone(),
                    config_file: paths.config_file.clone(),
                    tokens_file: paths.tokens_file.clone(),
                    remotes_file: paths.remotes_file.clone(),
                    status_file: paths.status_file.clone(),
                    sessions_file: paths.sessions_file.clone(),
                    log_file: paths.log_file.clone(),
                    audit_file: paths.audit_file.clone(),
                    lock_file: paths.lock_file.clone(),
                };
                thread::spawn(move || serve_conn(stream, &cfg, &paths));
            }
            Err(_) => continue,
        }
    }
    0
}

fn serve_conn(mut stream: TcpStream, cfg: &Value, paths: &Paths) {
    let mut buf = [0u8; 8192];
    let n = match stream.read(&mut buf) {
        Ok(n) => n,
        Err(_) => return,
    };
    let request = String::from_utf8_lossy(&buf[..n]);
    let mut lines = request.lines();
    let first = lines.next().unwrap_or("");
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or("GET").to_string();
    let path = parts.next().unwrap_or("/").to_string();
    let mut auth: Option<String> = None;
    for line in lines {
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.trim().eq_ignore_ascii_case("authorization")
        {
            auth = Some(value.trim().to_string());
        }
    }
    let (status, body) = handle_request(&method, &path, auth.as_deref(), cfg, paths);
    let payload = serde_json::to_string(&body).unwrap_or_else(|_| "{}".into());
    let reason = match status {
        200 => "OK",
        401 => "Unauthorized",
        404 => "Not Found",
        405 => "Method Not Allowed",
        503 => "Service Unavailable",
        _ => "Status",
    };
    let response = format!(
        "HTTP/1.1 {status} {reason}\r\nServer: supadog\r\nContent-Type: application/json\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{}",
        payload.len(),
        payload
    );
    let _ = stream.write_all(response.as_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::tempfile_dir::TempDir;
    use crate::config::{create_token, default_config, revoke_token};

    fn test_paths(dir: &TempDir) -> Paths {
        Paths {
            home: dir.path.clone(),
            config_dir: dir.path.join("config"),
            state_dir: dir.path.join("state"),
            config_file: dir.path.join("config/config.json"),
            tokens_file: dir.path.join("state/tokens.json"),
            remotes_file: dir.path.join("config/remotes.json"),
            status_file: dir.path.join("state/status.json"),
            sessions_file: dir.path.join("state/workloads.json"),
            log_file: dir.path.join("state/supadog.log"),
            audit_file: dir.path.join("state/audit.jsonl"),
            lock_file: dir.path.join("state/supadog.lock"),
        }
    }

    #[test]
    fn auth_and_read_only_routes() {
        let dir = TempDir::new();
        let paths = test_paths(&dir);
        crate::util::ensure_dir(&paths.state_dir);
        let tok = create_token(&paths, "test");
        crate::util::atomic_write_json(
            &paths.status_file,
            &json!({"observed_at": "2026-12-30T00:00:00Z", "level": "OK"}),
        );
        crate::util::atomic_write_json(
            &paths.sessions_file,
            &json!({"sessions": [], "workloads": []}),
        );
        let cfg = default_config();
        assert_eq!(
            handle_request("GET", "/v1/status", None, &cfg, &paths).0,
            401
        );
        assert_eq!(
            handle_request("GET", "/v1/status", Some("Bearer wrong"), &cfg, &paths).0,
            401
        );
        let (code, body) = handle_request(
            "GET",
            "/v1/health",
            Some(&format!("Bearer {tok}")),
            &cfg,
            &paths,
        );
        assert_eq!(code, 200);
        assert_eq!(body["status"], json!("ok"));
        let (code, body) = handle_request(
            "GET",
            "/v1/status",
            Some(&format!("Bearer {tok}")),
            &cfg,
            &paths,
        );
        assert_eq!(code, 200);
        assert!(body.get("stale").is_some());
        assert_eq!(
            handle_request(
                "POST",
                "/v1/status",
                Some(&format!("Bearer {tok}")),
                &cfg,
                &paths
            )
            .0,
            405
        );
        assert_eq!(
            handle_request("GET", "/nope", Some(&format!("Bearer {tok}")), &cfg, &paths).0,
            404
        );
        // Keep a second token in the store: an emptied store means open loopback
        // access (prototype convenience), so revoked-token 401 needs tokens present.
        let _other = create_token(&paths, "other");
        assert!(revoke_token(&paths, "test"));
        assert_eq!(
            handle_request(
                "GET",
                "/v1/health",
                Some(&format!("Bearer {tok}")),
                &cfg,
                &paths
            )
            .0,
            401
        );
        assert!(revoke_token(&paths, "other"));
        // Non-loopback bind with an empty token store is refused.
        assert!(check_bind("0.0.0.0", &paths).is_err());
        assert!(check_bind("127.0.0.1", &paths).is_ok());
    }

    #[test]
    fn missing_snapshot_is_503() {
        let dir = TempDir::new();
        let paths = test_paths(&dir);
        crate::util::ensure_dir(&paths.state_dir);
        let cfg = default_config();
        // No tokens + loopback convenience: authorised, but no snapshot yet.
        assert_eq!(
            handle_request("GET", "/v1/status", None, &cfg, &paths).0,
            503
        );
    }
}
