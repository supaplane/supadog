//! supadog command-line interface and daemon entry point.

use std::io::Read;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use supadog_core::collector::{classify, collect_metrics};
use supadog_core::config::{
    add_remote, create_token, list_tokens, load_config, load_remotes, load_tokens, remove_remote,
    revoke_token,
};
use supadog_core::install::{install_service, service_status, uninstall_service};
use supadog_core::remote::{fetch_all, fetch_remote};
use supadog_core::server::run_server;
use supadog_core::util::{format_mb, truncate};
use supadog_core::watchdog::{collect_status, run_check};

fn fnum(v: &Value) -> f64 {
    v.as_f64().unwrap_or(0.0)
}
fn inum(v: &Value) -> i64 {
    v.as_i64().unwrap_or(0)
}

fn print_status(status: &Value) {
    let m = &status["metrics"];
    let mem = &m["memory"];
    let procs = &m["processes"];
    let load = &m["load"];
    let vm = &mem["vm"];
    println!(
        "{}  level={}  {}",
        status["hostname"].as_str().unwrap_or("?"),
        status["level"].as_str().unwrap_or("?"),
        status["observed_at"].as_str().unwrap_or("")
    );
    let reasons: Vec<&str> = status["reasons"]
        .as_array()
        .map(|a| a.iter().filter_map(|r| r.as_str()).collect())
        .unwrap_or_default();
    if !reasons.is_empty() {
        println!("  reasons: {}", reasons.join(", "));
    }
    println!(
        "  memory: free_pct={}% pressure={} total={}GB compressor={}GB",
        mem["free_pct"]
            .as_f64()
            .map(|v| v.to_string())
            .unwrap_or_else(|| "-".into()),
        mem["pressure_label"].as_str().unwrap_or("unknown"),
        mem["total_gb"],
        vm["compressor_gb"]
    );
    println!(
        "  swap: {:.1} / {:.1} GB used",
        fnum(&mem["swap_used_gb"]),
        fnum(&mem["swap_total_gb"])
    );
    println!(
        "  load: {} / {} / {} per_core={} ({} CPUs)",
        load["1"], load["5"], load["15"], load["per_core"], m["cpu_count"]
    );
    println!(
        "  processes: {} total, {} running, {} stuck, {} zombie",
        procs["total"], procs["running"], procs["stuck"], procs["zombie"]
    );
    if let Some(h) = status["harnesses"].as_object()
        && !h.is_empty()
    {
        let parts: Vec<String> = h
            .iter()
            .map(|(k, v)| format!("{k}={}", v.as_str().unwrap_or("?")))
            .collect();
        println!("  harnesses: {}", parts.join(", "));
    }
    if let Some(groups) = status["stuck_groups"].as_array()
        && !groups.is_empty()
    {
        println!("  stuck/zombie groups:");
        for g in groups.iter().take(5) {
            println!(
                "    {:<22} stuck={} zombie={} rss={}MB",
                g["root_label"].as_str().unwrap_or("?"),
                g["stuck"],
                g["zombie"],
                format_mb(g["rss_bytes"].as_f64())
            );
        }
    }
    if let Some(wls) = status["workloads"].as_array()
        && !wls.is_empty()
    {
        println!("  top workloads:");
        for w in wls.iter().take(8) {
            let mut flags = Vec::new();
            if w["shared"].as_bool() == Some(true) {
                flags.push("shared".to_string());
            }
            if inum(&w["stuck"]) > 0 {
                flags.push(format!("stuck={}", w["stuck"]));
            }
            if inum(&w["zombie"]) > 0 {
                flags.push(format!("zombie={}", w["zombie"]));
            }
            println!(
                "    {:<13} {:<10} {:>7}MB {:>3} procs {} {}",
                w["kind"].as_str().unwrap_or("?"),
                w["harness"].as_str().unwrap_or("-"),
                format_mb(w["rss_bytes"].as_f64()),
                w["process_count"],
                flags.join(","),
                truncate(w["title"].as_str().unwrap_or(""), 50)
            );
        }
    }
    if inum(&status["action_count"]) > 0 {
        println!("  actions this pass: {}", status["action_count"]);
    }
    if let Some(warnings) = status["warnings"].as_array() {
        for w in warnings.iter().take(5) {
            println!("  warning: {}", w.as_str().unwrap_or(""));
        }
    }
}

