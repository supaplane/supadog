//! System metrics and process-tree helpers for macOS and Linux.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::config::cfg_f64;
use crate::util::{parse_etime, run, truncate};

pub fn pressure_label(level: Option<i64>) -> &'static str {
    match level {
        Some(1) => "normal",
        Some(2) => "warning",
        Some(4) => "critical",
        _ => "unknown",
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProcessRow {
    pub pid: i32,
    pub ppid: i32,
    pub cpu: f64,
    pub rss_bytes: i64,
    pub etime: String,
    pub etime_s: i64,
    pub stat: String,
    pub cmd: String,
    pub stuck: bool,
    pub zombie: bool,
    pub running: bool,
    pub stopped: bool,
}

impl ProcessRow {
    pub fn new(
        pid: i32,
        ppid: i32,
        cpu: f64,
        rss_bytes: i64,
        etime: &str,
        stat: &str,
        cmd: &str,
    ) -> Self {
        ProcessRow {
            pid,
            ppid,
            cpu,
            rss_bytes,
            etime: etime.to_string(),
            etime_s: parse_etime(etime),
            stat: stat.to_string(),
            cmd: cmd.to_string(),
            stuck: stat.starts_with('U'),
            zombie: stat.starts_with('Z'),
            running: stat.starts_with('R'),
            stopped: stat.starts_with('T'),
        }
    }
}

pub fn parse_swap_macos(text: &str) -> (f64, f64, f64) {
    // "total = 9216.00M  used = 1024.00M  free = 8192.00M"
    let grab = |key: &str| -> Option<f64> {
        let idx = text.find(key)?;
        let rest = &text[idx + key.len()..];
        let num: String = rest
            .trim_start_matches([' ', '='])
            .chars()
            .take_while(|c| c.is_ascii_digit() || *c == '.')
            .collect();
        num.parse::<f64>().ok().map(|v| v / 1024.0)
    };
    match (grab("total"), grab("used"), grab("free")) {
        (Some(t), Some(u), Some(f)) => (u, t, f),
        _ => (0.0, 0.0, 0.0),
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct VmStat {
    pub page_size: i64,
    pub free_gb: f64,
    pub active_gb: f64,
    pub inactive_gb: f64,
    pub speculative_gb: f64,
    pub wired_gb: f64,
    pub compressor_gb: f64,
    pub compressed_gb: f64,
}

pub fn parse_vm_stat(text: &str) -> VmStat {
    let mut page_size: i64 = 16384;
    if let Some(idx) = text.find("page size of ") {
        let rest = &text[idx + 13..];
        let num: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if let Ok(v) = num.parse() {
            page_size = v;
        }
    }
    let mut values: HashMap<String, i64> = HashMap::new();
    for line in text.lines() {
        let line = line.trim().trim_matches('"');
        if let Some((name, rest)) = line.split_once(':') {
            let num: String = rest
                .trim()
                .trim_end_matches('.')
                .chars()
                .take_while(|c| c.is_ascii_digit())
                .collect();
            if let Ok(v) = num.parse::<i64>() {
                values.insert(name.trim().trim_matches('"').to_string(), v);
            }
        }
    }
    let mult = page_size as f64 / 1_073_741_824.0;
    let g = |k: &str| (values.get(k).copied().unwrap_or(0) as f64 * mult * 1000.0).round() / 1000.0;
    VmStat {
        page_size,
        free_gb: g("Pages free"),
        active_gb: g("Pages active"),
        inactive_gb: g("Pages inactive"),
        speculative_gb: g("Pages speculative"),
        wired_gb: g("Pages wired down"),
        compressor_gb: g("Pages occupied by compressor"),
        compressed_gb: g("Pages stored in compressor"),
    }
}

pub fn parse_linux_meminfo(text: &str) -> HashMap<String, i64> {
    let mut mem = HashMap::new();
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        if let (Some(key), Some(val)) = (parts.next(), parts.next())
            && let Some(name) = key.strip_suffix(':')
            && let Ok(v) = val.parse::<i64>()
        {
            mem.insert(name.to_string(), v * 1024);
        }
    }
    mem
}

pub fn psi_pressure_level(text: &str) -> Option<i64> {
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("some ") {
            for token in rest.split_whitespace() {
                if let Some(v) = token.strip_prefix("avg10=")
                    && let Ok(avg) = v.parse::<f64>()
                {
                    return Some(if avg >= 40.0 {
                        4
                    } else if avg >= 10.0 {
                        2
                    } else {
                        1
                    });
                }
            }
        }
    }
    None
}

fn macos_metrics() -> Value {
    let total_bytes: i64 = run(&["sysctl", "-n", "hw.memsize"], 5)
        .stdout
        .trim()
        .parse()
        .unwrap_or(0);
    let pressure_level: Option<i64> =
        run(&["sysctl", "-n", "kern.memorystatus_vm_pressure_level"], 5)
            .stdout
            .trim()
            .parse()
            .ok();
    let mut free_pct: Option<f64> = run(&["sysctl", "-n", "kern.memorystatus_level"], 5)
        .stdout
        .trim()
        .parse()
        .ok();
    if free_pct.is_none() {
        let out = run(&["memory_pressure", "-Q"], 10).stdout;
        if let Some(idx) = out.find("free percentage:") {
            let num: String = out[idx + 16..]
                .chars()
                .skip_while(|c| c.is_whitespace())
                .take_while(|c| c.is_ascii_digit() || *c == '.')
                .collect();
            free_pct = num.parse().ok();
        }
    }
    let (swap_used, swap_total, swap_free) =
        parse_swap_macos(&run(&["sysctl", "vm.swapusage"], 5).stdout);
    let vm = parse_vm_stat(&run(&["vm_stat"], 5).stdout);
    json!({
        "total_gb": if total_bytes > 0 { json!((total_bytes as f64 / 1_073_741_824.0 * 100.0).round() / 100.0) } else { Value::Null },
        "free_pct": free_pct, "pressure_level": pressure_level,
        "pressure_label": pressure_label(pressure_level),
        "swap_used_gb": (swap_used * 100.0).round() / 100.0,
        "swap_total_gb": (swap_total * 100.0).round() / 100.0,
        "swap_free_gb": (swap_free * 100.0).round() / 100.0,
        "vm": serde_json::to_value(&vm).unwrap_or(Value::Null),
    })
}

fn linux_metrics() -> Value {
    let mem = std::fs::read_to_string("/proc/meminfo")
        .map(|t| parse_linux_meminfo(&t))
        .unwrap_or_default();
    let total = mem.get("MemTotal").copied().unwrap_or(0);
    let available = mem
        .get("MemAvailable")
        .copied()
        .unwrap_or_else(|| mem.get("MemFree").copied().unwrap_or(0));
    let swap_total = mem.get("SwapTotal").copied().unwrap_or(0);
    let swap_free = mem.get("SwapFree").copied().unwrap_or(0);
    let free_pct = if total > 0 {
        Some((available as f64 / total as f64 * 1000.0).round() / 10.0)
    } else {
        None
    };
    let pressure_level = std::fs::read_to_string("/proc/pressure/memory")
        .ok()
        .and_then(|t| psi_pressure_level(&t));
    json!({
        "total_gb": if total > 0 { json!((total as f64 / 1_073_741_824.0 * 100.0).round() / 100.0) } else { Value::Null },
        "free_pct": free_pct, "pressure_level": pressure_level,
        "pressure_label": pressure_label(pressure_level),
        "swap_used_gb": ((swap_total - swap_free) as f64 / 1_073_741_824.0 * 100.0).round() / 100.0,
        "swap_total_gb": (swap_total as f64 / 1_073_741_824.0 * 100.0).round() / 100.0,
        "swap_free_gb": (swap_free as f64 / 1_073_741_824.0 * 100.0).round() / 100.0,
    })
}

pub fn process_snapshot() -> Result<Vec<ProcessRow>, String> {
    let out = run(
        &["ps", "-Ao", "pid=,ppid=,%cpu=,rss=,etime=,stat=,command="],
        12,
    );
    if out.code != 0 {
        return Err(format!(
            "ps failed: {}",
            if out.stderr.is_empty() {
                out.stdout.clone()
            } else {
                out.stderr.clone()
            }
        ));
    }
    Ok(parse_ps_output(&out.stdout))
}

pub fn parse_ps_output(text: &str) -> Vec<ProcessRow> {
    let mut rows = Vec::new();
    for line in text.lines() {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 7 {
            continue;
        }
        if let (Ok(pid), Ok(ppid), Ok(cpu), Ok(rss)) = (
            fields[0].parse::<i32>(),
            fields[1].parse::<i32>(),
            fields[2].parse::<f64>(),
            fields[3].parse::<i64>(),
        ) {
            let cmd = nth_field_remainder(line, 6);
            rows.push(ProcessRow::new(
                pid,
                ppid,
                cpu,
                rss * 1024,
                fields[4],
                fields[5],
                &cmd,
            ));
        }
    }
    rows.sort_by_key(|r| r.pid);
    rows
}

pub fn nth_field_remainder(line: &str, skip: usize) -> String {
    let mut rest = line.trim_start();
    for _ in 0..skip {
        match rest.find(|c: char| c.is_whitespace()) {
            Some(i) => rest = rest[i..].trim_start(),
            None => return String::new(),
        }
    }
    rest.to_string()
}

pub fn loadavg() -> (f64, f64, f64) {
    #[cfg(unix)]
    unsafe {
        let mut loads = [0f64; 3];
        if libc_getloadavg(loads.as_mut_ptr(), 3) >= 0 {
            return (loads[0], loads[1], loads[2]);
        }
    }
    (0.0, 0.0, 0.0)
}

#[cfg(unix)]
unsafe fn libc_getloadavg(loads: *mut f64, n: i32) -> i32 {
    unsafe extern "C" {
        fn getloadavg(loadavg: *mut f64, nelem: i32) -> i32;
    }
    unsafe { getloadavg(loads, n) }
}

/// Cumulative CPU ticks as `[user, system, idle, nice]`.
type CpuTicks = [u32; 4];

#[cfg(target_os = "macos")]
pub fn cpu_ticks() -> Option<CpuTicks> {
    unsafe extern "C" {
        fn mach_host_self() -> u32;
        fn host_statistics(host: u32, flavor: i32, info: *mut u32, count: *mut u32) -> i32;
    }
    const HOST_CPU_LOAD_INFO: i32 = 3;
    let mut ticks: CpuTicks = [0; 4];
    let mut count = ticks.len() as u32;
    let rc = unsafe {
        host_statistics(
            mach_host_self(),
            HOST_CPU_LOAD_INFO,
            ticks.as_mut_ptr(),
            &mut count,
        )
    };
    (rc == 0).then_some(ticks)
}

#[cfg(not(target_os = "macos"))]
pub fn cpu_ticks() -> Option<CpuTicks> {
    parse_proc_stat(&std::fs::read_to_string("/proc/stat").ok()?)
}

/// Parse the aggregate `cpu` line of `/proc/stat`. Waiting on I/O counts as idle.
pub fn parse_proc_stat(text: &str) -> Option<CpuTicks> {
    let line = text.lines().find(|l| l.starts_with("cpu "))?;
    let v: Vec<u64> = line
        .split_whitespace()
        .skip(1)
        .filter_map(|n| n.parse().ok())
        .collect();
    let at = |i: usize| v.get(i).copied().unwrap_or(0);
    Some([
        at(0) as u32,
        (at(2) + at(5) + at(6)) as u32,
        (at(3) + at(4)) as u32,
        at(1) as u32,
    ])
}

/// Busy share between two tick readings as `(used, user, system)` percentages.
/// Counters are 32-bit and wrap on long uptimes.
pub fn cpu_usage_between(before: CpuTicks, after: CpuTicks) -> Option<(f64, f64, f64)> {
    let d: Vec<f64> = (0..4)
        .map(|i| after[i].wrapping_sub(before[i]) as f64)
        .collect();
    let total: f64 = d.iter().sum();
    if total <= 0.0 {
        return None;
    }
    let pct = |v: f64| (v / total * 1000.0).round() / 10.0;
    Some((pct(d[0] + d[1] + d[3]), pct(d[0] + d[3]), pct(d[1])))
}

/// CPU use since the previous reading in this process, or over a short sample on the first call.
fn cpu_usage() -> Value {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    static LAST: Mutex<Option<(CpuTicks, Instant)>> = Mutex::new(None);

    let previous = LAST.lock().ok().and_then(|g| *g).filter(|(_, at)| {
        let age = at.elapsed();
        age > Duration::from_millis(250) && age < Duration::from_secs(120)
    });
    let before = match previous {
        Some((ticks, _)) => Some(ticks),
        None => {
            let ticks = cpu_ticks();
            std::thread::sleep(Duration::from_millis(250));
            ticks
        }
    };
    let after = cpu_ticks();
    if let (Some(ticks), Ok(mut guard)) = (after, LAST.lock()) {
        *guard = Some((ticks, Instant::now()));
    }
    match before.zip(after).and_then(|(a, b)| cpu_usage_between(a, b)) {
        Some((used, user, system)) => {
            json!({"used_pct": used, "user_pct": user, "system_pct": system})
        }
        None => json!({"used_pct": null}),
    }
}

pub fn collect_metrics() -> (Value, Vec<ProcessRow>) {
    let cpu = cpu_usage();
    let (l1, l5, l15) = loadavg();
    let cpu_count = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .max(1);
    let mem = if cfg!(target_os = "macos") {
        macos_metrics()
    } else {
        linux_metrics()
    };
    let (rows, process_error) = match process_snapshot() {
        Ok(rows) => (rows, None),
        Err(e) => (Vec::new(), Some(e)),
    };
    let mut counts = json!({
        "total": rows.len(),
        "running": rows.iter().filter(|r| r.running).count(),
        "stuck": rows.iter().filter(|r| r.stuck).count(),
        "zombie": rows.iter().filter(|r| r.zombie).count(),
        "stopped": rows.iter().filter(|r| r.stopped).count(),
        "sleeping": rows.iter().filter(|r| r.stat.starts_with('S')).count(),
    });
    if let Some(error) = process_error {
        // Without this, a failed `ps` would look like a perfectly quiet machine.
        counts["error"] = json!(error);
    }
    let metrics = json!({
        "hostname": hostname(),
        "platform": if cfg!(target_os = "macos") { "macos" } else { "linux" },
        "cpu_count": cpu_count,
        "cpu": cpu,
        "load": { "1": (l1 * 100.0).round() / 100.0, "5": (l5 * 100.0).round() / 100.0, "15": (l15 * 100.0).round() / 100.0,
                  "per_core": ((l1 / cpu_count as f64) * 100.0).round() / 100.0 },
        "memory": mem, "processes": counts, "accounted": {},
    });
    (metrics, rows)
}

pub fn hostname() -> String {
    std::env::var("HOSTNAME")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| {
            run(&["hostname"], 3)
                .stdout
                .trim()
                .split('.')
                .next()
                .map(|s| s.to_string())
        })
        .unwrap_or_else(|| "unknown".into())
}

