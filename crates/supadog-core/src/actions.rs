//! Safe, verified cleanup actions and the action ladder.

use std::collections::HashMap;

use serde_json::{Value, json};

use crate::collector::{ProcessRow, process_maps, subtree};
use crate::config::{cfg_bool, cfg_f64, cfg_i64};
use crate::util::run;

pub type LogFn<'a> = &'a mut dyn FnMut(&str);

/// Process identity: PID + start token (`ps lstart`) + command.
#[derive(Clone, Debug, PartialEq)]
pub struct Identity {
    pub start: String,
    pub cmd: String,
}

pub fn identity_map() -> HashMap<i32, Identity> {
    let out = run(&["ps", "-Ao", "pid=,lstart=,command="], 12);
    if out.code != 0 {
        return HashMap::new();
    }
    parse_identity_output(&out.stdout)
}

pub fn parse_identity_output(text: &str) -> HashMap<i32, Identity> {
    let mut result = HashMap::new();
    for line in text.lines() {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 7 {
            continue;
        }
        if let Ok(pid) = fields[0].parse::<i32>() {
            let start = fields[1..6].join(" ");
            let cmd = crate::collector::nth_field_remainder(line, 6);
            result.insert(pid, Identity { start, cmd });
        }
    }
    result
}

/// PIDs whose current identity still matches the snapshot (start AND command).
/// This is the acceptance fix over the prototype, which ignored command.
pub fn verify(current: &HashMap<i32, Identity>, expected: &HashMap<i32, Identity>) -> Vec<i32> {
    let mut verified = Vec::new();
    for (pid, exp) in expected {
        if let Some(cur) = current.get(pid)
            && cur.start == exp.start
            && cur.cmd == exp.cmd
        {
            verified.push(*pid);
        }
    }
    verified.sort();
    verified
}

/// Signal sender abstraction so tests can prove dry-run never signals.
pub trait Killer {
    fn term(&mut self, pid: i32);
    fn kill(&mut self, pid: i32);
    fn sleep(&mut self, secs: u64);
}

pub struct OsKiller;
impl Killer for OsKiller {
    fn term(&mut self, pid: i32) {
        send_signal(pid, 15);
    }
    fn kill(&mut self, pid: i32) {
        send_signal(pid, 9);
    }
    fn sleep(&mut self, secs: u64) {
        std::thread::sleep(std::time::Duration::from_secs(secs));
    }
}

pub fn send_signal(pid: i32, signal: i32) {
    #[cfg(unix)]
    unsafe {
        unsafe extern "C" {
            fn kill(pid: i32, sig: i32) -> i32;
        }
        let _ = kill(pid, signal);
    }
    #[cfg(not(unix))]
    {
        let _ = (pid, signal);
    }
}

/// Protected PIDs are never signalled: 0/negative, self, init/launchd (1).
fn is_protected(pid: i32) -> bool {
    pid <= 1 || pid == std::process::id() as i32
}

/// Commands that are never signalled even when they sit inside a matched process tree:
/// system session processes, remote logins, terminals, interactive shells, and supadog itself.
pub fn is_protected_command(cmd: &str) -> bool {
    const TERMINAL_APPS: [&str; 9] = [
        "/Terminal.app/",
        "/iTerm.app/",
        "/iTerm2.app/",
        "/Ghostty.app/",
        "/Warp.app/",
        "/WezTerm.app/",
        "/kitty.app/",
        "/Alacritty.app/",
        "/Hyper.app/",
    ];
    if TERMINAL_APPS.iter().any(|app| cmd.contains(app)) {
        return true;
    }
    let mut words = cmd.split_whitespace();
    let argv0 = words.next().unwrap_or("");
    let name = argv0.rsplit('/').next().unwrap_or(argv0);
    let bare = name.trim_start_matches('-');
    if matches!(
        bare,
        "launchd"
            | "sshd"
            | "sshd-session"
            | "login"
            | "loginwindow"
            | "WindowServer"
            | "kernel_task"
            | "systemd"
            | "tmux"
            | "screen"
            | "supadog"
            | "supadog-desktop"
    ) || bare == "sshd:"
        || bare == "tmux:"
    {
        return true;
    }
    if matches!(bare, "zsh" | "bash" | "fish" | "sh" | "dash" | "ksh" | "nu") {
        // `-zsh` is a login shell. Without a script or `-c`, a shell is waiting for a person.
        let runs_something = words.any(|w| {
            !w.starts_with('-') || (w.starts_with('-') && !w.starts_with("--") && w.contains('c'))
        });
        return name.starts_with('-') || !runs_something;
    }
    false
}

