//! What ran in the past: once a minute, the programs that used the most and their largest
//! processes, for a week. Like [`crate::processes`], this stays on the machine: it is readable by
//! the user alone, shows no arguments, and is never served.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::Paths;
use crate::collector::ProcessRow;
use crate::processes::{Breakdown, Group, Process};
use crate::util::{ensure_dir, iso_from_epoch, set_file_mode};

/// Seconds between two records, and how long they are kept.
const STEP: i64 = 60;
const DAYS: i64 = 7;
/// How many of the largest programs are kept, by CPU and by memory each.
const PROGRAMS: usize = 10;
/// The same for the processes of each.
const PROCESSES: usize = 6;
/// The record nearest to a moment still describes it when it is this close, in seconds.
const NEAR: i64 = 90;

/// One process in a record: ID, name, CPU, megabytes, agent, and the agent's chat.
type Row = (i32, String, f64, f64, Option<String>, Option<String>);

#[derive(Serialize, Deserialize)]
struct Program {
    kind: String,
    id: String,
    title: String,
    harness: String,
    cpu: f64,
    mb: f64,
    count: usize,
    #[serde(default)]
    rows: Vec<Row>,
}

#[derive(Serialize, Deserialize)]
struct Record {
    at: i64,
    programs: Vec<Program>,
}

/// A process that ran in some stretch of time, with the most it used.
#[derive(Clone, Debug, PartialEq)]
pub struct PastProcess {
    pub pid: i32,
    pub name: String,
    pub cpu: f64,
    pub mb: f64,
    /// When it was last seen in that time.
    pub last: i64,
    pub agent: Option<String>,
    pub session: Option<String>,
}

/// A program that ran in some stretch of time, with the most it used.
#[derive(Clone, Debug, PartialEq)]
pub struct PastProgram {
    pub kind: String,
    pub id: String,
    pub title: String,
    pub harness: String,
    pub cpu: f64,
    pub mb: f64,
    /// The most processes it had at once.
    pub count: usize,
    pub last: i64,
    pub processes: Vec<PastProcess>,
}

/// What ran in some stretch of time.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Past {
    /// When recording started, as far as records are kept.
    pub since: Option<i64>,
    pub programs: Vec<PastProgram>,
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn folder(state_dir: &Path) -> PathBuf {
    state_dir.join("history")
}

/// One file for each day, in UTC.
fn day(at: i64) -> String {
    iso_from_epoch(at as f64)[..10].to_string() + ".jsonl"
}

fn tenth(v: f64) -> f64 {
    (v * 10.).round() / 10.
}

/// The places of the `top` largest by either measure, in their own order.
fn largest<T>(all: &[T], top: usize, measures: [&dyn Fn(&T) -> f64; 2]) -> Vec<usize> {
    let mut kept = HashSet::new();
    for measure in measures {
        let mut ranked: Vec<usize> = (0..all.len()).collect();
        ranked.sort_by(|a, b| measure(&all[*b]).total_cmp(&measure(&all[*a])));
        kept.extend(ranked.into_iter().take(top));
    }
    let mut kept: Vec<usize> = kept.into_iter().collect();
    kept.sort_unstable();
    kept
}

fn rows(group: &Group) -> Vec<Row> {
    let all = &group.processes;
    let parent = |p: &Process| all.iter().find(|q| q.pid == p.ppid);
    // The process that is the chat itself says which chats were open, however small it is.
    let leads = |p: &Process| {
        p.session.is_some() && parent(p).is_none_or(|above| above.session != p.session)
    };
    let big = largest(all, PROCESSES, [&|p| p.cpu, &|p| p.rss_mb]);
    all.iter()
        .enumerate()
        .filter(|(i, p)| {
            leads(p) || big.binary_search(i).is_ok() && (p.cpu >= 0.5 || p.rss_mb >= 30.)
        })
        .map(|(_, p)| {
            (
                p.pid,
                p.name.clone(),
                tenth(p.cpu),
                p.rss_mb.round(),
                p.agent.clone(),
                p.session.clone(),
            )
        })
        .collect()
}