/// Classify host health. Worst matching rule wins; reasons are explicit strings.
pub fn classify(metrics: &Value, cfg: &Value) -> (String, Vec<String>) {
    let th = &cfg["thresholds"];
    let mem = &metrics["memory"];
    let procs = &metrics["processes"];
    let load = &metrics["load"];
    let mut level: &'static str = "OK";
    let mut reasons: Vec<String> = Vec::new();
    fn worse(
        new: &'static str,
        reason: String,
        level: &mut &'static str,
        reasons: &mut Vec<String>,
    ) {
        let order = |l: &str| match l {
            "EMERGENCY" => 2,
            "WARN" => 1,
            _ => 0,
        };
        if order(new) > order(level) {
            *level = new;
        }
        reasons.push(reason);
    }
    match mem["pressure_level"].as_i64() {
        Some(4) => worse(
            "EMERGENCY",
            "memory_pressure=critical".into(),
            &mut level,
            &mut reasons,
        ),
        Some(2) => worse(
            "WARN",
            "memory_pressure=warning".into(),
            &mut level,
            &mut reasons,
        ),
        _ => {}
    }
    if let Some(free) = mem["free_pct"].as_f64() {
        let emerg = cfg_f64(th, &["emergency_free_pct"], 8.0);
        let warn = cfg_f64(th, &["warn_free_pct"], 18.0);
        if free <= emerg {
            worse(
                "EMERGENCY",
                format!("free_pct={free}<={emerg}"),
                &mut level,
                &mut reasons,
            );
        } else if free <= warn {
            worse(
                "WARN",
                format!("free_pct={free}<={warn}"),
                &mut level,
                &mut reasons,
            );
        }
    }
    let swap = mem["swap_used_gb"].as_f64().unwrap_or(0.0);
    let emerg_swap = cfg_f64(th, &["emergency_swap_gb"], 34.0);
    let warn_swap = cfg_f64(th, &["warn_swap_gb"], 24.0);
    if swap >= emerg_swap {
        worse(
            "EMERGENCY",
            format!("swap_used_gb={swap}>={emerg_swap}"),
            &mut level,
            &mut reasons,
        );
    } else if swap >= warn_swap {
        worse(
            "WARN",
            format!("swap_used_gb={swap}>={warn_swap}"),
            &mut level,
            &mut reasons,
        );
    }
    let stuck = procs["stuck"].as_i64().unwrap_or(0);
    let emerg_stuck = cfg_f64(th, &["emergency_stuck"], 80.0) as i64;
    let warn_stuck = cfg_f64(th, &["warn_stuck"], 30.0) as i64;
    if stuck >= emerg_stuck {
        worse(
            "EMERGENCY",
            format!("stuck={stuck}>={emerg_stuck}"),
            &mut level,
            &mut reasons,
        );
    } else if stuck >= warn_stuck {
        worse(
            "WARN",
            format!("stuck={stuck}>={warn_stuck}"),
            &mut level,
            &mut reasons,
        );
    }
    let zombie = procs["zombie"].as_i64().unwrap_or(0);
    let emerg_z = cfg_f64(th, &["emergency_zombie"], 80.0) as i64;
    let warn_z = cfg_f64(th, &["warn_zombie"], 30.0) as i64;
    if zombie >= emerg_z {
        worse(
            "EMERGENCY",
            format!("zombie={zombie}>={emerg_z}"),
            &mut level,
            &mut reasons,
        );
    } else if zombie >= warn_z {
        worse(
            "WARN",
            format!("zombie={zombie}>={warn_z}"),
            &mut level,
            &mut reasons,
        );
    }
    let per_core = load["per_core"].as_f64().unwrap_or(0.0);
    let emerg_load = cfg_f64(th, &["emergency_load_per_core"], 24.0);
    let warn_load = cfg_f64(th, &["warn_load_per_core"], 8.0);
    if per_core >= emerg_load {
        worse(
            "EMERGENCY",
            format!("load_per_core={per_core}>={emerg_load}"),
            &mut level,
            &mut reasons,
        );
    } else if per_core >= warn_load {
        worse(
            "WARN",
            format!("load_per_core={per_core}>={warn_load}"),
            &mut level,
            &mut reasons,
        );
    }
    (level.to_string(), reasons)
}