pub fn kill_tree(
    pids: &[i32],
    reason: &str,
    dry: bool,
    killer: &mut dyn Killer,
    log: &mut dyn FnMut(&str),
) -> Option<Value> {
    kill_tree_with(pids, reason, dry, killer, log, &mut identity_map)
}

/// [`kill_tree`] with an injectable identity source, so tests make no live `ps` calls.
pub fn kill_tree_with<F>(
    pids: &[i32],
    reason: &str,
    dry: bool,
    killer: &mut dyn Killer,
    log: &mut dyn FnMut(&str),
    identities: &mut F,
) -> Option<Value>
where
    F: FnMut() -> HashMap<i32, Identity>,
{
    let mut unique: Vec<i32> = Vec::new();
    for p in pids {
        if !is_protected(*p) && !unique.contains(p) {
            unique.push(*p);
        }
    }
    if unique.is_empty() {
        return None;
    }
    let ids = identities();
    let expected: HashMap<i32, Identity> = unique
        .iter()
        .filter_map(|p| ids.get(p).map(|id| (*p, id.clone())))
        .filter(|(_, id)| !is_protected_command(&id.cmd))
        .collect();
    if expected.is_empty() {
        return None;
    }
    let verified = verify(&identities(), &expected);
    if verified.is_empty() {
        return None;
    }
    if dry {
        log(&format!(
            "DRY-RUN would kill {} procs ({reason})",
            verified.len()
        ));
        return Some(
            json!({"action": "kill_tree", "dry_run": true, "reason": reason,
                           "pid_count": verified.len(), "pid_preview": verified.iter().take(8).copied().collect::<Vec<_>>()}),
        );
    }
    for p in &verified {
        killer.term(*p);
    }
    killer.sleep(2);
    let expected_survivors: HashMap<i32, Identity> = verified
        .iter()
        .filter_map(|p| expected.get(p).map(|id| (*p, id.clone())))
        .collect();
    let survivors = verify(&identities(), &expected_survivors);
    for p in &survivors {
        killer.kill(*p);
    }
    if !survivors.is_empty() {
        killer.sleep(1);
    }
    log(&format!("killed {} procs ({reason})", verified.len()));
    Some(
        json!({"action": "kill_tree", "reason": reason, "pid_count": verified.len(),
                 "pid_preview": verified.iter().take(8).copied().collect::<Vec<_>>()}),
    )
}

pub fn cleanup_stuck_simulators(
    rows: &[ProcessRow],
    cfg: &Value,
    dry: bool,
    killer: &mut dyn Killer,
    log: &mut dyn FnMut(&str),
) -> Vec<Value> {
    cleanup_stuck_simulators_with(rows, cfg, dry, killer, log, &mut identity_map)
}

/// A process tree matched by one of the cleanup rules.
#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub action: &'static str,
    pub root: i32,
    pub pids: Vec<i32>,
    /// Shown to people and stored in the audit log; never contains PIDs or command lines.
    pub reason: String,
    pub app: Option<String>,
    pub stuck: i64,
    pub zombie: i64,
}

impl Target {
    fn new(action: &'static str, root: i32, pids: Vec<i32>, reason: impl Into<String>) -> Self {
        Self {
            action,
            root,
            pids,
            reason: reason.into(),
            app: None,
            stuck: 0,
            zombie: 0,
        }
    }

    pub fn rss_bytes(&self, rows: &[ProcessRow]) -> i64 {
        rows.iter()
            .filter(|r| self.pids.contains(&r.pid))
            .map(|r| r.rss_bytes)
            .sum()
    }

