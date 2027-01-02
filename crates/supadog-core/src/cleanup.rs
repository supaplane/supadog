//! User-requested cleanup: list what can go, then act on exactly what the user picked.
//!
//! The watchdog plans and acts in one pass. A person looks at a list first and confirms later, so
//! [`clean`] takes the keys of the items they saw, scans again, and only touches items that are
//! still there and still match. Nothing outside that selection is ever signalled.

use std::collections::HashMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::actions::{
    Identity, Killer, OsKiller, Target, exit_ao_session, find_detached_ao_hosts, find_quiet_apps,
    find_stuck_simctl, find_wedged_simulators, identity_map, idle_ao_threshold_minutes,
    plan_idle_ao_sessions,
};
use crate::collector::{ProcessRow, classify, collect_metrics};
use crate::config::{Paths, cfg_f64, cfg_str};
use crate::inspector::idle_dev_servers;
use crate::util::{append_jsonl, append_log, now_iso, run};
use crate::watchdog::try_lock;

/// How sure supadog is that an item can go.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tier {
    /// Broken or abandoned; the watchdog would clean it on its own.
    Safe,
    /// Working but idle; only the user can say whether it is still wanted.
    Optional,
}

/// One thing the user can get rid of.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Candidate {
    /// Stable identity of the exact process or session, used to match it again at cleanup time.
    pub key: String,
    pub action: String,
    pub tier: Tier,
    pub title: String,
    pub detail: String,
    /// Button label: "Clean", "End chat", "Quit", or "Stop".
    pub verb: String,
    pub rss_mb: f64,
    pub processes: usize,
}

#[derive(Clone, Debug)]
enum Work {
    Kill(Target),
    Quit(Target),
    ExitAo { id: String, min_age: f64 },
}

#[derive(Clone, Debug)]
pub struct Item {
    pub candidate: Candidate,
    work: Work,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Done,
    /// The item changed since it was listed, so it was left alone.
    Skipped,
    Failed,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CleanResult {
    pub title: String,
    pub outcome: Outcome,
    pub detail: String,
    pub freed_mb: f64,
}

fn mb(bytes: i64) -> f64 {
    (bytes as f64 / 1_048_576.0 * 10.0).round() / 10.0
}

fn minutes(value: f64) -> String {
    if value < 90.0 {
        format!("{value:.0} min")
    } else if value < 48.0 * 60.0 {
        format!("{:.0} h", value / 60.0)
    } else {
        format!("{:.0} days", value / 1440.0)
    }
}

/// Everything [`scan`] looks at, gathered once per pass.
pub struct ScanInput<'a> {
    pub metrics: &'a Value,
    pub rows: &'a [ProcessRow],
    pub level: &'a str,
    /// Raw `ao session top` records.
    pub ao_sessions: &'a [Value],
    pub identities: &'a HashMap<i32, Identity>,
}