// ---- process-tree helpers ---------------------------------------------------

pub fn process_maps(rows: &[ProcessRow]) -> (HashMap<i32, ProcessRow>, HashMap<i32, Vec<i32>>) {
    let by: HashMap<i32, ProcessRow> = rows.iter().map(|r| (r.pid, r.clone())).collect();
    let mut children: HashMap<i32, Vec<i32>> = HashMap::new();
    for r in rows {
        children.entry(r.ppid).or_default().push(r.pid);
    }
    (by, children)
}

pub fn subtree(pid: i32, children: &HashMap<i32, Vec<i32>>) -> Vec<i32> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let mut stack = vec![pid];
    // Iterative DFS preserves the prototype's cycle safety.
    let mut order = Vec::new();
    while let Some(cur) = stack.pop() {
        if !seen.insert(cur) {
            continue;
        }
        order.push(cur);
        if let Some(kids) = children.get(&cur) {
            for kid in kids {
                stack.push(*kid);
            }
        }
    }
    out.append(&mut order);
    out
}

pub fn ancestors(pid: i32, by: &HashMap<i32, ProcessRow>) -> Vec<i32> {
    let mut result = Vec::new();
    let mut seen = HashSet::new();
    let mut cur = pid;
    while let Some(row) = by.get(&cur) {
        if !seen.insert(cur) {
            break;
        }
        let ppid = row.ppid;
        if !by.contains_key(&ppid) || ppid == cur {
            break;
        }
        result.push(ppid);
        cur = ppid;
    }
    result
}