    /// Kill the tree (or plan it when `dry`) and describe it as an audit record.
    pub fn run<F>(
        &self,
        dry: bool,
        killer: &mut dyn Killer,
        log: &mut dyn FnMut(&str),
        identities: &mut F,
    ) -> Option<Value>
    where
        F: FnMut() -> HashMap<i32, Identity>,
    {
        let logged = format!("{} [pid {}]", self.reason, self.root);
        let mut rec = kill_tree_with(&self.pids, &logged, dry, killer, log, identities)?;
        rec["action"] = json!(self.action);
        rec["reason"] = json!(self.reason);
        if self.stuck + self.zombie > 0 {
            rec["stuck"] = json!(self.stuck);
            rec["zombie"] = json!(self.zombie);
        }
        if let Some(app) = &self.app {
            rec["app"] = json!(app);
        }
        Some(rec)
    }
}

/// `simctl` commands wedged in uninterruptible sleep for more than two minutes.
pub fn find_stuck_simctl(rows: &[ProcessRow]) -> Vec<Target> {
    let (_, ch) = process_maps(rows);
    rows.iter()
        .filter(|r| {
            r.cmd.contains("/bin/simctl ")
                && r.cmd.trim_start().starts_with("/Library/Developer/")
                && r.etime_s > 120
                && (r.stat.starts_with('U') || r.stat.starts_with('?'))
        })
        .map(|r| {
            Target::new(
                "kill_stuck_simctl",
                r.pid,
                subtree(r.pid, &ch),
                format!("simctl stuck for {} min", r.etime_s / 60),
            )
        })
        .collect()
}

/// Simulators full of stuck or zombie processes, idle, and not running an app under test.
pub fn find_wedged_simulators(rows: &[ProcessRow], cfg: &Value) -> Vec<Target> {
    let (by, ch) = process_maps(rows);
    let threshold = cfg_i64(&cfg["actions"], &["simulator_stuck_threshold"], 5);
    let mut found = Vec::new();
    for root in rows
        .iter()
        .filter(|r| r.cmd.contains("launchd_sim") && r.cmd.contains("/CoreSimulator/Devices/"))
    {
        let pids = subtree(root.pid, &ch);
        let procs: Vec<&ProcessRow> = pids.iter().filter_map(|p| by.get(p)).collect();
        let stuck = procs.iter().filter(|p| p.stuck).count() as i64;
        let zombie = procs.iter().filter(|p| p.zombie).count() as i64;
        let maxcpu = procs.iter().map(|p| p.cpu).fold(0.0f64, f64::max);
        let custom = procs.iter().any(|p| {
            p.cmd.contains("/data/Containers/Bundle/Application/")
                || p.cmd.contains("BetterFit")
                || p.cmd.contains("XCTest")
                || p.cmd.contains("xctest")
                || p.cmd.contains("XCUI")
        });
        if stuck + zombie >= threshold && !custom && maxcpu < 2.0 {
            let mut target = Target::new(
                "kill_wedged_simulator",
                root.pid,
                pids,
                format!("Simulator with {stuck} stuck and {zombie} zombie processes"),
            );
            target.stuck = stuck;
            target.zombie = zombie;
            found.push(target);
        }
    }
    found
}

/// Agent Orchestrator chat hosts whose app has gone away, idle past the minimum age.
pub fn find_detached_ao_hosts(rows: &[ProcessRow], cfg: &Value) -> Vec<Target> {
    let (_, ch) = process_maps(rows);
    let min_age = cfg_i64(&cfg["actions"], &["detached_host_min_age_s"], 120);
    rows.iter()
        .filter(|r| {
            r.cmd.contains("ao-chat-host") && r.ppid == 1 && r.cpu < 0.5 && r.etime_s >= min_age
        })
        .map(|r| {
            Target::new(
                "kill_detached_ao_host",
                r.pid,
                subtree(r.pid, &ch),
                format!("AO chat host left behind, idle, running {}", r.etime),
            )
        })
        .collect()
}

