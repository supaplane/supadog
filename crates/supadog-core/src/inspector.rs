//! Runtime inspector for Docker containers, local databases, AI runtimes, and dev servers.
//! Runs off the UI thread; never crashes a pass if Docker or `lsof` is unavailable.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::actions::Target;
use crate::collector::{ProcessRow, app_label, process_maps, subtree};
use crate::util::{CmdOut, find_tool, run, run_owned, truncate};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DockerContainer {
    pub id: String,
    pub name: String,
    pub image: String,
    pub state: String,
    pub status: String,
    pub ports: String,
    pub cpu_pct: String,
    pub mem_usage: String,
    pub mem_pct: String,
    /// Chats and programs with an open connection to one of the published ports.
    #[serde(default)]
    pub used_by: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ServiceProcess {
    pub name: String,
    pub category: String,
    pub pid: Option<i32>,
    pub rss_mb: f64,
    pub cpu: f64,
    pub etime: String,
    pub stat: String,
    pub ports: Vec<u16>,
    /// Processes in this service's tree, itself included.
    #[serde(default)]
    pub processes: usize,
    /// The chat that started it, when there is one.
    #[serde(default)]
    pub owner: Option<String>,
    /// Chats and programs with an open connection to it.
    #[serde(default)]
    pub used_by: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RuntimeInspection {
    pub docker_available: bool,
    pub docker_status: String,
    pub containers: Vec<DockerContainer>,
    pub services: Vec<ServiceProcess>,
}

/// Classify a process command into `(display_name, category)` when it is a database, local AI
/// model runtime, container engine, or dev server.
///
/// Matches whole program names, not substrings: a project folder called `invite` is not Vite.
pub fn classify_service_process(cmd: &str) -> Option<(&'static str, &'static str)> {
    let names: Vec<String> = cmd
        .split_whitespace()
        .take(6)
        .map(|word| {
            let base = word.rsplit('/').next().unwrap_or(word);
            base.trim_end_matches(".mjs")
                .trim_end_matches(".cjs")
                .trim_end_matches(".js")
                .to_ascii_lowercase()
        })
        .collect();
    let bin = names.first().map(String::as_str).unwrap_or("");
    let has = |name: &str| names.iter().any(|n| n == name);
    let database = match bin {
        "postgres" | "postgresql" | "postgres:" => Some("PostgreSQL"),
        "mysqld" | "mariadbd" => Some("MySQL / MariaDB"),
        "redis-server" | "valkey-server" => Some("Redis / Valkey"),
        "mongod" => Some("MongoDB"),
        "surreal" => Some("SurrealDB"),
        "qdrant" => Some("Qdrant"),
        "meilisearch" => Some("Meilisearch"),
        "nats-server" => Some("NATS"),
        "duckdb" => Some("DuckDB"),
        "sqlite3" => Some("SQLite"),
        b if b.starts_with("clickhouse") => Some("ClickHouse"),
        _ => None,
    };
    if let Some(name) = database {
        return Some((name, "Database"));
    }
    if bin == "ollama" || cmd.contains("/Ollama.app/") {
        return Some(("Ollama", "AI runtime"));
    }
    if cmd.contains("/LM Studio.app/") {
        return Some(("LM Studio", "AI runtime"));
    }
    if bin == "llama-server" || bin == "mlx_lm.server" {
        return Some(("Local LLM server", "AI runtime"));
    }
    if bin == "com.docker.backend" || cmd.contains("/Docker.app/") || bin == "dockerd" {
        return Some(("Docker", CONTAINER_ENGINE));
    }
    if cmd.contains("/OrbStack.app/") {
        return Some(("OrbStack", CONTAINER_ENGINE));
    }
    if bin == "colima" || bin == "limactl" {
        return Some(("Colima", CONTAINER_ENGINE));
    }
    if bin == "next-server" || (has("next") && has("dev")) {
        return Some(("Next.js", "Dev server"));
    }
    if matches!(bin, "node" | "bun" | "deno" | "vite") && has("vite") {
        return Some(("Vite", "Dev server"));
    }
    if bin == "workerd" || (has("wrangler") && has("dev")) {
        return Some(("Wrangler", "Dev server"));
    }
    if has("uvicorn") || has("gunicorn") {
        return Some(("Python web server", "Dev server"));
    }
    if bin == "puma" || bin == "puma:" || (has("rails") && (has("server") || has("s"))) {
        return Some(("Rails", "Dev server"));
    }
    None
}

/// Root processes of each detected service. Workers of the same service belong to their parent.
fn service_roots(rows: &[ProcessRow]) -> Vec<(&ProcessRow, &'static str, &'static str)> {
    let classes: HashMap<i32, (&'static str, &'static str)> = rows
        .iter()
        .filter_map(|r| classify_service_process(&r.cmd).map(|c| (r.pid, c)))
        .collect();
    rows.iter()
        .filter_map(|r| {
            let class = classes.get(&r.pid)?;
            let nested = classes.get(&r.ppid).is_some_and(|p| p.0 == class.0);
            (!nested).then_some((r, class.0, class.1))
        })
        .collect()
}

/// Dev servers that have done nothing noticeable and have been up for at least half an hour.
/// Databases are left out on purpose: stopping one is the user's call in its own tool.
pub fn idle_dev_servers(rows: &[ProcessRow]) -> Vec<(Target, String)> {
    let (by, children) = process_maps(rows);
    service_roots(rows)
        .into_iter()
        .filter(|(r, _, category)| *category == "Dev server" && r.etime_s >= 1800)
        .filter_map(|(r, name, _)| {
            let pids = subtree(r.pid, &children);
            let busiest = pids
                .iter()
                .filter_map(|p| by.get(p))
                .map(|p| p.cpu)
                .fold(0.0f64, f64::max);
            if busiest >= 1.0 {
                return None;
            }
            let hours = r.etime_s as f64 / 3600.0;
            let up = if hours < 1.5 {
                format!("{} min", r.etime_s / 60)
            } else if hours < 48.0 {
                format!("{hours:.0} h")
            } else {
                format!("{:.0} days", hours / 24.0)
            };
            let target = Target {
                action: "stop_dev_server",
                root: r.pid,
                pids,
                reason: format!("{name} dev server idle, up {up}"),
                app: Some(format!("{name} dev server")),
                stuck: 0,
                zombie: 0,
            };
            Some((target, format!("Idle, up {up}")))
        })
        .collect()
}

/// Parse newline-delimited JSON produced by `docker ps -a --format '{{json .}}'`.
pub fn parse_docker_ps_json(stdout: &str) -> Vec<DockerContainer> {
    let mut out = Vec::new();
    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        let id = v["ID"].as_str().unwrap_or("").to_string();
        if id.is_empty() {
            continue;
        }
        out.push(DockerContainer {
            id,
            name: v["Names"].as_str().unwrap_or("—").to_string(),
            image: v["Image"].as_str().unwrap_or("—").to_string(),
            state: v["State"].as_str().unwrap_or("unknown").to_string(),
            status: v["Status"].as_str().unwrap_or("—").to_string(),
            ports: v["Ports"].as_str().unwrap_or("").to_string(),
            cpu_pct: "—".into(),
            mem_usage: "—".into(),
            mem_pct: "—".into(),
            used_by: Vec::new(),
        });
    }
    out
}

/// Parse newline-delimited JSON from `docker stats --no-stream --format '{{json .}}'`.
pub fn parse_docker_stats_json(stdout: &str) -> HashMap<String, (String, String, String)> {
    let mut map = HashMap::new();
    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        let id = v["ID"].as_str().unwrap_or("").to_string();
        let name = v["Name"].as_str().unwrap_or("").to_string();
        let cpu = v["CPUPerc"].as_str().unwrap_or("—").to_string();
        let mem = v["MemUsage"].as_str().unwrap_or("—").to_string();
        let mpct = v["MemPerc"].as_str().unwrap_or("—").to_string();
        if !id.is_empty() {
            map.insert(id, (cpu.clone(), mem.clone(), mpct.clone()));
        }
        if !name.is_empty() {
            map.insert(name, (cpu, mem, mpct));
        }
    }
    map
}