pub fn root_ancestor(pid: i32, by: &HashMap<i32, ProcessRow>) -> i32 {
    let mut cur = pid;
    let mut seen = HashSet::new();
    while let Some(row) = by.get(&cur) {
        if !seen.insert(cur) {
            break;
        }
        let ppid = row.ppid;
        if !by.contains_key(&ppid) || ppid == cur {
            break;
        }
        cur = ppid;
    }
    cur
}

#[derive(Clone, Debug, Default)]
pub struct WorkloadStats {
    pub rss_bytes: i64,
    pub cpu: f64,
    pub process_count: usize,
    pub stuck: usize,
    pub zombie: usize,
    pub pids: Vec<i32>,
}

pub fn workload_stats(pids: &[i32], by: &HashMap<i32, ProcessRow>) -> WorkloadStats {
    let mut seen = HashSet::new();
    let mut unique = Vec::new();
    for p in pids {
        if by.contains_key(p) && seen.insert(*p) {
            unique.push(*p);
        }
    }
    WorkloadStats {
        rss_bytes: unique.iter().map(|p| by[p].rss_bytes).sum(),
        cpu: (unique.iter().map(|p| by[p].cpu).sum::<f64>() * 10.0).round() / 10.0,
        process_count: unique.len(),
        stuck: unique.iter().filter(|p| by[p].stuck).count(),
        zombie: unique.iter().filter(|p| by[p].zombie).count(),
        pids: unique,
    }
}