/// List what can be cleaned right now, broken things first, then by memory held.
pub fn scan(input: &ScanInput, cfg: &Value) -> Vec<Item> {
    let rows = input.rows;
    let mut items: Vec<Item> = Vec::new();
    let mut push = |tier: Tier, title: String, detail: String, verb: &str, work: Work| {
        let (key, action, rss, processes) = match &work {
            Work::Kill(t) | Work::Quit(t) => {
                // No start time means the process is already gone.
                let Some(identity) = input.identities.get(&t.root) else {
                    return;
                };
                (
                    format!("{}|{}|{}", t.action, t.root, identity.start),
                    t.action.to_string(),
                    mb(t.rss_bytes(rows)),
                    t.pids.len(),
                )
            }
            Work::ExitAo { id, .. } => {
                let session = input
                    .ao_sessions
                    .iter()
                    .find(|s| s["id"].as_str() == Some(id));
                (
                    format!("exit_idle_ao_session|{id}"),
                    "exit_idle_ao_session".to_string(),
                    mb(session.and_then(|s| s["rssBytes"].as_i64()).unwrap_or(0)),
                    session
                        .and_then(|s| s["processCount"].as_u64())
                        .unwrap_or(0) as usize,
                )
            }
        };
        items.push(Item {
            candidate: Candidate {
                key,
                action,
                tier,
                title,
                detail,
                verb: verb.to_string(),
                rss_mb: rss,
                processes,
            },
            work,
        });
    };

    for t in find_stuck_simctl(rows) {
        let detail = t.reason.clone();
        push(
            Tier::Safe,
            "Stuck simulator command".into(),
            detail,
            "Clean",
            Work::Kill(t),
        );
    }
    for t in find_wedged_simulators(rows, cfg) {
        let detail = format!("{} stuck, {} zombie processes", t.stuck, t.zombie);
        push(
            Tier::Safe,
            "Frozen iOS Simulator".into(),
            detail,
            "Clean",
            Work::Kill(t),
        );
    }
    for t in find_detached_ao_hosts(rows, cfg) {
        let age = rows
            .iter()
            .find(|r| r.pid == t.root)
            .map(|r| r.etime_s as f64 / 60.0)
            .unwrap_or(0.0);
        push(
            Tier::Safe,
            "Leftover AO chat host".into(),
            format!("Its app is gone. Running for {}", minutes(age)),
            "Clean",
            Work::Kill(t),
        );
    }

    let pressured = matches!(input.level, "WARN" | "EMERGENCY");
    let min_age = idle_ao_threshold_minutes(input.level, input.metrics, cfg);
    for (id, age) in plan_idle_ao_sessions(input.ao_sessions, input.level, input.metrics, cfg) {
        let name = input
            .ao_sessions
            .iter()
            .find(|s| s["id"].as_str() == Some(&id))
            .and_then(|s| {
                ["title", "name", "displayName"]
                    .iter()
                    .find_map(|k| s[*k].as_str().filter(|v| !v.is_empty()))
            })
            .unwrap_or(&id)
            .to_string();
        push(
            if pressured {
                Tier::Safe
            } else {
                Tier::Optional
            },
            crate::util::truncate(&name, 60),
            format!("AO chat, idle for {}", minutes(age)),
            "End chat",
            Work::ExitAo { id, min_age },
        );
    }
    // Docker runs as two matching processes. Only its window answers a quit request, so the
    // backend is listed only when the window is not there.
    let mut quiet = find_quiet_apps(rows, cfg);
    quiet.sort_by_key(|t| t.app.as_deref() == Some("com.docker.backend"));
    let mut listed: Vec<String> = Vec::new();
    for t in quiet {
        let title = app_title(t.app.as_deref().unwrap_or("App"));
        if listed.contains(&title) {
            continue;
        }
        listed.push(title);
        let app = t.app.clone().unwrap_or_else(|| "App".into());
        let detail = if app.to_ascii_lowercase().contains("docker") {
            "Open but quiet. Quitting stops its containers".to_string()
        } else {
            "Open but quiet".to_string()
        };
        push(
            Tier::Optional,
            app_title(&app),
            detail,
            "Quit",
            Work::Quit(t),
        );
    }
    for (t, detail) in idle_dev_servers(rows) {
        let title = t.app.clone().unwrap_or_else(|| "Dev server".into());
        push(Tier::Optional, title, detail, "Stop", Work::Kill(t));
    }

    items.sort_by(|a, b| {
        (a.candidate.tier == Tier::Optional)
            .cmp(&(b.candidate.tier == Tier::Optional))
            .then(b.candidate.rss_mb.total_cmp(&a.candidate.rss_mb))
    });
    items
}

fn app_title(name: &str) -> String {
    match name {
        "firefox" => "Firefox".into(),
        "com.docker.backend" | "Docker Desktop" => "Docker Desktop".into(),
        other => other.to_string(),
    }
}