/// Listening ports and local connections, from one `lsof` call.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PortUse {
    pub listening: HashMap<i32, Vec<u16>>,
    /// `(client pid, port it is connected to on this machine)`
    pub connections: HashSet<(i32, u16)>,
}

/// Parse `lsof -nP -iTCP -sTCP:LISTEN,ESTABLISHED -Fpn`.
pub fn parse_lsof_ports(stdout: &str) -> PortUse {
    let port_of = |s: &str| s.rsplit(':').next()?.trim().parse::<u16>().ok();
    let mut out = PortUse::default();
    let mut current: Option<i32> = None;
    for line in stdout.lines() {
        if let Some(rest) = line.strip_prefix('p') {
            current = rest.trim().parse().ok();
        } else if let Some(rest) = line.strip_prefix('n')
            && let Some(pid) = current
        {
            match rest.split_once("->") {
                Some((_, remote)) => {
                    let local = remote.starts_with("127.0.0.1:") || remote.starts_with("[::1]:");
                    if local && let Some(port) = port_of(remote) {
                        out.connections.insert((pid, port));
                    }
                }
                None => {
                    if let Some(port) = port_of(rest) {
                        let ports = out.listening.entry(pid).or_default();
                        if !ports.contains(&port) {
                            ports.push(port);
                        }
                    }
                }
            }
        }
    }
    for ports in out.listening.values_mut() {
        ports.sort_unstable();
    }
    out
}