pub fn app_label(cmd: &str) -> String {
    if let Some(label) = app_bundle_name(cmd) {
        return label;
    }
    if cmd.contains("launchd_sim") {
        return "iOS Simulator".into();
    }
    let first = cmd.split_whitespace().next().unwrap_or("");
    let base = first.rsplit('/').next().unwrap_or(first);
    let label: String = if base.is_empty() {
        "unknown".to_string()
    } else {
        base.chars().take(48).collect()
    };
    if label.is_empty() {
        "unknown".into()
    } else {
        label
    }
}

fn app_bundle_name(cmd: &str) -> Option<String> {
    for prefix in ["/Applications/", "/System/Applications/"] {
        if let Some(idx) = cmd.find(prefix) {
            let rest = &cmd[idx + prefix.len()..];
            if let Some(end) = rest.find(".app/") {
                return Some(rest[..end].to_string());
            }
        }
    }
    // An app somewhere else, such as Discord in "Application Support". Folder names may hold
    // spaces, but " /" starts an argument.
    let program = cmd.split(" /").next().unwrap_or(cmd);
    let bundle = program.starts_with('/').then(|| program.find(".app/"))??;
    program[..bundle].rsplit('/').next().map(str::to_string)
}

pub fn bundle_key(cmd: &str) -> Option<String> {
    let idx = cmd.find("/Applications/")?;
    let rest = &cmd[idx..];
    let end = rest.find(".app/")? + 5;
    Some(rest[..end].to_string())
}