/// Configured desktop apps that are open but using almost no CPU.
pub fn find_quiet_apps(rows: &[ProcessRow], cfg: &Value) -> Vec<Target> {
    let (by, ch) = process_maps(rows);
    let max_cpu = cfg_f64(&cfg["actions"], &["max_app_cpu"], 5.0);
    let mut found: Vec<Target> = Vec::new();
    for pattern in cfg["known_idle_apps"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str())
    {
        for root in rows.iter().filter(|r| r.cmd.starts_with(pattern)) {
            let pids = subtree(root.pid, &ch);
            let busiest = pids
                .iter()
                .filter_map(|p| by.get(p))
                .map(|p| p.cpu)
                .fold(0.0f64, f64::max);
            // A helper started by an app that is already listed goes away with that app.
            if busiest >= max_cpu || found.iter().any(|t| t.pids.contains(&root.pid)) {
                continue;
            }
            let app = pattern.rsplit('/').next().unwrap_or(pattern);
            let mut target = Target::new(
                "close_idle_app",
                root.pid,
                pids,
                format!("{app} is open but idle"),
            );
            target.app = Some(app.to_string());
            found.push(target);
        }
    }
    found
}

pub fn cleanup_stuck_simulators_with<F>(
    rows: &[ProcessRow],
    cfg: &Value,
    dry: bool,
    killer: &mut dyn Killer,
    log: &mut dyn FnMut(&str),
    identities: &mut F,
) -> Vec<Value>
where
    F: FnMut() -> HashMap<i32, Identity>,
{
    find_stuck_simctl(rows)
        .into_iter()
        .chain(find_wedged_simulators(rows, cfg))
        .filter_map(|t| t.run(dry, killer, log, identities))
        .collect()
}

pub fn cleanup_detached_ao_hosts(
    rows: &[ProcessRow],
    cfg: &Value,
    dry: bool,
    killer: &mut dyn Killer,
    log: &mut dyn FnMut(&str),
) -> Vec<Value> {
    cleanup_detached_with(rows, cfg, dry, killer, log, &mut identity_map)
}

pub fn cleanup_detached_with<F>(
    rows: &[ProcessRow],
    cfg: &Value,
    dry: bool,
    killer: &mut dyn Killer,
    log: &mut dyn FnMut(&str),
    identities: &mut F,
) -> Vec<Value>
where
    F: FnMut() -> HashMap<i32, Identity>,
{
    find_detached_ao_hosts(rows, cfg)
        .into_iter()
        .filter_map(|t| t.run(dry, killer, log, identities))
        .collect()
}

pub fn ao_age_minutes(activity: &Value) -> Option<f64> {
    let value = activity.get("lastActivityAt")?.as_str()?;
    crate::util::parse_iso_age_seconds(value).map(|s| s / 60.0)
}

pub fn idle_ao_threshold_minutes(level: &str, metrics: &Value, cfg: &Value) -> f64 {
    let free_pct = metrics["memory"]["free_pct"].as_f64().unwrap_or(100.0);
    let stuck = metrics["processes"]["stuck"].as_i64().unwrap_or(0);
    if level == "EMERGENCY" && (free_pct <= 5.0 || stuck >= 80) {
        cfg_f64(&cfg["actions"], &["idle_ao_emergency_minutes"], 10.0)
    } else {
        cfg_f64(&cfg["actions"], &["idle_ao_minutes"], 30.0)
    }
}

/// Plan idle AO session exits. `fetch` runs AO CLI subcommands; tests inject a fake.
pub fn plan_idle_ao_sessions(
    data: &[Value],
    level: &str,
    metrics: &Value,
    cfg: &Value,
) -> Vec<(String, f64)> {
    let min_age = idle_ao_threshold_minutes(level, metrics, cfg);
    let max_sessions = cfg_i64(&cfg["actions"], &["max_ao_exits_per_pass"], 6) as usize;
    let mut targets: Vec<(String, f64)> = Vec::new();
    for s in data {
        let activity = s.get("activity").cloned().unwrap_or(json!({}));
        if activity.get("state").and_then(|v| v.as_str()) != Some("idle") {
            continue;
        }
        if s.get("status").and_then(|v| v.as_str()) == Some("working") {
            continue;
        }
        if s.get("rssBytes").and_then(|v| v.as_i64()).unwrap_or(0) == 0
            && s.get("processCount").and_then(|v| v.as_i64()).unwrap_or(0) == 0
        {
            continue;
        }
        if let Some(age) = ao_age_minutes(&activity)
            && age >= min_age
            && let Some(id) = s.get("id").and_then(|v| v.as_str())
        {
            targets.push((id.to_string(), age));
        }
    }
    targets.sort_by(|a, b| b.1.total_cmp(&a.1));
    targets.truncate(max_sessions);
    targets
}

