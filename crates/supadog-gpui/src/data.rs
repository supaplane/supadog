//! Everything the window reads from disk, processes, Docker, or the network. All of it blocks, so
//! it only ever runs on the background executor.

use serde_json::{Value, json};
use supadog_core::ai::{self, AiConfig, Entry, Prompt};
use supadog_core::cleanup::{self, Candidate};
use supadog_core::collector::ProcessRow;
use supadog_core::config::{cfg_bool, cfg_str, load_remotes};
use supadog_core::disk::{self, Biggest, DiskReport, Reclaim};
use supadog_core::inspector::RuntimeInspection;
use supadog_core::processes::{Breakdown, NetRates};
use supadog_core::pulse::Pulse;
use supadog_core::util::{home_dir, parse_iso_age_seconds, read_json};
use supadog_core::{
    Paths, config, history as past, inspector, install, mcp, remote, tokens, watchdog,
};

use crate::model::{
    self, Beat, DoctorPath, DoctorService, DoctorSnapshot, MetricSample, RemotePeerSummary,
};
use crate::platform;

/// One complete reading, from this machine or another.
pub struct Snapshot {
    pub status: Value,
    pub sessions: Value,
    /// `None` when the source says nothing about what can be cleaned right now.
    pub candidates: Option<Vec<Candidate>>,
    /// The candidates come from processes running now, so they can be acted on.
    pub live: bool,
    /// The processes behind each program. `None` when the source does not say.
    pub breakdown: Option<Breakdown>,
    pub remotes: Vec<(String, String)>,
}

/// Process details from a live pass, kept to tie services to the chats that use them.
pub struct RuntimeInput {
    rows: Vec<ProcessRow>,
    workloads: Vec<Value>,
}

/// Show stored files only and change nothing. Used for screenshots and tests.
pub fn snapshot_only() -> bool {
    std::env::var_os("SUPADOG_SNAPSHOT_ONLY").is_some_and(|v| v != "0" && !v.is_empty())
}

fn read_saved(paths: &Paths) -> Option<(Value, Value)> {
    Some((
        read_json(&paths.status_file)?,
        read_json(&paths.sessions_file)?,
    ))
}

fn remote_list(paths: &Paths) -> Vec<(String, String)> {
    load_remotes(paths)
        .into_iter()
        .map(|(name, peer)| (name, peer["url"].as_str().unwrap_or("").to_string()))
        .collect()
}

/// The watchdog's last saved snapshot, if it is recent. Shown at once while a live pass runs.
/// Its `actions` are things already done, so they are never offered as cleanup.
pub fn saved() -> Option<Snapshot> {
    if snapshot_only() {
        return None;
    }
    let paths = config::home_paths();
    let (status, sessions) = read_saved(&paths)?;
    let age = status["observed_at"]
        .as_str()
        .and_then(parse_iso_age_seconds)?;
    (age <= status["stale_after_seconds"].as_f64().unwrap_or(120.0)).then(|| Snapshot {
        status,
        sessions,
        candidates: None,
        live: false,
        breakdown: None,
        remotes: remote_list(&paths),
    })
}

/// What each process sends and receives in a stored snapshot.
pub fn saved_rates() -> NetRates {
    read_json(&config::home_paths().state_dir.join("network.json"))
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default()
}