/// Raw AO session records, or nothing when AO is missing or unreachable.
pub fn ao_sessions(cfg: &Value) -> Vec<Value> {
    let ao_cli = cfg_str(cfg, &["harnesses", "ao_cli"], "");
    if !std::path::Path::new(ao_cli).exists() {
        return Vec::new();
    }
    let timeout = cfg_f64(cfg, &["harnesses", "ao_timeout_s"], 10.0) as u64;
    let out = run(&[ao_cli, "session", "top", "--json"], timeout);
    serde_json::from_str::<Value>(&out.stdout)
        .ok()
        .and_then(|v| v["data"].as_array().cloned())
        .unwrap_or_default()
}

/// Scan this machine using metrics and processes the caller already collected.
pub fn scan_host(metrics: &Value, rows: &[ProcessRow], level: &str, cfg: &Value) -> Vec<Candidate> {
    scan(
        &ScanInput {
            metrics,
            rows,
            level,
            ao_sessions: &ao_sessions(cfg),
            identities: &identity_map(),
        },
        cfg,
    )
    .into_iter()
    .map(|i| i.candidate)
    .collect()
}

/// Describe an action record from a stored snapshot. Its key matches nothing live, so it can be
/// shown but never executed.
pub fn candidate_from_record(record: &Value, index: usize) -> Candidate {
    let action = record["action"].as_str().unwrap_or("cleanup");
    let (title, verb) = match action {
        "kill_stuck_simctl" => ("Stuck simulator command", "Clean"),
        "kill_wedged_simulator" => ("Frozen iOS Simulator", "Clean"),
        "kill_detached_ao_host" => ("Leftover AO chat host", "Clean"),
        "exit_idle_ao_session" => ("Idle AO chat", "End chat"),
        "close_idle_app" => ("Idle app", "Quit"),
        _ => ("Cleanup", "Clean"),
    };
    Candidate {
        key: format!("snapshot|{index}|{action}"),
        action: action.to_string(),
        tier: Tier::Safe,
        title: title.to_string(),
        detail: record["reason"].as_str().unwrap_or("").to_string(),
        verb: verb.to_string(),
        rss_mb: record["rss_mb"].as_f64().unwrap_or(0.0),
        processes: record["pid_count"].as_u64().unwrap_or(0) as usize,
    }
}

/// The machine as cleanup sees it. Tests supply a fake so no real process is ever signalled.
pub trait Host {
    fn scan(&mut self) -> Vec<Item>;
    fn identities(&mut self) -> HashMap<i32, Identity>;
    fn killer(&mut self) -> &mut dyn Killer;
    /// Ask an app to quit the way a user would. Returns whether the request was delivered.
    fn quit_app(&mut self, pid: i32) -> bool;
    fn exit_ao(&mut self, id: &str, min_age: f64) -> Result<Value, String>;
}

/// Run the selected items and return one result per key plus the audit records.
pub fn clean_with(
    selected: &[Candidate],
    host: &mut dyn Host,
    log: &mut dyn FnMut(&str),
) -> (Vec<CleanResult>, Vec<Value>) {
    let fresh = host.scan();
    let mut results = Vec::new();
    let mut records = Vec::new();
    for wanted in selected {
        let result = |outcome: Outcome, detail: &str| CleanResult {
            title: wanted.title.clone(),
            outcome,
            detail: detail.to_string(),
            freed_mb: 0.0,
        };
        let Some(item) = fresh.iter().find(|i| i.candidate.key == wanted.key) else {
            results.push(result(
                Outcome::Skipped,
                "Already gone or no longer idle, so it was left alone",
            ));
            continue;
        };
        let done = match &item.work {
            Work::Kill(target) => run_kill(target, host, log),
            Work::Quit(target) => run_quit(target, host, log),
            Work::ExitAo { id, min_age } => host.exit_ao(id, *min_age),
        };
        match done {
            Ok(record) => {
                log(&format!("user cleanup: {} done", item.candidate.title));
                records.push(record);
                results.push(CleanResult {
                    freed_mb: item.candidate.rss_mb,
                    ..result(Outcome::Done, "")
                });
            }
            Err(message) => {
                log(&format!(
                    "user cleanup: {} failed: {message}",
                    item.candidate.title
                ));
                results.push(result(Outcome::Failed, &message));
            }
        }
    }
    (results, records)
}

