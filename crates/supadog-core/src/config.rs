//! Configuration, token store, and remote peer store.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde_json::{Map, Value, json};

use crate::util::{
    atomic_write_json, constant_time_eq, ensure_dir, home_dir, new_token, now_iso, read_json,
    token_hash, try_atomic_write_json,
};

#[derive(Clone, Debug)]
pub struct Paths {
    pub home: PathBuf,
    pub config_dir: PathBuf,
    pub state_dir: PathBuf,
    pub config_file: PathBuf,
    pub tokens_file: PathBuf,
    pub remotes_file: PathBuf,
    pub status_file: PathBuf,
    pub sessions_file: PathBuf,
    pub log_file: PathBuf,
    pub audit_file: PathBuf,
    pub lock_file: PathBuf,
}

impl Paths {
    pub fn ai_config_file(&self) -> PathBuf {
        self.config_dir.join("ai.json")
    }
}

/// All paths under one directory: `config/` and `state/`.
pub fn paths_in(root: &std::path::Path) -> Paths {
    paths_for(root.to_path_buf(), root.join("config"), root.join("state"))
}

pub fn home_paths() -> Paths {
    let home = home_dir();
    let config_dir = std::env::var_os("SUPADOG_CONFIG_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".config").join("supadog"));
    let state_dir = std::env::var_os("SUPADOG_STATE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".local").join("state").join("supadog"));
    paths_for(home, config_dir, state_dir)
}

fn paths_for(home: PathBuf, config_dir: PathBuf, state_dir: PathBuf) -> Paths {
    Paths {
        config_file: config_dir.join("config.json"),
        tokens_file: state_dir.join("tokens.json"),
        remotes_file: config_dir.join("remotes.json"),
        status_file: state_dir.join("status.json"),
        sessions_file: state_dir.join("workloads.json"),
        log_file: state_dir.join("supadog.log"),
        audit_file: state_dir.join("audit.jsonl"),
        lock_file: state_dir.join("supadog.lock"),
        home,
        config_dir,
        state_dir,
    }
}

pub fn default_config() -> Value {
    json!({
        "thresholds": {
            "warn_free_pct": 18.0, "emergency_free_pct": 8.0,
            "warn_swap_gb": 24.0, "emergency_swap_gb": 34.0,
            "warn_stuck": 30, "emergency_stuck": 80,
            "warn_zombie": 30, "emergency_zombie": 80,
            "warn_load_per_core": 8.0, "emergency_load_per_core": 24.0
        },
        "actions": {
            "detached_host_min_age_s": 120, "simulator_stuck_threshold": 5,
            "idle_ao_minutes": 30, "idle_ao_emergency_minutes": 10,
            "max_ao_exits_per_pass": 6, "emergency_close_idle_apps": true,
            "hid_idle_required_s": 300, "max_app_cpu": 5.0
        },
        "daemon": { "start_interval_seconds": 30, "stale_after_seconds": 120 },
        "server": { "bind": "127.0.0.1", "port": 8787 },
        "harnesses": {
            "ao_cli": "/Applications/Agent Orchestrator.app/Contents/Resources/daemon/ao",
            "ao_timeout_s": 10, "sqlite_timeout_s": 1.0, "max_sessions": 30,
            "lsof_timeout_s": 1.5, "max_lsof_processes": 8
        },
        "privacy": { "include_command_lines": false, "include_pids": false },
        "ui": { "onboarding_completed": false, "sounds": true, "menu_bar": "icon", "appearance": "system" },
        "known_idle_apps": [
            "/Applications/Firefox.app/Contents/MacOS/firefox",
            "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
            "/Applications/Home Assistant.app/Contents/MacOS/Home Assistant",
            "/Applications/Grok Bot.app/Contents/MacOS/Grok Bot",
            "/Applications/LM Studio.app/Contents/MacOS/LM Studio",
            "/Applications/Docker.app/Contents/MacOS/com.docker.backend",
            "/Applications/Docker.app/Contents/MacOS/Docker Desktop.app/Contents/MacOS/Docker Desktop"
        ]
    })
}

pub fn deep_merge(base: &Value, overrides: &Value) -> Value {
    let mut out = base.clone();
    if let (Value::Object(o), Value::Object(u)) = (&mut out, overrides) {
        for (k, v) in u {
            match o.get(k) {
                Some(existing) if existing.is_object() && v.is_object() => {
                    let merged = deep_merge(existing, v);
                    o.insert(k.clone(), merged);
                }
                _ => {
                    o.insert(k.clone(), v.clone());
                }
            }
        }
    }
    out
}

pub fn load_config() -> (Value, Paths) {
    let paths = home_paths();
    let user = read_json(&paths.config_file).unwrap_or_else(|| json!({}));
    (deep_merge(&default_config(), &user), paths)
}

pub fn load_config_from(paths: &Paths) -> Value {
    let user = read_json(&paths.config_file).unwrap_or_else(|| json!({}));
    deep_merge(&default_config(), &user)
}

/// Merge `patch` into the user's on-disk `config.json` and save atomically (0600).
///
/// A config file that exists but cannot be parsed is left untouched, so a typo in a hand-edited
/// file never costs the user their settings.
pub fn update_user_config(paths: &Paths, patch: &Value) -> Result<Value, String> {
    let existing = if paths.config_file.exists() {
        read_json(&paths.config_file).ok_or_else(|| {
            format!(
                "{} is not valid JSON, so it was not changed",
                paths.config_file.display()
            )
        })?
    } else {
        json!({})
    };
    let merged_user = deep_merge(&existing, patch);
    ensure_dir(&paths.config_dir);
    try_atomic_write_json(&paths.config_file, &merged_user)
        .map_err(|e| format!("Could not save {}: {e}", paths.config_file.display()))?;
    Ok(deep_merge(&default_config(), &merged_user))
}

pub fn cfg_f64(cfg: &Value, path: &[&str], default: f64) -> f64 {
    let mut cur = cfg;
    for key in path {
        cur = &cur[key];
    }
    cur.as_f64().unwrap_or(default)
}
pub fn cfg_i64(cfg: &Value, path: &[&str], default: i64) -> i64 {
    let mut cur = cfg;
    for key in path {
        cur = &cur[key];
    }
    cur.as_i64()
        .or_else(|| cur.as_f64().map(|f| f as i64))
        .unwrap_or(default)
}
pub fn cfg_bool(cfg: &Value, path: &[&str], default: bool) -> bool {
    let mut cur = cfg;
    for key in path {
        cur = &cur[key];
    }
    cur.as_bool().unwrap_or(default)
}
pub fn cfg_str<'a>(cfg: &'a Value, path: &[&str], default: &'a str) -> &'a str {
    let mut cur = cfg;
    for key in path {
        cur = &cur[key];
    }
    cur.as_str().unwrap_or(default)
}

// ---- tokens ---------------------------------------------------------------

pub fn load_tokens(paths: &Paths) -> Map<String, Value> {
    match read_json(&paths.tokens_file) {
        Some(Value::Object(m)) => m,
        _ => Map::new(),
    }
}

pub fn create_token(paths: &Paths, name: &str) -> String {
    ensure_dir(&paths.state_dir);
    let mut tokens = load_tokens(paths);
    let token = new_token();
    tokens.insert(
        name.to_string(),
        json!({
            "hash": token_hash(&token), "created_at": now_iso(), "last_used_at": null
        }),
    );
    atomic_write_json(&paths.tokens_file, &Value::Object(tokens));
    token
}

pub fn revoke_token(paths: &Paths, name: &str) -> bool {
    let mut tokens = load_tokens(paths);
    let existed = tokens.remove(name).is_some();
    atomic_write_json(&paths.tokens_file, &Value::Object(tokens));
    existed
}

pub fn list_tokens(paths: &Paths) -> Vec<Value> {
    load_tokens(paths)
        .iter()
        .map(|(name, info)| {
            json!({
                "name": name,
                "created_at": info.get("created_at").cloned().unwrap_or(Value::Null),
                "last_used_at": info.get("last_used_at").cloned().unwrap_or(Value::Null),
            })
        })
        .collect()
}

pub fn verify_token(paths: &Paths, token: &str) -> Option<String> {
    if token.is_empty() {
        return None;
    }
    let digest = token_hash(token);
    let mut tokens = load_tokens(paths);
    let mut matched = None;
    for (name, info) in tokens.iter() {
        let stored = info.get("hash").and_then(|v| v.as_str()).unwrap_or("");
        if constant_time_eq(&digest, stored) {
            matched = Some(name.clone());
        }
    }
    if let Some(name) = &matched {
        // Best-effort last_used_at update; failure must not break auth.
        if let Some(entry) = tokens.get_mut(name) {
            *entry = json!({
                "hash": entry.get("hash").cloned().unwrap_or(Value::Null),
                "created_at": entry.get("created_at").cloned().unwrap_or(Value::Null),
                "last_used_at": now_iso(),
            });
            atomic_write_json(&paths.tokens_file, &Value::Object(tokens));
        }
    }
    matched
}

// ---- remotes --------------------------------------------------------------

pub fn load_remotes(paths: &Paths) -> BTreeMap<String, Value> {
    match read_json(&paths.remotes_file) {
        Some(Value::Object(m)) => m.into_iter().collect(),
        _ => BTreeMap::new(),
    }
}

pub fn save_remotes(paths: &Paths, remotes: &BTreeMap<String, Value>) {
    ensure_dir(&paths.config_dir);
    atomic_write_json(
        &paths.remotes_file,
        &Value::Object(
            remotes
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
        ),
    );
}

pub fn add_remote(paths: &Paths, name: &str, url: &str, token: &str) {
    let mut remotes = load_remotes(paths);
    remotes.insert(
        name.to_string(),
        json!({
            "url": url.trim_end_matches('/'), "token": token, "added_at": now_iso()
        }),
    );
    save_remotes(paths, &remotes);
}

pub fn remove_remote(paths: &Paths, name: &str) -> bool {
    let mut remotes = load_remotes(paths);
    let existed = remotes.remove(name).is_some();
    save_remotes(paths, &remotes);
    existed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_paths() -> (tempfile_dir::TempDir, Paths) {
        let dir = tempfile_dir::TempDir::new();
        let paths = paths_in(&dir.path);
        (dir, paths)
    }

    #[test]
    fn deep_merge_keeps_siblings() {
        let merged = deep_merge(&default_config(), &json!({"thresholds": {"warn_stuck": 3}}));
        assert_eq!(cfg_i64(&merged, &["thresholds", "warn_stuck"], 0), 3);
        assert_eq!(cfg_i64(&merged, &["thresholds", "emergency_stuck"], 0), 80);
    }

    #[test]
    fn tokens_create_verify_revoke() {
        let (_dir, paths) = temp_paths();
        let tok = create_token(&paths, "laptop");
        assert_eq!(tok.len(), 43);
        assert_eq!(token_hash(&tok).len(), 64);
        assert_eq!(verify_token(&paths, &tok).as_deref(), Some("laptop"));
        assert_eq!(verify_token(&paths, "wrong"), None);
        assert!(revoke_token(&paths, "laptop"));
        assert_eq!(verify_token(&paths, &tok), None);
    }

    #[test]
    fn saving_settings_reports_problems_and_keeps_broken_files() {
        let (_dir, paths) = temp_paths();
        let merged = update_user_config(&paths, &json!({"thresholds": {"warn_stuck": 7}})).unwrap();
        assert_eq!(cfg_i64(&merged, &["thresholds", "warn_stuck"], 0), 7);
        std::fs::write(&paths.config_file, "{ not json").unwrap();
        assert!(update_user_config(&paths, &json!({"a": 1})).is_err());
        assert_eq!(
            std::fs::read_to_string(&paths.config_file).unwrap(),
            "{ not json"
        );
    }

    #[test]
    fn remotes_strip_trailing_slash() {
        let (_dir, paths) = temp_paths();
        add_remote(&paths, "peer", "http://127.0.0.1:8787/", "secret");
        assert_eq!(
            load_remotes(&paths)["peer"]["url"],
            json!("http://127.0.0.1:8787")
        );
        assert!(remove_remote(&paths, "peer"));
        assert!(load_remotes(&paths).is_empty());
    }
}

/// Minimal temp-dir helper for tests (avoids an extra dev-dependency).
pub mod tempfile_dir {
    use std::path::PathBuf;
    pub struct TempDir {
        pub path: PathBuf,
    }
    impl TempDir {
        pub fn new() -> Self {
            use std::sync::atomic::{AtomicU64, Ordering};
            static COUNTER: AtomicU64 = AtomicU64::new(0);
            let n = COUNTER.fetch_add(1, Ordering::SeqCst);
            let path =
                std::env::temp_dir().join(format!("supadog-test-{}-{n}", std::process::id()));
            std::fs::create_dir_all(&path).unwrap();
            TempDir { path }
        }
    }

    impl Default for TempDir {
        fn default() -> Self {
            Self::new()
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }
}