fn programs(rows_now: &[ProcessRow], workloads: &[Value]) -> Vec<Program> {
    let breakdown = Breakdown::new(rows_now, workloads);
    let all: Vec<(&Value, &Group, f64, f64)> = workloads
        .iter()
        .zip(&breakdown.groups)
        .filter(|(_, group)| !group.processes.is_empty())
        .map(|(w, group)| {
            let (cpu, mb) = (group.total(|p| p.cpu), group.total(|p| p.rss_mb));
            (w, group, cpu, mb)
        })
        .collect();
    let text = |v: &Value| v.as_str().unwrap_or("").to_string();
    largest(&all, PROGRAMS, [&|p| p.2, &|p| p.3])
        .into_iter()
        .map(|i| {
            let (w, group, cpu, mb) = all[i];
            Program {
                kind: group.kind.clone(),
                id: group.id.clone(),
                title: text(&w["title"]),
                harness: text(&w["harness"]),
                cpu: tenth(cpu),
                mb: mb.round(),
                count: group.processes.len(),
                rows: rows(group),
            }
        })
        .collect()
}

/// Write down what runs now, unless somebody did within the last minute. `workloads` must still
/// carry their process IDs.
pub fn record(paths: &Paths, rows: &[ProcessRow], workloads: &Value) {
    let Some(workloads) = workloads.as_array().filter(|_| !rows.is_empty()) else {
        return;
    };
    // Losing a record is not worth failing the pass over.
    let _ = write(&paths.state_dir, now(), || programs(rows, workloads));
}

fn write(
    state_dir: &Path,
    at: i64,
    programs: impl FnOnce() -> Vec<Program>,
) -> std::io::Result<()> {
    let folder = folder(state_dir);
    let path = folder.join(day(at));
    let written = fs::metadata(&path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64);
    // Passes come every half minute, give or take a second.
    if written.is_some_and(|t| (0..STEP - 5).contains(&(at - t))) {
        return Ok(());
    }
    if written.is_none() {
        ensure_dir(&folder);
        forget(&folder, at);
    }
    let record = Record {
        at,
        programs: programs(),
    };
    let line = serde_json::to_string(&record)? + "\n";
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)?;
    set_file_mode(&path, 0o600);
    // In one piece: the watchdog and the window may both be writing.
    file.write_all(line.as_bytes())
}

/// Days on file, oldest first.
fn days(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| name.len() == 16 && name.ends_with(".jsonl"))
        .collect();
    names.sort_unstable();
    names
}

/// Delete days older than a week.
fn forget(folder: &Path, at: i64) {
    let oldest = day(at - DAYS * 86_400);
    for name in days(folder).into_iter().filter(|name| *name < oldest) {
        let _ = fs::remove_file(folder.join(name));
    }
}

fn read(path: &Path, mut each: impl FnMut(Record) -> bool) {
    let Ok(file) = fs::File::open(path) else {
        return;
    };
    for line in BufReader::new(file).lines().map_while(Result::ok) {
        // A line cut short by a crash says nothing about the others.
        if let Ok(record) = serde_json::from_str(&line)
            && !each(record)
        {
            return;
        }
    }
}

/// What ran from `from` until `to`. A stretch without a record takes the nearest one, if that is
/// close.
pub fn between(state_dir: &Path, from: i64, to: i64) -> Past {
    let folder = folder(state_dir);
    let days = days(&folder);
    let mut past = Past::default();
    if let Some(first) = days.first() {
        read(&folder.join(first), |record| {
            past.since = Some(record.at);
            false
        });
    }
    let (first, last) = (day(from - NEAR), day(to + NEAR));
    let middle = (from + to) / 2;
    let mut programs: BTreeMap<(String, String), PastProgram> = BTreeMap::new();
    let mut inside = false;
    let mut nearest: Option<Record> = None;
    for name in days.iter().filter(|name| **name >= first && **name <= last) {
        read(&folder.join(name), |record| {
            if (from..to).contains(&record.at) {
                inside = true;
                add(&mut programs, record);
            } else if (from - NEAR..to + NEAR).contains(&record.at) {
                let far = |r: &Record| (r.at - middle).abs();
                if nearest.as_ref().is_none_or(|n| far(&record) < far(n)) {
                    nearest = Some(record);
                }
            }
            true
        });
    }
    if !inside && let Some(record) = nearest {
        add(&mut programs, record);
    }
    past.programs = programs.into_values().collect();
    past
}