/// Lets `Target::run` borrow the killer and the identity source from one host in turn.
fn run_kill(
    target: &Target,
    host: &mut dyn Host,
    log: &mut dyn FnMut(&str),
) -> Result<Value, String> {
    let host = std::cell::RefCell::new(host);
    struct Via<'a, 'b>(&'a std::cell::RefCell<&'b mut dyn Host>);
    impl Killer for Via<'_, '_> {
        fn term(&mut self, pid: i32) {
            self.0.borrow_mut().killer().term(pid);
        }
        fn kill(&mut self, pid: i32) {
            self.0.borrow_mut().killer().kill(pid);
        }
        fn sleep(&mut self, secs: u64) {
            self.0.borrow_mut().killer().sleep(secs);
        }
    }
    let mut killer = Via(&host);
    let mut identities = || host.borrow_mut().identities();
    target
        .run(false, &mut killer, log, &mut identities)
        .ok_or_else(|| "It changed while supadog was checking it".to_string())
}

fn run_quit(
    target: &Target,
    host: &mut dyn Host,
    log: &mut dyn FnMut(&str),
) -> Result<Value, String> {
    let app = target.app.as_deref().unwrap_or("app");
    let Some(before) = host.identities().get(&target.root).cloned() else {
        return Err("It already closed".into());
    };
    if !host.quit_app(target.root) {
        return Err("macOS did not deliver the quit request".into());
    }
    log(&format!("asked {app} to quit [pid {}]", target.root));
    for _ in 0..10 {
        host.killer().sleep(1);
        if host.identities().get(&target.root) != Some(&before) {
            return Ok(json!({
                "action": "quit_app", "app": app, "pid_count": target.pids.len(),
                "reason": format!("{app} quit on request"),
            }));
        }
    }
    // Never force a user's app closed: it may be waiting on an unsaved document.
    Err("Still open. It may be asking you about unsaved work".into())
}

struct LiveHost<'a> {
    cfg: &'a Value,
    killer: OsKiller,
    quit: &'a dyn Fn(i32) -> bool,
}

impl Host for LiveHost<'_> {
    fn scan(&mut self) -> Vec<Item> {
        let (metrics, rows) = collect_metrics();
        let (level, _) = classify(&metrics, self.cfg);
        scan(
            &ScanInput {
                metrics: &metrics,
                rows: &rows,
                level: &level,
                ao_sessions: &ao_sessions(self.cfg),
                identities: &identity_map(),
            },
            self.cfg,
        )
    }
    fn identities(&mut self) -> HashMap<i32, Identity> {
        identity_map()
    }
    fn killer(&mut self) -> &mut dyn Killer {
        &mut self.killer
    }
    fn quit_app(&mut self, pid: i32) -> bool {
        (self.quit)(pid)
    }
    fn exit_ao(&mut self, id: &str, min_age: f64) -> Result<Value, String> {
        exit_ao_session(self.cfg, id, min_age)
    }
}