fn print_sessions(doc: &Value) {
    println!(
        "{:<11} {:<22} {:<11} {:>8} {:>9} {:<7} {:<24} TITLE",
        "HARNESS", "ID", "STATE", "RSS MB", "REPORTED", "SHARED", "WORKTREE"
    );
    if let Some(sessions) = doc["sessions"].as_array() {
        for s in sessions.iter().take(40) {
            let rss = if s["rss_mb"].is_null() {
                "-".to_string()
            } else {
                format!("{:.0}", fnum(&s["rss_mb"]))
            };
            let reported = if s["reported_rss_mb"].is_null() {
                "-".to_string()
            } else {
                format!("{:.0}", fnum(&s["reported_rss_mb"]))
            };
            let worktree = s["worktree"].as_str().unwrap_or("").trim_end_matches('/');
            let base = worktree.rsplit('/').next().unwrap_or(worktree);
            println!(
                "{:<11} {:<22} {:<11} {:>8} {:>9} {:<7} {:<24} {}",
                s["harness"].as_str().unwrap_or("?"),
                truncate(s["id"].as_str().unwrap_or(""), 22),
                truncate(s["state"].as_str().unwrap_or("-"), 11),
                rss,
                reported,
                if s["shared_pool"].as_bool() == Some(true) {
                    "yes"
                } else {
                    "no"
                },
                truncate(if base.is_empty() { "-" } else { base }, 24),
                truncate(s["title"].as_str().unwrap_or(""), 60)
            );
        }
    }
}

fn print_workloads(doc: &Value, limit: usize) {
    let empty = Vec::new();
    let workloads = doc["workloads"].as_array().unwrap_or(&empty);
    println!(
        "{:<13} {:<11} {:<6} {:>9} {:>6} {:>5} {:>6} {:>5} TITLE",
        "KIND", "HARNESS", "SHARED", "RSS MB", "PROCS", "STUCK", "ZOMBIE", "CPU%"
    );
    for w in workloads.iter().take(limit) {
        println!(
            "{:<13} {:<11} {:<6} {:>9.1} {:>6} {:>5} {:>6} {:>5.1} {}",
            w["kind"].as_str().unwrap_or("?"),
            w["harness"].as_str().unwrap_or("-"),
            if w["shared"].as_bool() == Some(true) {
                "yes"
            } else {
                "no"
            },
            fnum(&w["rss_bytes"]) / 1_048_576.0,
            w["process_count"],
            w["stuck"],
            w["zombie"],
            fnum(&w["cpu"]),
            truncate(w["title"].as_str().unwrap_or(""), 55)
        );
    }
}

fn print_stuck(groups: &[Value]) {
    if groups.is_empty() {
        println!("No stuck or zombie process groups.");
        return;
    }
    println!(
        "{:<22} {:<8} {:>6} {:>7} {:>9} SAMPLE",
        "ROOT", "PID", "STUCK", "ZOMBIE", "RSS MB"
    );
    for g in groups {
        let sample = g["sample"]
            .as_array()
            .and_then(|a| a.first())
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let pid = if g["root_pid"].is_null() {
            "-".to_string()
        } else {
            g["root_pid"].to_string()
        };
        println!(
            "{:<22} {:<8} {:>6} {:>7} {:>9.0} {}",
            g["root_label"].as_str().unwrap_or("?"),
            pid,
            g["stuck"],
            g["zombie"],
            fnum(&g["rss_bytes"]) / 1_048_576.0,
            truncate(sample, 60)
        );
    }
}