fn collect_ports() -> PortUse {
    let out = run(
        &[
            "/usr/sbin/lsof",
            "-nP",
            "-iTCP",
            "-sTCP:LISTEN,ESTABLISHED",
            "-Fpn",
        ],
        8,
    );
    // lsof exits 1 when it could not inspect some processes; what it printed is still valid.
    parse_lsof_ports(&out.stdout)
}

/// Host ports published by a container, from `127.0.0.1:5432->5432/tcp, :::6379->6379/tcp`.
pub fn published_ports(ports: &str) -> Vec<u16> {
    let mut found: Vec<u16> = ports
        .split(',')
        .filter_map(|part| part.split_once("->"))
        .filter_map(|(host, _)| host.trim().rsplit(':').next()?.parse().ok())
        .collect();
    found.sort_unstable();
    found.dedup();
    found
}

/// Names a PID by the chat it belongs to, or by its app.
struct Names<'a> {
    by: HashMap<i32, ProcessRow>,
    chats: HashMap<i32, &'a str>,
}

impl<'a> Names<'a> {
    fn new(rows: &[ProcessRow], workloads: &'a [Value]) -> Self {
        let (by, _) = process_maps(rows);
        let mut chats = HashMap::new();
        for w in workloads.iter().filter(|w| !w["harness"].is_null()) {
            let title = w["title"].as_str().unwrap_or("chat");
            for pid in w["pids"].as_array().into_iter().flatten() {
                if let Some(pid) = pid.as_i64() {
                    chats.insert(pid as i32, title);
                }
            }
        }
        Self { by, chats }
    }

    fn chat(&self, pid: i32) -> Option<String> {
        self.chats.get(&pid).map(|t| t.to_string())
    }

    fn clients(&self, ports: &[u16], own: &[i32], net: &PortUse) -> Vec<String> {
        let mut names: Vec<String> = net
            .connections
            .iter()
            .filter(|(pid, port)| ports.contains(port) && !own.contains(pid))
            .filter_map(|(pid, _)| {
                self.chat(*pid)
                    .or_else(|| self.by.get(pid).map(|r| app_label(&r.cmd)))
            })
            .collect();
        names.sort();
        names.dedup();
        names
    }
}

fn docker(args: &[&str], timeout_s: u64) -> Option<CmdOut> {
    let bin = find_tool("docker")?.to_string_lossy().into_owned();
    let mut command = vec![bin];
    command.extend(args.iter().map(|s| s.to_string()));
    Some(run_owned(command, timeout_s))
}