/// Clean exactly the selected items on this machine.
///
/// Waits briefly for a running watchdog pass, and reports an error instead of claiming success
/// when it cannot get the lock.
pub fn clean(
    selected: &[Candidate],
    cfg: &Value,
    paths: &Paths,
    quit: &dyn Fn(i32) -> bool,
) -> Result<Vec<CleanResult>, String> {
    let lock = (0..40)
        .find_map(|attempt| {
            if attempt > 0 {
                std::thread::sleep(Duration::from_millis(250));
            }
            try_lock(paths)
        })
        .ok_or("The watchdog is in the middle of a check. Nothing was changed; try again")?;
    let mut host = LiveHost {
        cfg,
        killer: OsKiller,
        quit,
    };
    let mut log = |m: &str| append_log(&paths.log_file, m, false);
    let (results, records) = clean_with(selected, &mut host, &mut log);
    for mut record in records {
        record["observed_at"] = json!(now_iso());
        record["requested_by"] = json!("user");
        append_jsonl(&paths.audit_file, &record);
    }
    drop(lock);
    Ok(results)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::default_config;

    fn row(pid: i32, ppid: i32, cmd: &str) -> ProcessRow {
        let mut r = ProcessRow::new(pid, ppid, 0.0, 100 * 1_048_576, "10:00", "S", cmd);
        r.etime_s = 7200;
        r
    }

    fn identities(rows: &[ProcessRow], start: &str) -> HashMap<i32, Identity> {
        rows.iter()
            .map(|r| {
                (
                    r.pid,
                    Identity {
                        start: start.into(),
                        cmd: r.cmd.clone(),
                    },
                )
            })
            .collect()
    }

    fn items(rows: &[ProcessRow], start: &str, ao: &[Value], level: &str) -> Vec<Item> {
        scan(
            &ScanInput {
                metrics: &json!({"memory": {"free_pct": 50.0}, "processes": {"stuck": 0}}),
                rows,
                level,
                ao_sessions: ao,
                identities: &identities(rows, start),
            },
            &default_config(),
        )
    }

    fn candidates(rows: &[ProcessRow]) -> Vec<Candidate> {
        items(rows, "mon", &[], "OK")
            .into_iter()
            .map(|i| i.candidate)
            .collect()
    }

    const CHROME: &str = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";

    /// Processes disappear when terminated, except those listed as stubborn.
    struct FakeHost {
        rows: Vec<ProcessRow>,
        start: String,
        stubborn: Vec<i32>,
        signalled: Vec<i32>,
        quits: Vec<i32>,
        ao: Vec<Value>,
        exited: Vec<String>,
    }

    impl FakeHost {
        fn new(rows: Vec<ProcessRow>) -> Self {
            Self {
                rows,
                start: "mon".into(),
                stubborn: vec![],
                signalled: vec![],
                quits: vec![],
                ao: vec![],
                exited: vec![],
            }
        }
        fn end(&mut self, pid: i32) {
            if !self.stubborn.contains(&pid) {
                self.rows.retain(|r| r.pid != pid);
            }
        }
    }

    impl Killer for FakeHost {
        fn term(&mut self, pid: i32) {
            self.signalled.push(pid);
            self.end(pid);
        }
        fn kill(&mut self, pid: i32) {
            self.signalled.push(pid);
        }
        fn sleep(&mut self, _secs: u64) {}
    }

    impl Host for FakeHost {
        fn scan(&mut self) -> Vec<Item> {
            items(&self.rows, &self.start, &self.ao, "OK")
        }
        fn identities(&mut self) -> HashMap<i32, Identity> {
            identities(&self.rows, &self.start)
        }
        fn killer(&mut self) -> &mut dyn Killer {
            self
        }
        fn quit_app(&mut self, pid: i32) -> bool {
            self.quits.push(pid);
            self.end(pid);
            true
        }
        fn exit_ao(&mut self, id: &str, _min_age: f64) -> Result<Value, String> {
            self.exited.push(id.to_string());
            Ok(json!({"action": "exit_idle_ao_session"}))
        }
    }

    fn run(selected: &[Candidate], host: &mut FakeHost) -> Vec<CleanResult> {
        clean_with(selected, host, &mut |_| {}).0
    }

    #[test]
    fn broken_items_come_first_and_apps_are_optional() {
        let found = candidates(&[row(10, 1, CHROME), row(20, 1, "ao-chat-host abc")]);
        assert_eq!(found.len(), 2);
        assert_eq!(
            (found[0].title.as_str(), found[0].tier),
            ("Leftover AO chat host", Tier::Safe)
        );
        assert_eq!(
            (found[1].verb.as_str(), found[1].tier),
            ("Quit", Tier::Optional)
        );
        assert_eq!(found[1].rss_mb, 100.0);
    }

    #[test]
    fn only_the_selected_item_is_touched() {
        let rows = vec![
            row(20, 1, "ao-chat-host one"),
            row(21, 20, "node child"),
            row(30, 1, "ao-chat-host two"),
            row(10, 1, CHROME),
        ];
        let picked: Vec<Candidate> = candidates(&rows)
            .into_iter()
            .filter(|c| c.key.contains("|20|"))
            .collect();
        assert_eq!(picked.len(), 1);
        let mut host = FakeHost::new(rows);
        let results = run(&picked, &mut host);
        assert_eq!(results[0].outcome, Outcome::Done);
        assert_eq!(results[0].freed_mb, 200.0);
        host.signalled.sort();
        assert_eq!(host.signalled, vec![20, 21]);
        assert!(host.quits.is_empty());
    }

    #[test]
    fn a_reused_pid_is_skipped() {
        let rows = vec![row(20, 1, "ao-chat-host one")];
        let picked = candidates(&rows);
        let mut host = FakeHost::new(rows);
        host.start = "tue".into(); // same PID, different process
        let results = run(&picked, &mut host);
        assert_eq!(results[0].outcome, Outcome::Skipped);
        assert!(host.signalled.is_empty());
    }

    #[test]
    fn snapshot_records_can_be_shown_but_never_executed() {
        let shown = candidate_from_record(
            &json!({"action": "kill_detached_ao_host", "reason": "left behind"}),
            0,
        );
        assert_eq!(shown.title, "Leftover AO chat host");
        let mut host = FakeHost::new(vec![row(20, 1, "ao-chat-host one")]);
        assert_eq!(run(&[shown], &mut host)[0].outcome, Outcome::Skipped);
        assert!(host.signalled.is_empty());
    }

    #[test]
    fn apps_are_asked_to_quit_and_never_forced() {
        let rows = vec![row(10, 1, CHROME)];
        let picked = candidates(&rows);
        let mut host = FakeHost::new(rows.clone());
        assert_eq!(run(&picked, &mut host)[0].outcome, Outcome::Done);
        assert_eq!((host.quits.len(), host.signalled.len()), (1, 0));

        let mut host = FakeHost::new(rows);
        host.stubborn = vec![10];
        let results = run(&picked, &mut host);
        assert_eq!(results[0].outcome, Outcome::Failed);
        assert_eq!(results[0].freed_mb, 0.0);
        assert!(
            host.signalled.is_empty(),
            "an app must never be force-killed"
        );
    }

    #[test]
    fn idle_ao_chats_are_optional_until_memory_is_low() {
        let old = crate::util::iso_from_epoch(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs_f64()
                - 3600.0,
        );
        let ao = vec![json!({
            "id": "s1", "title": "Fix login", "status": "idle", "rssBytes": 52428800, "processCount": 3,
            "activity": {"state": "idle", "lastActivityAt": old},
        })];
        let calm = items(&[], "mon", &ao, "OK");
        assert_eq!(calm[0].candidate.title, "Fix login");
        assert_eq!(calm[0].candidate.tier, Tier::Optional);
        assert_eq!(items(&[], "mon", &ao, "WARN")[0].candidate.tier, Tier::Safe);

        let mut host = FakeHost::new(vec![]);
        host.ao = ao;
        let picked = vec![calm[0].candidate.clone()];
        assert_eq!(run(&picked, &mut host)[0].outcome, Outcome::Done);
        assert_eq!(host.exited, vec!["s1"]);
    }

    #[test]
    fn a_busy_lock_is_an_error_not_a_success() {
        let dir = crate::config::tempfile_dir::TempDir::new();
        let paths = crate::config::paths_in(&dir.path);
        let _held = try_lock(&paths).unwrap();
        assert!(try_lock(&paths).is_none());
    }
}