pub fn exit_idle_ao_sessions(
    metrics: &Value,
    level: &str,
    cfg: &Value,
    dry: bool,
    log: &mut dyn FnMut(&str),
) -> Vec<Value> {
    let ao_cli = crate::config::cfg_str(cfg, &["harnesses", "ao_cli"], "");
    let timeout = crate::config::cfg_f64(cfg, &["harnesses", "ao_timeout_s"], 10.0) as u64;
    if !std::path::Path::new(ao_cli).exists() {
        return Vec::new();
    }
    let out = run(&[ao_cli, "session", "top", "--json"], timeout + 10);
    if out.code != 0 {
        log(&format!(
            "AO session top failed: {}",
            crate::util::truncate(
                &if out.stderr.is_empty() {
                    out.stdout
                } else {
                    out.stderr
                },
                140
            )
        ));
        return Vec::new();
    }
    let parsed: Value = match serde_json::from_str(&out.stdout) {
        Ok(v) => v,
        Err(e) => {
            log(&format!("AO session top parse failed: {e}"));
            return Vec::new();
        }
    };
    let data = parsed
        .get("data")
        .and_then(|d| d.as_array())
        .cloned()
        .unwrap_or_default();
    let min_age = idle_ao_threshold_minutes(level, metrics, cfg);
    let mut actions = Vec::new();
    for (sid, age) in plan_idle_ao_sessions(&data, level, metrics, cfg) {
        if dry {
            log(&format!(
                "DRY-RUN would exit idle AO session {sid} (idle {age:.1}m)"
            ));
            continue;
        }
        match exit_ao_session(cfg, &sid, min_age) {
            Ok(rec) => {
                log(&format!("exited idle AO session {sid} (idle {age:.1}m)"));
                actions.push(rec);
            }
            Err(e) => log(&format!("AO session {sid} skipped: {e}")),
        }
    }
    actions
}

/// Ask AO to end one session, after checking with AO that it is still idle.
pub fn exit_ao_session(cfg: &Value, sid: &str, min_age: f64) -> Result<Value, String> {
    let ao_cli = crate::config::cfg_str(cfg, &["harnesses", "ao_cli"], "");
    let timeout = cfg_f64(cfg, &["harnesses", "ao_timeout_s"], 10.0) as u64;
    let got = run(&[ao_cli, "session", "get", sid, "--json"], timeout);
    if got.code != 0 {
        return Err("AO could not look up the session".into());
    }
    let parsed: Value =
        serde_json::from_str(&got.stdout).map_err(|e| format!("unreadable AO reply: {e}"))?;
    let session = &parsed["session"];
    let age = ao_age_minutes(&session["activity"]);
    if session["activity"]["state"].as_str() != Some("idle")
        || session["status"].as_str() == Some("working")
        || age.is_some_and(|a| a < min_age)
    {
        return Err("no longer idle".into());
    }
    let exited = run(
        &[ao_cli, "session", "exit-agent", sid, "--json"],
        timeout + 10,
    );
    if exited.code != 0 {
        return Err(format!(
            "AO refused: {}",
            crate::util::truncate(&exited.stderr, 120)
        ));
    }
    let idle = age.unwrap_or(min_age);
    Ok(json!({
        "action": "exit_idle_ao_session", "session": sid,
        "idle_minutes": (idle * 10.0).round() / 10.0,
        "reason": format!("AO session idle for {idle:.0} min"),
    }))
}

pub fn hid_idle_seconds() -> f64 {
    hid_idle_seconds_from(&run(&["ioreg", "-c", "IOHIDSystem"], 5).stdout)
}