fn collect_docker() -> (bool, String, Vec<DockerContainer>) {
    let Some(ps) = docker(&["ps", "-a", "--format", "{{json .}}"], 6) else {
        return (false, "Docker is not installed".into(), Vec::new());
    };
    if ps.code != 0 {
        let msg = if ps.stderr.is_empty() {
            ps.stdout
        } else {
            ps.stderr
        };
        let lower = msg.to_ascii_lowercase();
        let status = if lower.contains("timed out") {
            "Docker is not responding".to_string()
        } else if lower.contains("cannot connect")
            || lower.contains("is the docker daemon running")
            || lower.contains("failed to connect")
            || lower.contains("no such host")
        {
            NOT_RUNNING.to_string()
        } else {
            format!("Docker is unavailable: {}", truncate(&msg, 120))
        };
        return (false, status, Vec::new());
    }

    let mut containers = parse_docker_ps_json(&ps.stdout);
    let running = containers.iter().filter(|c| c.state == "running").count();
    if running > 0
        && let Some(stats) = docker(&["stats", "--no-stream", "--format", "{{json .}}"], 8)
        && stats.code == 0
    {
        let map = parse_docker_stats_json(&stats.stdout);
        for c in &mut containers {
            if let Some((cpu, mem, mpct)) = map.get(&c.id).or_else(|| map.get(&c.name)) {
                c.cpu_pct = cpu.clone();
                c.mem_usage = mem.clone();
                c.mem_pct = mpct.clone();
            }
        }
    }
    containers.sort_by(|a, b| {
        (b.state == "running")
            .cmp(&(a.state == "running"))
            .then_with(|| a.name.cmp(&b.name))
    });
    let summary = format!("{running} running, {} total", containers.len());
    (true, summary, containers)
}

/// Inspect containers and services. `workloads` are harness workloads that still carry PIDs, so
/// services can be tied to the chats that started or use them.
pub fn collect_runtime_inspection(
    rows: &[ProcessRow],
    workloads: &[Value],
    include_pids: bool,
) -> RuntimeInspection {
    let (docker_available, mut docker_status, mut containers) = collect_docker();
    let net = collect_ports();
    let names = Names::new(rows, workloads);
    for c in &mut containers {
        c.used_by = names.clients(&published_ports(&c.ports), &[], &net);
    }
    let services = build_services(rows, &names, &net, include_pids);
    if docker_status == NOT_RUNNING
        && let Some(engine) = services.iter().find(|s| s.category == CONTAINER_ENGINE)
    {
        docker_status = format!("{} is open, but its engine does not answer", engine.name);
    }
    RuntimeInspection {
        docker_available,
        docker_status,
        containers,
        services,
    }
}

const NOT_RUNNING: &str = "Docker is not running";
const CONTAINER_ENGINE: &str = "Container engine";

/// Docker Desktop and its background program start apart from each other. They are one thing to
/// the person looking at the list.
fn join_engines(services: Vec<ServiceProcess>) -> Vec<ServiceProcess> {
    let mut out: Vec<ServiceProcess> = Vec::new();
    for s in services {
        let same = out
            .iter_mut()
            .find(|o| s.category == CONTAINER_ENGINE && o.name == s.name);
        let Some(first) = same else {
            out.push(s);
            continue;
        };
        first.rss_mb = ((first.rss_mb + s.rss_mb) * 10.0).round() / 10.0;
        first.cpu = ((first.cpu + s.cpu) * 10.0).round() / 10.0;
        first.processes += s.processes;
        first.ports.extend(s.ports);
        first.ports.sort_unstable();
        first.ports.dedup();
        first.used_by.extend(s.used_by);
        first.used_by.sort();
        first.used_by.dedup();
    }
    out
}