struct Args {
    rest: Vec<String>,
}
impl Args {
    fn has(&self, flag: &str) -> bool {
        self.rest.iter().any(|a| a == flag)
    }
    fn value(&self, flag: &str) -> Option<String> {
        self.rest
            .windows(2)
            .find(|w| w[0] == flag)
            .map(|w| w[1].clone())
    }
    fn positional(&self, skip_flags: &[&str]) -> Vec<String> {
        let mut out = Vec::new();
        let mut i = 0;
        while i < self.rest.len() {
            let a = &self.rest[i];
            if a == "--" {
                i += 1;
                continue;
            }
            if skip_flags.contains(&a.as_str()) {
                i += 2;
                continue;
            }
            if a.starts_with("--") {
                i += 1;
                continue;
            }
            out.push(a.clone());
            i += 1;
        }
        out
    }
}

fn remote_status(
    paths: &supadog_core::Paths,
    name: Option<&str>,
    as_json: bool,
    path: &str,
) -> i32 {
    match name {
        Some(name) => {
            let (ok, data, err) = fetch_remote(paths, name, path);
            if !ok {
                if as_json {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(
                            &json!({"ok": false, "remote": name, "error": err})
                        )
                        .unwrap()
                    );
                } else {
                    eprintln!("remote {name} failed: {}", err.unwrap_or_default());
                }
                return 1;
            }
            if as_json {
                println!("{}", serde_json::to_string_pretty(&data).unwrap());
            } else if path == "/v1/sessions" {
                print_workloads(&data, 25);
                println!();
                print_sessions(&data);
            } else {
                print_status(&data);
            }
            0
        }
        None => {
            let results = fetch_all(paths, path);
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&Value::Object(
                        results
                            .iter()
                            .map(|(n, ok, data, err)| {
                                (
                                    n.clone(),
                                    if *ok {
                                        data.clone()
                                    } else {
                                        json!({"ok": false, "error": err})
                                    },
                                )
                            })
                            .collect()
                    ))
                    .unwrap()
                );
            } else {
                for (remote, ok, data, err) in &results {
                    if !ok {
                        println!("{:<16} ERROR {}", remote, err.clone().unwrap_or_default());
                        continue;
                    }
                    if path == "/v1/sessions" {
                        println!(
                            "{:<16} sessions={} workloads={}",
                            remote,
                            data["sessions"].as_array().map(|a| a.len()).unwrap_or(0),
                            data["workloads"].as_array().map(|a| a.len()).unwrap_or(0)
                        );
                    } else {
                        let mem = &data["metrics"]["memory"];
                        let procs = &data["metrics"]["processes"];
                        let reasons: Vec<&str> = data["reasons"]
                            .as_array()
                            .map(|a| a.iter().filter_map(|r| r.as_str()).collect())
                            .unwrap_or_default();
                        println!(
                            "{:<16} {:<9} free={}% swap={:.1}GB stuck={} zombie={} reasons={}",
                            remote,
                            data["level"].as_str().unwrap_or("?"),
                            mem["free_pct"],
                            fnum(&mem["swap_used_gb"]),
                            procs["stuck"],
                            procs["zombie"],
                            reasons.join(",")
                        );
                    }
                }
            }
            if results.iter().all(|(_, ok, _, _)| *ok) {
                0
            } else {
                2
            }
        }
    }
}

fn local_status_view(with_sessions: bool) -> (Value, Value) {
    let (cfg, _paths) = load_config();
    let mut noop = |_: &str| {};
    let (mut status, harness) = collect_status(&cfg, false, true, &mut noop);
    if with_sessions {
        status["sessions"] = harness["sessions"].clone();
    } else {
        status["sessions"] = Value::Null;
    }
    (status, harness)
}