pub fn hid_idle_seconds_from(text: &str) -> f64 {
    if let Some(idx) = text.find("\"HIDIdleTime\"") {
        let rest = &text[idx..];
        if let Some(eq) = rest.find('=') {
            let num: String = rest[eq + 1..]
                .chars()
                .skip_while(|c| c.is_whitespace())
                .take_while(|c| c.is_ascii_digit())
                .collect();
            if let Ok(v) = num.parse::<f64>() {
                return v / 1e9;
            }
        }
    }
    0.0
}

pub fn emergency_close_idle_apps(
    rows: &[ProcessRow],
    cfg: &Value,
    dry: bool,
    killer: &mut dyn Killer,
    log: &mut dyn FnMut(&str),
) -> Vec<Value> {
    emergency_close_with(
        rows,
        cfg,
        dry,
        killer,
        log,
        &mut identity_map,
        hid_idle_seconds(),
    )
}

pub fn emergency_close_with<F>(
    rows: &[ProcessRow],
    cfg: &Value,
    dry: bool,
    killer: &mut dyn Killer,
    log: &mut dyn FnMut(&str),
    identities: &mut F,
    hid_idle: f64,
) -> Vec<Value>
where
    F: FnMut() -> HashMap<i32, Identity>,
{
    let mut actions = Vec::new();
    // Fail closed: unreadable HID idle (0) means do not close apps.
    if !cfg_bool(&cfg["actions"], &["emergency_close_idle_apps"], true) {
        return actions;
    }
    if hid_idle < cfg_f64(&cfg["actions"], &["hid_idle_required_s"], 300.0) {
        return actions;
    }
    actions.extend(
        find_quiet_apps(rows, cfg)
            .into_iter()
            .filter_map(|t| t.run(dry, killer, log, identities)),
    );
    actions
}

pub fn run_actions(
    metrics: &Value,
    rows: &[ProcessRow],
    level: &str,
    cfg: &Value,
    dry: bool,
    log: &mut dyn FnMut(&str),
) -> Vec<Value> {
    let mut killer = OsKiller;
    run_actions_with(metrics, rows, level, cfg, dry, &mut killer, log)
}