/// Live readings that belong to a stored snapshot, ending now. `pulse.json` is a list of readings,
/// oldest first.
pub fn saved_beats() -> std::collections::VecDeque<Beat> {
    let list = read_json(&config::home_paths().state_dir.join("pulse.json")).unwrap_or_default();
    let list = list.as_array().cloned().unwrap_or_default();
    let (now, count) = (platform::now(), list.len());
    let number = |v: &Value| v.as_f64().map(|n| n as f32);
    list.iter()
        .enumerate()
        .map(|(i, v)| Beat {
            at: now - (count - 1 - i) as i64 * model::LIVE_STEP,
            pulse: Pulse {
                cpu_pct: number(&v["cpu_pct"]),
                cores: v["cores"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(number)
                    .collect(),
                free_pct: number(&v["free_pct"]),
                swap_gb: number(&v["swap_gb"]),
                load: number(&v["load"]).unwrap_or(0.0),
                down: number(&v["down"]),
                up: number(&v["up"]),
                disk_free_gb: number(&v["disk_free_gb"]),
                disk_total_gb: number(&v["disk_total_gb"]),
            },
        })
        .collect()
}

/// Look at this machine now, without changing anything.
pub fn live() -> Result<(Snapshot, RuntimeInput), String> {
    let (cfg, paths) = supadog_core::load_config();
    let remotes = remote_list(&paths);
    if snapshot_only() {
        let (status, sessions) = read_saved(&paths)
            .ok_or_else(|| format!("No saved snapshot in {}", paths.state_dir.display()))?;
        let candidates = status["actions"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
            .map(|(i, a)| cleanup::candidate_from_record(a, i))
            .collect();
        return Ok((
            Snapshot {
                status,
                sessions,
                candidates: Some(candidates),
                live: false,
                breakdown: read_json(&paths.state_dir.join("processes.json"))
                    .and_then(|v| serde_json::from_value(v).ok()),
                remotes,
            },
            RuntimeInput {
                rows: Vec::new(),
                workloads: Vec::new(),
            },
        ));
    }
    let pass = watchdog::collect_pass(&cfg, false, true, &mut |_| {});
    let candidates = cleanup::scan_host(&pass.metrics, &pass.rows, &pass.level, &cfg);
    let workloads = pass.harness["workloads"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    // The watchdog does the same. Whoever looks first in a minute writes it down.
    past::record(&paths, &pass.rows, &pass.harness["workloads"]);
    let list = |key: &str| pass.harness[key].clone();
    Ok((
        Snapshot {
            sessions: json!({
                "sessions": list("sessions"),
                "workloads": list("workloads"),
                "harnesses": list("harnesses"),
                "warnings": list("warnings"),
            }),
            status: pass.status,
            candidates: Some(candidates),
            live: true,
            breakdown: Some(Breakdown::new(&pass.rows, &workloads)),
            remotes,
        },
        RuntimeInput {
            workloads,
            rows: pass.rows,
        },
    ))
}

pub fn remote_snapshot(name: &str) -> Result<Snapshot, String> {
    let paths = config::home_paths();
    let get = |path: &str| {
        let (ok, value, error) = remote::fetch_remote(&paths, name, path);
        if ok {
            Ok(value)
        } else {
            Err(format!(
                "Could not read {name}: {}",
                error.unwrap_or_default()
            ))
        }
    };
    Ok(Snapshot {
        status: get("/v1/status")?,
        sessions: get("/v1/sessions")?,
        candidates: None,
        live: false,
        breakdown: None,
        remotes: remote_list(&paths),
    })
}

pub fn runtime(input: &RuntimeInput) -> RuntimeInspection {
    let (cfg, paths) = supadog_core::load_config();
    if snapshot_only() {
        return read_json(&paths.state_dir.join("runtime.json"))
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
    }
    let include_pids = cfg_bool(&cfg["privacy"], &["include_pids"], false);
    inspector::collect_runtime_inspection(&input.rows, &input.workloads, include_pids)
}

pub fn remote_summaries() -> Vec<RemotePeerSummary> {
    let paths = config::home_paths();
    let urls: std::collections::HashMap<String, String> = remote_list(&paths).into_iter().collect();
    remote::fetch_all(&paths, "/v1/status")
        .into_iter()
        .map(|(name, ok, data, error)| RemotePeerSummary {
            url: urls.get(&name).cloned().unwrap_or_default(),
            name,
            ok: Some(ok),
            level: data["level"].as_str().map(ToOwned::to_owned),
            free_pct: data["metrics"]["memory"]["free_pct"].as_f64(),
            stuck: data["metrics"]["processes"]["stuck"].as_i64(),
            zombie: data["metrics"]["processes"]["zombie"].as_i64(),
            error,
        })
        .collect()
}

/// The end of a file, from a line start. Logs grow without limit, and the graphs need one day.
fn tail(path: &std::path::Path, bytes: u64) -> String {
    use std::io::{Read, Seek, SeekFrom};
    let read = || -> std::io::Result<String> {
        let mut file = std::fs::File::open(path)?;
        let len = file.metadata()?.len();
        file.seek(SeekFrom::Start(len.saturating_sub(bytes)))?;
        let mut buf = Vec::new();
        file.read_to_end(&mut buf)?;
        let text = String::from_utf8_lossy(&buf).into_owned();
        Ok(if len > bytes {
            text.split_once('\n')
                .map(|(_, t)| t.to_string())
                .unwrap_or_default()
        } else {
            text
        })
    };
    read().unwrap_or_default()
}

pub fn history(paths: &Paths) -> Vec<MetricSample> {
    let cores = std::thread::available_parallelism().map_or(1.0, |n| n.get() as f64);
    model::parse_log_history(&tail(&paths.log_file, 1_500_000), platform::now(), cores)
}

pub fn doctor() -> DoctorSnapshot {
    let (cfg, paths) = supadog_core::load_config();
    let services = install::service_status()
        .into_iter()
        .map(|svc| DoctorService {
            label: svc["label"].as_str().unwrap_or("?").to_string(),
            loaded: svc["loaded"].as_bool() == Some(true),
            detail: svc["detail"].as_str().unwrap_or("").to_string(),
        })
        .collect();
    let home = home_dir();
    let checks = [
        ("supadog settings", paths.config_file.clone()),
        ("Last snapshot", paths.status_file.clone()),
        (
            "Agent Orchestrator",
            cfg_str(&cfg, &["harnesses", "ao_cli"], "").into(),
        ),
        ("T3 Code", home.join(".t3/userdata/statev2.sqlite")),
        ("OpenCode", home.join(".local/share/opencode/opencode.db")),
        ("Codex", home.join(".codex/state_5.sqlite")),
        ("Claude Code", home.join(".claude/sessions")),
    ];
    DoctorSnapshot {
        services,
        paths: checks
            .into_iter()
            .map(|(name, path)| DoctorPath {
                name: name.into(),
                present: path.exists(),
                path: path.to_string_lossy().into_owned(),
            })
            .collect(),
        token_count: config::load_tokens(&paths).len(),
        audit_tail: model::parse_jsonl_tail(&tail(&paths.audit_file, 200_000), 15),
        log_tail: model::parse_log_tail(&tail(&paths.log_file, 20_000), 20),
        history: history(&paths),
    }
}

/// Clean exactly these items. Refuses in snapshot mode, whatever the caller thinks.
pub fn clean(items: &[Candidate]) -> Result<Vec<cleanup::CleanResult>, String> {
    if snapshot_only() {
        return Err("This is a saved snapshot, so nothing was changed".into());
    }
    let (cfg, paths) = supadog_core::load_config();
    cleanup::clean(items, &cfg, &paths, &platform::quit_app)
}

/// What ran in this time, as far as anybody wrote it down.
pub fn past(from: i64, to: i64) -> past::Past {
    past::between(&config::home_paths().state_dir, from, to)
}

/// Counts the tokens of coding agents. Keeps what it read, so looking again is quick.
pub struct Counter(Option<tokens::Reader>);

impl Counter {
    pub fn new() -> Self {
        let logs = tokens::Logs { home: home_dir() };
        let state = config::home_paths().state_dir;
        Self((!snapshot_only()).then(|| tokens::Reader::new(logs, &state)))
    }

    pub fn count(&mut self) -> tokens::Tokens {
        match &mut self.0 {
            Some(reader) => reader.read(),
            None => read_json(&config::home_paths().state_dir.join("tokens-used.json"))
                .and_then(|v| serde_json::from_value(v).ok())
                .unwrap_or_default(),
        }
    }
}

/// What could be deleted from this disk. Only reads.
pub fn disk() -> DiskReport {
    if snapshot_only() {
        return read_json(&config::home_paths().state_dir.join("disk.json"))
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
    }
    disk::scan(&disk::Machine::this())
}

/// The largest folders and files in the home folder. Only reads.
pub fn biggest() -> Biggest {
    if snapshot_only() {
        return read_json(&config::home_paths().state_dir.join("big.json"))
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
    }
    disk::biggest(&home_dir(), 8)
}

/// Delete exactly these. Refuses in snapshot mode, whatever the caller thinks.
pub fn free_disk(items: &[Reclaim]) -> Result<Vec<cleanup::CleanResult>, String> {
    if snapshot_only() {
        return Err("This is a saved snapshot, so nothing was deleted".into());
    }
    Ok(disk::clean(items, &config::home_paths()))
}

pub fn docker(action: &str, id: &str) -> Result<String, String> {
    if snapshot_only() {
        return Err("This is a saved snapshot, so nothing was changed".into());
    }
    inspector::docker_container_action(action, id)
}

pub fn save_ai(config: &AiConfig) -> Result<(), String> {
    if snapshot_only() {
        return Err("This is a saved snapshot, so nothing was changed".into());
    }
    ai::save_ai_config(&config::home_paths(), config)
}

pub fn ask(provider: &str, entry: &Entry, prompt: &Prompt) -> Result<String, String> {
    if snapshot_only() {
        return Err("This is a saved snapshot, so nothing was sent".into());
    }
    ai::ask(provider, entry, prompt)
}

/// Add supadog's MCP server to these tools, or remove it. Stops at the first that fails.
pub fn change_mcp(ids: &[String], add: bool) -> Result<String, String> {
    if snapshot_only() {
        return Err("This is a saved snapshot, so nothing was changed".into());
    }
    let home = home_dir();
    let mut last = String::new();
    if add {
        let binary = mcp::find_mcp_binary()?;
        for id in ids {
            last = mcp::install_mcp_target(&home, id, &binary.to_string_lossy())?;
        }
    } else {
        for id in ids {
            last = mcp::uninstall_mcp_target(&home, id)?;
        }
    }
    Ok(match ids.len() {
        0 | 1 => last,
        n => format!("Added to {n} tools. Restart the ones that are open."),
    })
}