fn cmd_gate(args: &Args) -> i32 {
    let max_wait: f64 = args
        .value("--max-wait")
        .and_then(|v| v.parse().ok())
        .unwrap_or(300.0);
    let poll: f64 = args
        .value("--poll")
        .and_then(|v| v.parse().ok())
        .unwrap_or(10.0);
    let mut command: Vec<String> = args.positional(&["--max-wait", "--poll"]);
    if command.first().map(|s| s.as_str()) == Some("--") {
        command.remove(0);
    }
    // Include anything after a literal -- verbatim.
    if let Some(pos) = args.rest.iter().position(|a| a == "--") {
        let after: Vec<String> = args.rest[pos + 1..].to_vec();
        if !after.is_empty() {
            command = after;
        }
    }
    if command.is_empty() {
        eprintln!("usage: supadog gate [--max-wait N] -- <command...>");
        return 2;
    }
    let (cfg, _paths) = load_config();
    let deadline = Instant::now() + Duration::from_secs_f64(max_wait);
    loop {
        let (metrics, _rows) = collect_metrics();
        let (level, reasons) = classify(&metrics, &cfg);
        if level != "EMERGENCY" {
            break;
        }
        if Instant::now() >= deadline {
            eprintln!("supadog gate: pressure still EMERGENCY after {max_wait}s; running anyway");
            break;
        }
        eprintln!("supadog gate: waiting ({})...", reasons.join(", "));
        std::thread::sleep(Duration::from_secs_f64(poll.max(1.0)));
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let err = std::process::Command::new(&command[0])
            .args(&command[1..])
            .exec();
        eprintln!("cannot exec {}: {err}", command[0]);
        1
    }
    #[cfg(not(unix))]
    {
        match std::process::Command::new(&command[0])
            .args(&command[1..])
            .status()
        {
            Ok(s) => s.code().unwrap_or(1),
            Err(e) => {
                eprintln!("cannot run {}: {e}", command[0]);
                1
            }
        }
    }
}

fn cmd_doctor(as_json: bool) -> i32 {
    let (cfg, paths) = load_config();
    let mut checks: Vec<(String, String, String)> = Vec::new();
    checks.push((
        "platform".into(),
        std::env::consts::OS.to_string(),
        "macOS/Linux supported".into(),
    ));
    let probes: Vec<(&str, String)> = vec![
        ("config", paths.config_file.to_string_lossy().into_owned()),
        ("status", paths.status_file.to_string_lossy().into_owned()),
        (
            "sessions",
            paths.sessions_file.to_string_lossy().into_owned(),
        ),
        ("tokens", paths.tokens_file.to_string_lossy().into_owned()),
        ("remotes", paths.remotes_file.to_string_lossy().into_owned()),
        (
            "ao_cli",
            supadog_core::config::cfg_str(&cfg, &["harnesses", "ao_cli"], "").to_string(),
        ),
        (
            "t3_db",
            supadog_core::util::home_dir()
                .join(".t3/userdata/statev2.sqlite")
                .to_string_lossy()
                .into_owned(),
        ),
        (
            "opencode_db",
            supadog_core::util::home_dir()
                .join(".local/share/opencode/opencode.db")
                .to_string_lossy()
                .into_owned(),
        ),
        (
            "codex_db",
            supadog_core::util::home_dir()
                .join(".codex/state_5.sqlite")
                .to_string_lossy()
                .into_owned(),
        ),
    ];
    for (name, path) in probes {
        let present = std::path::Path::new(&path).exists();
        checks.push((
            name.into(),
            if present {
                "present".into()
            } else {
                "missing".into()
            },
            path,
        ));
    }
    let token_count = load_tokens(&paths).len();
    checks.push((
        "tokens".into(),
        token_count.to_string(),
        format!("{token_count} device token(s)"),
    ));
    for svc in service_status() {
        checks.push((
            format!("service:{}", svc["label"].as_str().unwrap_or("?")),
            if svc["loaded"].as_bool() == Some(true) {
                "loaded".into()
            } else {
                "not-loaded".into()
            },
            svc["detail"].as_str().unwrap_or("").to_string(),
        ));
    }
    if as_json {
        println!(
            "{}",
            serde_json::to_string_pretty(&Value::Array(
                checks
                    .iter()
                    .map(|(a, b, c)| json!({"check": a, "value": b, "detail": c}))
                    .collect::<Vec<_>>()
            ))
            .unwrap()
        );
    } else {
        for (a, b, c) in &checks {
            println!("{:<22} {:<12} {}", a, b, c);
        }
    }
    0
}