fn add(programs: &mut BTreeMap<(String, String), PastProgram>, record: Record) {
    for p in record.programs {
        let known = programs
            .entry((p.kind.clone(), p.id.clone()))
            .or_insert_with(|| PastProgram {
                kind: p.kind,
                id: p.id,
                title: String::new(),
                harness: p.harness,
                cpu: 0.,
                mb: 0.,
                count: 0,
                last: 0,
                processes: Vec::new(),
            });
        // Chats get their name after a while.
        known.title = p.title;
        known.cpu = known.cpu.max(p.cpu);
        known.mb = known.mb.max(p.mb);
        known.count = known.count.max(p.count);
        known.last = record.at;
        for (pid, name, cpu, mb, agent, session) in p.rows {
            // IDs are used again after a while, so the name has to match too.
            let same = |q: &&mut PastProcess| q.pid == pid && q.name == name;
            if let Some(q) = known.processes.iter_mut().find(same) {
                q.cpu = q.cpu.max(cpu);
                q.mb = q.mb.max(mb);
                q.last = record.at;
            } else {
                known.processes.push(PastProcess {
                    pid,
                    name,
                    cpu,
                    mb,
                    last: record.at,
                    agent,
                    session,
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const CHAT: &str = "3f0c2a10-5b7e-4c1d-9a2b-0123456789ab";
    const NOON: i64 = 1_798_804_800;

    fn rows_at(cpu: f64, server: &str) -> (Vec<ProcessRow>, Vec<Value>) {
        let row = |pid, ppid, cpu, mb: i64, cmd: &str| {
            ProcessRow::new(pid, ppid, cpu, mb * 1_048_576, "10:00", "S", cmd)
        };
        let rows = vec![
            row(10, 1, 0., 4, &format!("claude --session-id {CHAT}")),
            row(11, 10, cpu, 300, server),
            row(12, 10, 0., 2, "zsh"),
        ];
        let workloads = vec![json!({
            "kind": "chat", "id": "a", "title": "Fix it", "harness": "claude", "pids": [10, 11, 12],
        })];
        (rows, workloads)
    }

    fn put(dir: &Path, at: i64, cpu: f64, server: &str) {
        let (rows, workloads) = rows_at(cpu, server);
        write(dir, at, || programs(&rows, &workloads)).unwrap();
        // The next test record must not count as the same minute.
        let old = UNIX_EPOCH + std::time::Duration::from_secs(1);
        let file = fs::File::options()
            .append(true)
            .open(folder(dir).join(day(at)))
            .unwrap();
        file.set_modified(old).unwrap();
    }

    #[test]
    fn remembers_programs_processes_and_the_chat_behind_them() {
        let dir = tempfile::tempdir().unwrap();
        put(dir.path(), NOON, 20., "node vite.js --token=hunter2");
        put(dir.path(), NOON + 60, 80., "node vite.js --token=hunter2");
        put(dir.path(), NOON + 600, 5., "cargo build");

        let past = between(dir.path(), NOON, NOON + 120);
        assert_eq!(past.since, Some(NOON));
        let program = &past.programs[0];
        assert_eq!((program.title.as_str(), program.count), ("Fix it", 3));
        assert_eq!(
            (program.cpu, program.mb, program.last),
            (80., 306., NOON + 60)
        );
        // The shell is too small to matter. The chat itself always counts.
        let names: Vec<_> = program.processes.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["claude", "node vite.js"]);
        assert!(
            program
                .processes
                .iter()
                .all(|p| p.session.as_deref() == Some(CHAT))
        );

        // A moment between two records takes the nearest, but not one from another time.
        let near = between(dir.path(), NOON + 90, NOON + 92);
        assert_eq!(near.programs[0].cpu, 80.);
        assert!(
            between(dir.path(), NOON + 300, NOON + 302)
                .programs
                .is_empty()
        );

        let text = fs::read_to_string(folder(dir.path()).join(day(NOON))).unwrap();
        assert!(!text.contains("hunter2"), "arguments never reach the disk");
    }

    #[test]
    fn writes_once_a_minute_and_forgets_after_a_week() {
        let dir = tempfile::tempdir().unwrap();
        let (rows, workloads) = rows_at(1., "node vite.js");
        let real = now();
        for _ in 0..2 {
            write(dir.path(), real, || programs(&rows, &workloads)).unwrap();
        }
        let file = folder(dir.path()).join(day(real));
        assert_eq!(fs::read_to_string(&file).unwrap().lines().count(), 1);

        put(dir.path(), real - 8 * 86_400, 1., "node vite.js");
        put(dir.path(), real - 5 * 86_400, 1., "node vite.js");
        forget(&folder(dir.path()), real);
        assert_eq!(
            days(&folder(dir.path())),
            [day(real - 5 * 86_400), day(real)]
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&file).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }
}