fn build_services(
    rows: &[ProcessRow],
    names: &Names,
    net: &PortUse,
    include_pids: bool,
) -> Vec<ServiceProcess> {
    let (by, children) = process_maps(rows);
    let mut services: Vec<ServiceProcess> = service_roots(rows)
        .into_iter()
        .map(|(r, name, category)| {
            let pids = subtree(r.pid, &children);
            let procs: Vec<&ProcessRow> = pids.iter().filter_map(|p| by.get(p)).collect();
            let mut ports: Vec<u16> = pids
                .iter()
                .filter_map(|p| net.listening.get(p))
                .flatten()
                .copied()
                .collect();
            ports.sort_unstable();
            ports.dedup();
            let rss: i64 = procs.iter().map(|p| p.rss_bytes).sum();
            let cpu: f64 = procs.iter().map(|p| p.cpu).sum();
            ServiceProcess {
                name: name.to_string(),
                category: category.to_string(),
                pid: include_pids.then_some(r.pid),
                rss_mb: (rss as f64 / 1_048_576.0 * 10.0).round() / 10.0,
                cpu: (cpu * 10.0).round() / 10.0,
                etime: r.etime.clone(),
                stat: r.stat.clone(),
                used_by: names.clients(&ports, &pids, net),
                ports,
                processes: pids.len(),
                owner: names.chat(r.pid),
            }
        })
        .collect();
    services.sort_by(|a, b| b.rss_mb.total_cmp(&a.rss_mb));
    let mut services = join_engines(services);
    services.truncate(40);
    services
}