fn usage() -> i32 {
    println!(
        "supadog {}\n\nUsage: supadog <command> [options]\n\nCommands:\n  status [remote] [--json] [--sessions]\n  sessions [remote] [--json]\n  workloads [remote] [--json] [--limit N]\n  stuck [remote] [--json]\n  disk [--json] | disk big [folder] [--json] | disk clean <id>... [--safe] [--yes]\n  check [--dry-run] [--verbose]\n  serve [--bind ADDR] [--port N] [--verbose]\n  token create <name> | token list | token revoke <name>\n  remote add <name> <url> --token-stdin | remote list | remote remove <name> | remote status [name] [--json]\n  gate [--max-wait S] [--poll S] -- <command...>\n  doctor [--json]\n  install [--with-server] | uninstall\n  config\n  mcp\n  --version | --help",
        supadog_core::util::VERSION
    );
    0
}

/// `disk`: list what can be deleted. `disk clean <id>…`: delete it, after `--yes`.
/// `disk big [folder]`: the largest folders and files.
fn disk(args: &Args, paths: &supadog_core::Paths) -> i32 {
    use supadog_core::cleanup::{Outcome, Tier};
    use supadog_core::disk;
    let size = |mb: f64| format!("{:>9.1} GB", mb / 1024.0);
    let words = args.positional(&[]);
    let json = args.has("--json");
    let print = |v: Value| println!("{}", serde_json::to_string_pretty(&v).unwrap());
    if words.first().is_some_and(|w| w == "big") {
        let root = words
            .get(1)
            .map_or_else(supadog_core::util::home_dir, std::path::PathBuf::from);
        if !root.is_dir() {
            eprintln!("Not a folder: {}", root.display());
            return 1;
        }
        let found = disk::biggest(&root, 20);
        if json {
            print(json!(found));
            return 0;
        }
        println!("Largest folders in {}", root.display());
        found
            .folders
            .iter()
            .for_each(|s| println!("{}  {}", size(s.mb), s.path));
        println!("\nLargest files");
        found
            .files
            .iter()
            .for_each(|s| println!("{}  {}", size(s.mb), s.path));
        return 0;
    }
    let report = disk::scan(&disk::Machine::this());
    if words.first().is_none_or(|w| w != "clean") {
        if json {
            print(json!(report));
            return 0;
        }
        for i in &report.items {
            let state = match (&i.blocked, i.tier) {
                (Some(why), _) => format!("not now: {why}"),
                (None, Tier::Safe) => "safe".into(),
                (None, Tier::Optional) => "your call".into(),
            };
            println!("{}  {:<24} {} ({state})", size(i.mb), i.id, i.title);
        }
        if report.items.is_empty() {
            println!("Nothing worth deleting.");
        }
        if report.busy_worktrees > 0 {
            println!(
                "{} worktrees with build files are in use.",
                report.busy_worktrees
            );
        }
        return 0;
    }
    let ids = &words[1..];
    let picked: Vec<_> = report
        .items
        .into_iter()
        .filter(|i| ids.contains(&i.id) || args.has("--safe") && i.tier == Tier::Safe)
        .filter(|i| i.blocked.is_none())
        .collect();
    if picked.is_empty() {
        eprintln!("Nothing to delete. Pass IDs from `supadog disk`, or --safe.");
        return 1;
    }
    if !args.has("--yes") {
        for i in &picked {
            println!("{}  would delete {}", size(i.mb), i.title);
        }
        println!("Nothing was deleted. Add --yes to do it.");
        return 0;
    }
    let results = disk::clean(&picked, paths);
    for r in &results {
        println!(
            "{}  {:?}: {} {}",
            size(r.freed_mb),
            r.outcome,
            r.title,
            r.detail
        );
    }
    i32::from(results.iter().any(|r| r.outcome == Outcome::Failed))
}