/// Group stuck/zombie processes by root ancestor. RSS counts stuck processes only.
/// Privacy flags redact `root_pid` and command samples when disabled.
pub fn stuck_zombie_groups(
    rows: &[ProcessRow],
    limit: usize,
    include_pids: bool,
    include_commands: bool,
) -> Vec<Value> {
    let (by, _children) = process_maps(rows);
    let mut groups: HashMap<i32, Value> = HashMap::new();
    let mut order: Vec<i32> = Vec::new();
    for r in rows {
        if !r.stuck && !r.zombie {
            continue;
        }
        let root = root_ancestor(r.pid, &by);
        groups.entry(root).or_insert_with(|| {
            order.push(root);
            json!({
                "root_pid": if include_pids { json!(root) } else { Value::Null },
                "root_label": if root == r.pid || by.contains_key(&root) { app_label(by.get(&root).map(|x| x.cmd.as_str()).unwrap_or("")) } else { "unknown".to_string() },
                "stuck": 0, "zombie": 0, "rss_bytes": 0, "sample": [],
            })
        });
        let g = groups.get_mut(&root).unwrap();
        if r.stuck {
            g["stuck"] = json!(g["stuck"].as_i64().unwrap_or(0) + 1);
            g["rss_bytes"] = json!(g["rss_bytes"].as_i64().unwrap_or(0) + r.rss_bytes);
        } else {
            g["zombie"] = json!(g["zombie"].as_i64().unwrap_or(0) + 1);
        }
        if include_commands {
            let samples = g["sample"].as_array().unwrap().len();
            if samples < 2 {
                let mut arr = g["sample"].as_array().unwrap().clone();
                arr.push(json!(truncate(&r.cmd, 120)));
                g["sample"] = Value::Array(arr);
            }
        }
    }
    let mut out: Vec<Value> = order
        .into_iter()
        .map(|k| groups.remove(&k).unwrap())
        .collect();
    out.sort_by(|a, b| {
        let total =
            |g: &Value| g["stuck"].as_i64().unwrap_or(0) + g["zombie"].as_i64().unwrap_or(0);
        total(b).cmp(&total(a)).then_with(|| {
            b["rss_bytes"]
                .as_i64()
                .unwrap_or(0)
                .cmp(&a["rss_bytes"].as_i64().unwrap_or(0))
        })
    });
    out.truncate(limit);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::default_config;

    pub fn fake_row(
        pid: i32,
        ppid: i32,
        rss_mb: i64,
        cpu: f64,
        stat: &str,
        cmd: &str,
    ) -> ProcessRow {
        ProcessRow::new(pid, ppid, cpu, rss_mb * 1_048_576, "10:00", stat, cmd)
    }

    fn base_metrics() -> Value {
        json!({"memory": {"pressure_level": 1, "free_pct": 50.0, "swap_used_gb": 2.0},
               "processes": {"stuck": 0, "zombie": 0}, "load": {"per_core": 1.0}})
    }

    #[test]
    fn cpu_usage_from_ticks() {
        // 100 user + 50 system + 850 idle
        let (used, user, system) =
            cpu_usage_between([1000, 500, 9000, 0], [1100, 550, 9850, 0]).unwrap();
        assert_eq!((used, user, system), (15.0, 10.0, 5.0));
        // No time passed means no reading rather than 0%.
        assert!(cpu_usage_between([1, 1, 1, 1], [1, 1, 1, 1]).is_none());
        // Counters wrap at 32 bits.
        let (used, _, _) = cpu_usage_between([u32::MAX - 9, 0, 0, 0], [40, 0, 50, 0]).unwrap();
        assert_eq!(used, 50.0);
        assert_eq!(
            parse_proc_stat("cpu  10 2 5 100 20 1 1 0 0 0\ncpu0 1 1 1 1\n"),
            Some([10, 7, 120, 2])
        );
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn live_cpu_reading_is_a_percentage() {
        let used = cpu_usage()["used_pct"].as_f64().expect("cpu reading");
        assert!((0.0..=100.0).contains(&used), "{used}");
    }

    #[test]
    fn swap_and_vm_stat_parsing() {
        let (used, total, free) =
            parse_swap_macos("total = 9216.00M  used = 1024.00M  free = 8192.00M  (encrypted)");
        assert!(
            (used - 1.0).abs() < 0.001 && (total - 9.0).abs() < 0.001 && (free - 8.0).abs() < 0.001
        );
        let vm = parse_vm_stat(
            "Mach Virtual Memory Statistics: (page size of 16384 bytes)\nPages free: 1024.\nPages wired down: 512.\nPages occupied by compressor: 256.\n",
        );
        assert_eq!(vm.page_size, 16384);
        assert!((vm.free_gb - 0.016).abs() < 0.001);
        assert!((vm.wired_gb - 0.008).abs() < 0.001);
        assert!((vm.compressor_gb - 0.004).abs() < 0.001);
    }

    #[test]
    fn classify_levels_and_boundaries() {
        let cfg = default_config();
        assert_eq!(classify(&base_metrics(), &cfg).0, "OK");
        let mut m = base_metrics();
        m["memory"]["pressure_level"] = json!(2);
        assert_eq!(classify(&m, &cfg).0, "WARN");
        let mut m = base_metrics();
        m["memory"]["pressure_level"] = json!(4);
        let (level, reasons) = classify(&m, &cfg);
        assert_eq!(level, "EMERGENCY");
        assert!(
            reasons
                .iter()
                .any(|r| r.contains("memory_pressure=critical"))
        );
        let mut m = base_metrics();
        m["memory"]["free_pct"] = json!(5.0);
        assert_eq!(classify(&m, &cfg).0, "EMERGENCY");
        // Boundary: equal-to-threshold fires.
        let mut m = base_metrics();
        m["memory"]["free_pct"] = json!(8.0);
        assert_eq!(classify(&m, &cfg).0, "EMERGENCY");
        let mut m = base_metrics();
        m["memory"]["swap_used_gb"] = json!(34.0);
        let (level, reasons) = classify(&m, &cfg);
        assert_eq!(level, "EMERGENCY");
        assert!(reasons.iter().any(|r| r.starts_with("swap_used_gb=34")));
        let mut m = base_metrics();
        m["processes"]["stuck"] = json!(90);
        assert_eq!(classify(&m, &cfg).0, "EMERGENCY");
        let mut m = base_metrics();
        m["processes"]["stuck"] = json!(80);
        assert_eq!(classify(&m, &cfg).0, "EMERGENCY");
        let mut m = base_metrics();
        m["processes"]["zombie"] = json!(35);
        assert_eq!(classify(&m, &cfg).0, "WARN");
        let mut m = base_metrics();
        m["load"]["per_core"] = json!(25.0);
        assert_eq!(classify(&m, &cfg).0, "EMERGENCY");
        // Worst wins with several signals.
        let mut m = base_metrics();
        m["memory"]["pressure_level"] = json!(2);
        m["processes"]["stuck"] = json!(90);
        assert_eq!(classify(&m, &cfg).0, "EMERGENCY");
    }

    #[test]
    fn tree_stuck_groups_and_labels() {
        let rows = vec![
            fake_row(1, 0, 10, 0.0, "S", "launchd"),
            fake_row(10, 1, 10, 0.0, "U", "launchd_sim /iOS"),
            fake_row(11, 10, 10, 0.0, "Us", "backboardd"),
            fake_row(12, 10, 10, 0.0, "Z", "<defunct>"),
            fake_row(20, 1, 10, 0.0, "S", "other"),
        ];
        let (_by, ch) = process_maps(&rows);
        let mut sub = subtree(10, &ch);
        sub.sort();
        assert_eq!(sub, vec![10, 11, 12]);
        let groups = stuck_zombie_groups(&rows, 10, true, true);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0]["stuck"], json!(2));
        assert_eq!(groups[0]["zombie"], json!(1));
        assert_eq!(
            app_label("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome --x"),
            "Google Chrome"
        );
        assert_eq!(app_label("/usr/bin/python3 script.py"), "python3");
        assert_eq!(
            app_label(
                "/Users/me/Library/Application Support/discord/Discord.app/Contents/Frameworks/Discord Helper.app/Contents/MacOS/Discord Helper --type=gpu"
            ),
            "Discord"
        );
        assert_eq!(
            app_label("/usr/bin/python3 /Users/me/Notes.app/run.py"),
            "python3"
        );
        assert_eq!(app_label("launchd_sim /x"), "iOS Simulator");
    }

    #[test]
    fn cycle_safe_tree_walks() {
        let rows = vec![
            fake_row(1, 2, 10, 0.0, "S", "a"),
            fake_row(2, 1, 10, 0.0, "U", "b"),
        ];
        let (by, ch) = process_maps(&rows);
        assert_eq!(subtree(1, &ch).len(), 2);
        assert!(root_ancestor(1, &by) == 1 || root_ancestor(1, &by) == 2);
        let groups = stuck_zombie_groups(&rows, 10, true, true);
        assert_eq!(groups.len(), 1);
    }

    #[test]
    fn stuck_group_privacy_redaction() {
        let rows = vec![fake_row(10, 1, 10, 0.0, "U", "/bin/secret-cmd --flag")];
        let groups = stuck_zombie_groups(&rows, 10, false, false);
        assert_eq!(groups[0]["root_pid"], Value::Null);
        assert_eq!(groups[0]["sample"], json!([]));
        // RSS counts stuck only.
        let rows2 = vec![
            fake_row(10, 1, 10, 0.0, "U", "a"),
            fake_row(11, 10, 99, 0.0, "Z", "b"),
        ];
        let g2 = stuck_zombie_groups(&rows2, 10, true, true);
        assert_eq!(g2[0]["rss_bytes"], json!(10 * 1_048_576));
    }

    #[test]
    fn linux_parsers() {
        let mem = parse_linux_meminfo(
            "MemTotal:       16384000 kB\nMemAvailable:    8192000 kB\nSwapTotal:       4194304 kB\nSwapFree:        2097152 kB\n",
        );
        assert_eq!(mem["MemTotal"], 16_384_000 * 1024);
        assert_eq!(
            psi_pressure_level("some avg10=45.00 avg60=1.0\nfull avg10=0.0\n"),
            Some(4)
        );
        assert_eq!(psi_pressure_level("some avg10=15.00\n"), Some(2));
        assert_eq!(psi_pressure_level("some avg10=1.00\n"), Some(1));
    }
}