/// Safely run a validated Docker container action (`stop`, `start`, `restart`, `rm`).
pub fn docker_container_action(action: &str, container_id: &str) -> Result<String, String> {
    if !matches!(action, "stop" | "start" | "restart" | "rm") {
        return Err(format!("unsupported docker action: {action}"));
    }
    if container_id.is_empty()
        || container_id.len() > 80
        || !container_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
    {
        return Err("invalid container identifier".into());
    }
    // `docker stop` waits 10 seconds for the container before it gives up on a clean exit.
    let out = docker(&[action, container_id], 30).ok_or("Docker is not installed")?;
    if out.code == 0 {
        Ok(format!("docker {action} {container_id} succeeded"))
    } else {
        let msg = if out.stderr.is_empty() {
            out.stdout
        } else {
            out.stderr
        };
        Err(format!(
            "docker {action} {container_id} failed: {}",
            truncate(&msg, 160)
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_databases_ai_and_dev_servers() {
        for (cmd, expected) in [
            (
                "/opt/homebrew/opt/postgresql@16/bin/postgres -D /var/pg",
                Some(("PostgreSQL", "Database")),
            ),
            ("postgres: checkpointer", Some(("PostgreSQL", "Database"))),
            (
                "/opt/homebrew/bin/redis-server 127.0.0.1:6379",
                Some(("Redis / Valkey", "Database")),
            ),
            (
                "/usr/local/bin/ollama serve",
                Some(("Ollama", "AI runtime")),
            ),
            (
                "node /app/node_modules/.bin/vite --port 5173",
                Some(("Vite", "Dev server")),
            ),
            (
                "node /app/node_modules/.bin/next dev",
                Some(("Next.js", "Dev server")),
            ),
            ("next-server (v15.1.0)", Some(("Next.js", "Dev server"))),
            ("/bin/zsh -l", None),
            // Names that merely contain a service name.
            ("node /Users/x/invite/server.js", None),
            ("/Users/puma/bin/tool", None),
            ("vim /Users/x/notes/colima.md", None),
        ] {
            assert_eq!(classify_service_process(cmd), expected, "{cmd}");
        }
    }

    fn row(pid: i32, ppid: i32, cpu: f64, etime_s: i64, cmd: &str) -> ProcessRow {
        let mut r = ProcessRow::new(pid, ppid, cpu, 10 * 1_048_576, "01:00:00", "S", cmd);
        r.etime_s = etime_s;
        r
    }

    #[test]
    fn services_group_workers_and_name_their_chats() {
        let rows = vec![
            row(1, 0, 0.0, 9999, "/sbin/launchd"),
            row(100, 1, 0.1, 9999, "/opt/homebrew/bin/postgres -D /pg"),
            row(101, 100, 0.2, 9999, "postgres: checkpointer"),
            row(200, 1, 1.0, 9999, "node /srv/api.js"),
            row(300, 1, 0.0, 9999, "node /app/node_modules/.bin/vite"),
        ];
        let workloads = vec![
            serde_json::json!({"harness": "claude", "title": "Fix login", "pids": [200, 300]}),
        ];
        let net = parse_lsof_ports(
            "p100\nn127.0.0.1:5432\nn127.0.0.1:5432->127.0.0.1:61000\np200\nn127.0.0.1:61000->127.0.0.1:5432\np300\nn*:5173\n",
        );
        let names = Names::new(&rows, &workloads);
        let services = build_services(&rows, &names, &net, false);
        assert_eq!(services.len(), 2);
        let pg = services.iter().find(|s| s.name == "PostgreSQL").unwrap();
        assert_eq!((pg.processes, pg.rss_mb), (2, 20.0));
        assert_eq!(pg.ports, vec![5432]);
        assert_eq!(pg.used_by, vec!["Fix login"]);
        assert_eq!(pg.pid, None);
        let vite = services.iter().find(|s| s.name == "Vite").unwrap();
        assert_eq!(vite.owner.as_deref(), Some("Fix login"));
    }

    #[test]
    fn docker_is_one_row() {
        let rows = vec![
            row(
                10,
                1,
                0.0,
                7200,
                "/Applications/Docker.app/Contents/MacOS/Docker Desktop",
            ),
            row(20, 1, 1.0, 7200, "com.docker.backend services"),
        ];
        let names = Names::new(&rows, &[]);
        let services = build_services(&rows, &names, &PortUse::default(), false);
        assert_eq!(services.len(), 1);
        assert_eq!((services[0].processes, services[0].rss_mb), (2, 20.0));
    }

    #[test]
    fn only_idle_dev_servers_are_offered() {
        let vite = "node /app/node_modules/.bin/vite";
        let rows = vec![
            row(10, 1, 0.0, 7200, vite),
            row(11, 10, 0.0, 7200, "esbuild --service"),
            row(20, 1, 12.0, 7200, vite),                   // busy
            row(30, 1, 0.0, 60, vite),                      // just started
            row(40, 1, 0.0, 7200, "/usr/bin/redis-server"), // database
        ];
        let found = idle_dev_servers(&rows);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].0.pids, vec![10, 11]);
        assert_eq!(found[0].1, "Idle, up 2 h");
    }

    #[test]
    fn parses_docker_ps_and_stats_json() {
        let ps = r#"{"ID":"abc123def456","Names":"pg-local","Image":"postgres:16","State":"running","Status":"Up 3 hours","Ports":"127.0.0.1:5432->5432/tcp"}
{"ID":"999888777666","Names":"redis-old","Image":"redis:7","State":"exited","Status":"Exited (0) 2 days ago","Ports":""}"#;
        let containers = parse_docker_ps_json(ps);
        assert_eq!(containers.len(), 2);
        assert_eq!(containers[0].name, "pg-local");
        assert_eq!(containers[1].state, "exited");

        let stats = r#"{"ID":"abc123def456","Name":"pg-local","CPUPerc":"1.45%","MemUsage":"182MiB / 8GiB","MemPerc":"2.22%"}"#;
        let map = parse_docker_stats_json(stats);
        assert_eq!(map.get("abc123def456").unwrap().0, "1.45%");
    }

    #[test]
    fn parses_ports_and_connections() {
        let out = "p1234\nn127.0.0.1:5432\nn[::1]:5432\np5678\nn*:6379\np9\nn127.0.0.1:50000->127.0.0.1:5432\nn192.168.1.2:50001->140.82.1.1:443\n";
        let ports = parse_lsof_ports(out);
        assert_eq!(ports.listening.get(&1234), Some(&vec![5432]));
        assert_eq!(ports.listening.get(&5678), Some(&vec![6379]));
        assert_eq!(ports.connections, HashSet::from([(9, 5432)]));
        assert_eq!(
            published_ports("0.0.0.0:5433->5432/tcp, [::]:5433->5432/tcp, 6379/tcp"),
            vec![5433]
        );
    }

    #[test]
    fn rejects_invalid_docker_actions_and_ids() {
        assert!(docker_container_action("exec", "abc123").is_err());
        assert!(docker_container_action("stop", "abc;rm -rf /").is_err());
    }
}