fn main() -> std::process::ExitCode {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    if argv.is_empty() || argv[0] == "--help" || argv[0] == "-h" || argv[0] == "help" {
        return std::process::ExitCode::from(usage() as u8);
    }
    if argv[0] == "--version" || argv[0] == "-V" {
        println!("supadog {}", supadog_core::util::VERSION);
        return std::process::ExitCode::SUCCESS;
    }
    let command = argv[0].as_str();
    let args = Args {
        rest: argv[1..].to_vec(),
    };
    let (_cfg, paths) = load_config();
    let code: i32 = match command {
        "status" => {
            let remote = args.positional(&[]).into_iter().next();
            if remote.is_some() {
                remote_status(&paths, remote.as_deref(), args.has("--json"), "/v1/status")
            } else {
                let (status, _harness) = local_status_view(args.has("--sessions"));
                if args.has("--json") {
                    println!("{}", serde_json::to_string_pretty(&status).unwrap());
                } else {
                    print_status(&status);
                }
                0
            }
        }
        "sessions" => {
            let remote = args.positional(&[]).into_iter().next();
            if remote.is_some() {
                remote_status(
                    &paths,
                    remote.as_deref(),
                    args.has("--json"),
                    "/v1/sessions",
                )
            } else {
                let (status, harness) = local_status_view(false);
                let doc = json!({"schema_version": 1, "observed_at": status["observed_at"], "hostname": status["hostname"],
                                 "sessions": harness["sessions"], "workloads": harness["workloads"],
                                 "harnesses": harness["harnesses"], "warnings": harness["warnings"]});
                if args.has("--json") {
                    println!("{}", serde_json::to_string_pretty(&doc).unwrap());
                } else {
                    print_sessions(&doc);
                }
                0
            }
        }
        "disk" => disk(&args, &paths),
        "workloads" => {
            let remote = args.positional(&["--limit"]).into_iter().next();
            let limit: usize = args
                .value("--limit")
                .and_then(|v| v.parse().ok())
                .unwrap_or(25);
            if let Some(remote) = remote {
                let (ok, data, err) = fetch_remote(&paths, &remote, "/v1/sessions");
                if !ok {
                    eprintln!("remote {remote} failed: {}", err.unwrap_or_default());
                    1
                } else if args.has("--json") {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&data["workloads"]).unwrap()
                    );
                    0
                } else {
                    print_workloads(&data, limit);
                    0
                }
            } else {
                let (_status, harness) = local_status_view(false);
                if args.has("--json") {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&harness["workloads"]).unwrap()
                    );
                } else {
                    print_workloads(&harness, limit);
                }
                0
            }
        }
        "stuck" => {
            let remote = args.positional(&[]).into_iter().next();
            let groups: Vec<Value> = if let Some(remote) = remote {
                let (ok, data, err) = fetch_remote(&paths, &remote, "/v1/status");
                if !ok {
                    eprintln!("remote {remote} failed: {}", err.unwrap_or_default());
                    return std::process::ExitCode::from(1);
                }
                data["stuck_groups"].as_array().cloned().unwrap_or_default()
            } else {
                let (status, _harness) = local_status_view(false);
                status["stuck_groups"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default()
            };
            if args.has("--json") {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&Value::Array(groups)).unwrap()
                );
            } else {
                print_stuck(&groups);
            }
            0
        }
        "check" => run_check(args.has("--dry-run"), args.has("--verbose")),
        "serve" => {
            let (cfg, paths) = load_config();
            let bind = args.value("--bind").unwrap_or_else(|| {
                supadog_core::config::cfg_str(&cfg, &["server", "bind"], "127.0.0.1").to_string()
            });
            let port: u16 = args
                .value("--port")
                .and_then(|v| v.parse().ok())
                .unwrap_or_else(|| {
                    supadog_core::config::cfg_i64(&cfg, &["server", "port"], 8787) as u16
                });
            run_server(&bind, port, cfg, paths)
        }
        "token" => {
            let sub = args.positional(&[]).into_iter().next();
            match sub.as_deref() {
                Some("create") => {
                    let name = args.positional(&[]).get(1).cloned().unwrap_or_default();
                    if name.is_empty() {
                        eprintln!("usage: supadog token create <name>");
                        2
                    } else {
                        let token = create_token(&paths, &name);
                        println!("{token}");
                        eprintln!(
                            "Stored hashed token {name:?}. Give this token to the device once; it is not shown again."
                        );
                        0
                    }
                }
                Some("list") => {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&Value::Array(list_tokens(&paths))).unwrap()
                    );
                    0
                }
                Some("revoke") => {
                    let name = args.positional(&[]).get(1).cloned().unwrap_or_default();
                    let existed = revoke_token(&paths, &name);
                    println!(
                        "{}",
                        if existed {
                            format!("revoked {name}")
                        } else {
                            format!("token not found: {name}")
                        }
                    );
                    if existed { 0 } else { 1 }
                }
                _ => {
                    eprintln!("usage: supadog token create|list|revoke");
                    2
                }
            }
        }
        "remote" => {
            let positional = args.positional(&["--token"]);
            match positional.first().map(|s| s.as_str()) {
                Some("add") => {
                    let (name, url) = (
                        positional.get(1).cloned().unwrap_or_default(),
                        positional.get(2).cloned().unwrap_or_default(),
                    );
                    if name.is_empty() || url.is_empty() {
                        eprintln!("usage: supadog remote add <name> <url> --token-stdin");
                        2
                    } else {
                        let token = if args.has("--token-stdin") || !is_tty_stdin() {
                            let mut buf = String::new();
                            let _ = std::io::stdin().read_to_string(&mut buf);
                            buf.trim().to_string()
                        } else {
                            args.value("--token").unwrap_or_default()
                        };
                        if token.is_empty() {
                            eprintln!("token required");
                            2
                        } else {
                            add_remote(&paths, &name, &url, &token);
                            println!("added remote {name} -> {url}");
                            0
                        }
                    }
                }
                Some("list") => {
                    let remotes = load_remotes(&paths);
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&Value::Object(
                            remotes
                                .iter()
                                .map(|(k, v)| {
                                    (
                                        k.clone(),
                                        json!({"url": v["url"], "added_at": v["added_at"]}),
                                    )
                                })
                                .collect()
                        ))
                        .unwrap()
                    );
                    0
                }
                Some("remove") => {
                    let name = positional.get(1).cloned().unwrap_or_default();
                    let existed = remove_remote(&paths, &name);
                    println!(
                        "{}",
                        if existed {
                            format!("removed {name}")
                        } else {
                            format!("not found: {name}")
                        }
                    );
                    if existed { 0 } else { 1 }
                }
                Some("status") => remote_status(
                    &paths,
                    positional.get(1).map(|s| s.as_str()),
                    args.has("--json"),
                    "/v1/status",
                ),
                _ => {
                    eprintln!("usage: supadog remote add|list|remove|status");
                    2
                }
            }
        }
        "gate" => cmd_gate(&args),
        "doctor" => cmd_doctor(args.has("--json")),
        "install" => {
            let (cfg, _paths) = load_config();
            let result = install_service(&cfg, args.has("--with-server"));
            println!("{}", serde_json::to_string_pretty(&result).unwrap());
            0
        }
        "uninstall" => {
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({"results": uninstall_service()})).unwrap()
            );
            0
        }
        "config" => {
            let (cfg, paths) = load_config();
            let paths_json = json!({
                "home": paths.home.to_string_lossy(), "config_dir": paths.config_dir.to_string_lossy(),
                "state_dir": paths.state_dir.to_string_lossy(), "config_file": paths.config_file.to_string_lossy(),
                "tokens_file": paths.tokens_file.to_string_lossy(), "remotes_file": paths.remotes_file.to_string_lossy(),
                "status_file": paths.status_file.to_string_lossy(), "sessions_file": paths.sessions_file.to_string_lossy(),
                "log_file": paths.log_file.to_string_lossy(), "audit_file": paths.audit_file.to_string_lossy(),
                "lock_file": paths.lock_file.to_string_lossy(),
            });
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({"config": cfg, "paths": paths_json})).unwrap()
            );
            0
        }
        "mcp" => supadog_core::mcp::run_mcp_stdio(),
        other => {
            eprintln!("unknown command: {other}");
            usage();
            2
        }
    };
    std::process::ExitCode::from(code.clamp(0, 125) as u8)
}

fn is_tty_stdin() -> bool {
    #[cfg(unix)]
    unsafe {
        unsafe extern "C" {
            fn isatty(fd: i32) -> i32;
        }
        isatty(0) == 1
    }
    #[cfg(not(unix))]
    false
}