pub fn run_actions_with(
    metrics: &Value,
    rows: &[ProcessRow],
    level: &str,
    cfg: &Value,
    dry: bool,
    killer: &mut dyn Killer,
    log: &mut dyn FnMut(&str),
) -> Vec<Value> {
    let mut actions = Vec::new();
    actions.extend(cleanup_stuck_simulators(rows, cfg, dry, killer, log));
    actions.extend(cleanup_detached_ao_hosts(rows, cfg, dry, killer, log));
    if level == "WARN" || level == "EMERGENCY" {
        // AO exits use the CLI, never raw kill; dry-run only logs the plan.
        if dry {
            let ao_cli = crate::config::cfg_str(cfg, &["harnesses", "ao_cli"], "");
            if std::path::Path::new(ao_cli).exists() {
                let timeout =
                    crate::config::cfg_f64(cfg, &["harnesses", "ao_timeout_s"], 10.0) as u64;
                let out = run(&[ao_cli, "session", "top", "--json"], timeout + 10);
                if out.code == 0
                    && let Ok(parsed) = serde_json::from_str::<Value>(&out.stdout)
                {
                    let data = parsed
                        .get("data")
                        .and_then(|d| d.as_array())
                        .cloned()
                        .unwrap_or_default();
                    for (sid, age) in plan_idle_ao_sessions(&data, level, metrics, cfg) {
                        log(&format!(
                            "DRY-RUN would exit idle AO session {sid} (idle {age:.1}m)"
                        ));
                        actions.push(json!({
                            "action": "exit_idle_ao_session", "session": sid, "dry_run": true,
                            "idle_minutes": (age * 10.0).round() / 10.0,
                            "reason": format!("AO session idle for {age:.0} min"),
                        }));
                    }
                }
            }
        } else {
            actions.extend(exit_idle_ao_sessions(metrics, level, cfg, dry, log));
        }
    }
    if level == "EMERGENCY" {
        actions.extend(emergency_close_idle_apps(rows, cfg, dry, killer, log));
    }
    actions
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collector::ProcessRow;
    use crate::config::default_config;

    fn row(pid: i32, ppid: i32, stat: &str, cmd: &str) -> ProcessRow {
        let mut r = ProcessRow::new(pid, ppid, 0.0, 10 * 1_048_576, "10:00", stat, cmd);
        r.etime_s = 600;
        r
    }

    struct FakeKiller {
        term: Vec<i32>,
        kill: Vec<i32>,
    }
    impl Killer for FakeKiller {
        fn term(&mut self, pid: i32) {
            self.term.push(pid);
        }
        fn kill(&mut self, pid: i32) {
            self.kill.push(pid);
        }
        fn sleep(&mut self, _secs: u64) {}
    }

    fn identities_for(pids: &[i32]) -> impl FnMut() -> HashMap<i32, Identity> {
        let map: HashMap<i32, Identity> = pids
            .iter()
            .map(|p| {
                (
                    *p,
                    Identity {
                        start: "start".into(),
                        cmd: "cmd".into(),
                    },
                )
            })
            .collect();
        move || map.clone()
    }

    #[test]
    fn wedged_simulator_dry_run_skips_custom_app() {
        let cfg = default_config();
        let mut rows = vec![row(
            100,
            1,
            "S",
            "launchd_sim /Users/x/CoreSimulator/Devices/A/data/var/run/launchd_bootstrap.plist",
        )];
        for i in 0..5 {
            rows.push(row(101 + i, 100, "U", "simruntime/daemon"));
        }
        rows.push(row(
            110,
            1,
            "S",
            "launchd_sim /Users/x/CoreSimulator/Devices/B/data/var/run/launchd_bootstrap.plist",
        ));
        for i in 0..5 {
            rows.push(row(111 + i, 110, "Z", "<defunct>"));
        }
        rows.push(row(
            116,
            110,
            "U",
            "/data/Containers/Bundle/Application/BetterFit.app/BetterFit",
        ));
        let mut killer = FakeKiller {
            term: vec![],
            kill: vec![],
        };
        let mut logs: Vec<String> = Vec::new();
        let pids: Vec<i32> = rows.iter().map(|r| r.pid).collect();
        let mut idents = identities_for(&pids);
        let acts = cleanup_stuck_simulators_with(
            &rows,
            &cfg,
            true,
            &mut killer,
            &mut |m: &str| logs.push(m.to_string()),
            &mut idents,
        );
        assert_eq!(acts.len(), 1);
        assert_eq!(acts[0]["action"], json!("kill_wedged_simulator"));
        assert!(logs.iter().any(|l| l.contains("DRY-RUN")));
        assert!(
            killer.term.is_empty() && killer.kill.is_empty(),
            "dry-run must never signal"
        );
    }

    #[test]
    fn stuck_simctl_dry_run() {
        let cfg = default_config();
        let mut r = row(
            200,
            1,
            "UN",
            "/Library/Developer/PrivateFrameworks/CoreSimulator.framework/Versions/A/Resources/bin/simctl delete ABC",
        );
        r.etime_s = 300;
        let rows = vec![r];
        let mut killer = FakeKiller {
            term: vec![],
            kill: vec![],
        };
        let mut idents = identities_for(&[200]);
        let acts =
            cleanup_stuck_simulators_with(&rows, &cfg, true, &mut killer, &mut |_| {}, &mut idents);
        assert_eq!(acts.len(), 1);
        assert_eq!(acts[0]["action"], json!("kill_stuck_simctl"));
    }

    #[test]
    fn protected_commands() {
        for cmd in [
            "-zsh",
            "/bin/zsh -l",
            "/bin/bash",
            "zsh -i",
            "/usr/sbin/sshd -i",
            "/System/Applications/Utilities/Terminal.app/Contents/MacOS/Terminal",
            "/Applications/Ghostty.app/Contents/MacOS/ghostty",
            "/sbin/launchd",
            "./target/debug/supadog-desktop",
            "/Users/x/.local/share/supadog/supadog serve",
            "tmux new -s main",
        ] {
            assert!(is_protected_command(cmd), "{cmd} must be protected");
        }
        for cmd in [
            "/bin/zsh -c npm run dev",
            "/bin/bash /tmp/build.sh",
            "bash -lc make",
            "launchd_sim /Users/x/Library/Developer/CoreSimulator/Devices/A/data",
            "node /app/server.js",
            "ao-chat-host abc",
        ] {
            assert!(!is_protected_command(cmd), "{cmd} should be allowed");
        }
    }

    #[test]
    fn a_shell_inside_a_matched_tree_is_left_alone() {
        let ids: HashMap<i32, Identity> = [(60, "ao-chat-host abc"), (61, "-zsh")]
            .into_iter()
            .map(|(pid, cmd)| {
                (
                    pid,
                    Identity {
                        start: "start".into(),
                        cmd: cmd.into(),
                    },
                )
            })
            .collect();
        let mut killer = FakeKiller {
            term: vec![],
            kill: vec![],
        };
        let rec = kill_tree_with(
            &[60, 61],
            "test",
            false,
            &mut killer,
            &mut |_| {},
            &mut || ids.clone(),
        )
        .unwrap();
        assert_eq!(rec["pid_count"], 1);
        assert_eq!(killer.term, vec![60]);
    }

    #[test]
    fn audit_reasons_carry_no_pids() {
        let rows = vec![row(4242, 1, "S", "ao-chat-host abc")];
        let mut idents = identities_for(&[4242]);
        let mut killer = FakeKiller {
            term: vec![],
            kill: vec![],
        };
        let recs = cleanup_detached_with(
            &rows,
            &default_config(),
            true,
            &mut killer,
            &mut |_| {},
            &mut idents,
        );
        assert!(!recs[0]["reason"].as_str().unwrap().contains("4242"));
    }

    #[test]
    fn identity_mismatch_skips_signal() {
        // Command changed since snapshot -> PID reuse must skip.
        let expected: HashMap<i32, Identity> = [(
            42,
            Identity {
                start: "s".into(),
                cmd: "old".into(),
            },
        )]
        .into_iter()
        .collect();
        let current: HashMap<i32, Identity> = [(
            42,
            Identity {
                start: "s".into(),
                cmd: "new".into(),
            },
        )]
        .into_iter()
        .collect();
        assert!(verify(&current, &expected).is_empty());
        let current_same: HashMap<i32, Identity> = [(
            42,
            Identity {
                start: "s".into(),
                cmd: "old".into(),
            },
        )]
        .into_iter()
        .collect();
        assert_eq!(verify(&current_same, &expected), vec![42]);
        // Start changed also skips.
        let current_start: HashMap<i32, Identity> = [(
            42,
            Identity {
                start: "other".into(),
                cmd: "old".into(),
            },
        )]
        .into_iter()
        .collect();
        assert!(verify(&current_start, &expected).is_empty());
    }

    #[test]
    fn detached_host_gates() {
        let cfg = default_config();
        let old = row(50, 1, "S", "ao-chat-host abc");
        let attached = row(51, 999, "S", "ao-chat-host abc");
        let rows = vec![old, attached];
        let mut killer = FakeKiller {
            term: vec![],
            kill: vec![],
        };
        let mut idents = identities_for(&[50, 51]);
        let acts = cleanup_detached_with(&rows, &cfg, true, &mut killer, &mut |_| {}, &mut idents);
        assert_eq!(acts.len(), 1);
        assert_eq!(acts[0]["action"], json!("kill_detached_ao_host"));
    }

    #[test]
    fn hid_fail_closed_and_idle_plan() {
        assert_eq!(hid_idle_seconds_from("no sensor here"), 0.0);
        assert!((hid_idle_seconds_from("\"HIDIdleTime\" = 600000000000") - 600.0).abs() < 0.01);
        let cfg = default_config();
        let metrics = json!({"memory": {"free_pct": 50.0}, "processes": {"stuck": 0}});
        let old = crate::util::iso_from_epoch(chrono_free_now_minus(3600.0));
        let data = vec![
            json!({"id": "s1", "status": "idle", "activity": {"state": "idle", "lastActivityAt": old}, "rssBytes": 1024, "processCount": 2}),
        ];
        let plan = plan_idle_ao_sessions(&data, "WARN", &metrics, &cfg);
        assert_eq!(plan.len(), 1);
        assert_eq!(plan[0].0, "s1");
    }

    fn chrono_free_now_minus(seconds: f64) -> f64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs_f64()
            - seconds
    }
}
