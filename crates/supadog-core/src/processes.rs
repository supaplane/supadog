//! Which processes a program or chat is made of, and what each of them uses. This stays on the
//! machine and in memory: nothing here goes into a snapshot or over the network.

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::collector::ProcessRow;
use crate::util::run;

/// One process, without its arguments: those can hold secrets.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Process {
    pub pid: i32,
    pub ppid: i32,
    pub name: String,
    pub cpu: f64,
    pub rss_mb: f64,
    /// Seconds since it started.
    pub age: i64,
    pub stuck: bool,
    pub zombie: bool,
    /// The coding agent that runs it, if one does: it is one, or descends from one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// That agent's own ID for the chat, when its command line says so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
}

/// The processes of one program or chat.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Group {
    pub kind: String,
    pub id: String,
    pub processes: Vec<Process>,
}

impl Group {
    pub fn total(&self, value: impl Fn(&Process) -> f64) -> f64 {
        self.processes.iter().map(value).sum()
    }

    /// The `top` processes with the largest value and the parents that lead to them, parents
    /// first, each with how deep it sits. Then what is left out: how many, and their sum.
    pub fn tree(
        &self,
        top: usize,
        value: impl Fn(&Process) -> f64,
    ) -> (Vec<(usize, &Process)>, usize, f64) {
        let by: HashMap<i32, &Process> = self.processes.iter().map(|p| (p.pid, p)).collect();
        let mut ranked: Vec<&Process> = self.processes.iter().collect();
        ranked.sort_by(|a, b| value(b).total_cmp(&value(a)).then(a.pid.cmp(&b.pid)));
        let mut kept = HashSet::new();
        for process in ranked.iter().take(top) {
            let mut at = Some(*process);
            while let Some(p) = at.filter(|p| kept.insert(p.pid)) {
                at = by.get(&p.ppid).copied();
            }
        }
        // Brothers stand in order of everything below them, not only of themselves.
        let mut weight: HashMap<i32, f64> = HashMap::new();
        for process in &self.processes {
            let (mut at, mut seen) = (Some(process), HashSet::new());
            while let Some(p) = at.filter(|p| seen.insert(p.pid)) {
                *weight.entry(p.pid).or_default() += value(process);
                at = by.get(&p.ppid).copied();
            }
        }
        ranked.sort_by(|a, b| weight[&b.pid].total_cmp(&weight[&a.pid]));
        let mut children: HashMap<i32, Vec<&Process>> = HashMap::new();
        let mut roots = Vec::new();
        for &p in ranked.iter().filter(|p| kept.contains(&p.pid)) {
            if p.ppid != p.pid && by.contains_key(&p.ppid) {
                children.entry(p.ppid).or_default().push(p);
            } else {
                roots.push(p);
            }
        }
        let mut stack: Vec<_> = roots.into_iter().rev().map(|p| (0, p)).collect();
        let mut out = Vec::with_capacity(kept.len());
        while let Some((depth, p)) = stack.pop() {
            out.push((depth, p));
            let below = children.remove(&p.pid).unwrap_or_default();
            stack.extend(below.into_iter().rev().map(|child| (depth + 1, child)));
        }
        let left = ranked.iter().filter(|p| !kept.contains(&p.pid));
        let (count, sum) = left.fold((0, 0.), |(n, sum), p| (n + 1, sum + value(p)));
        (out, count, sum)
    }
}

/// Every program and chat with its processes.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Breakdown {
    pub groups: Vec<Group>,
}

impl Breakdown {
    /// `workloads` must still carry their process IDs.
    pub fn new(rows: &[ProcessRow], workloads: &[Value]) -> Self {
        let by: HashMap<i32, &ProcessRow> = rows.iter().map(|r| (r.pid, r)).collect();
        let agents = agents(rows);
        let text = |v: &Value| v.as_str().unwrap_or("").to_string();
        let groups = workloads.iter().map(|w| Group {
            kind: text(&w["kind"]),
            id: text(&w["id"]),
            processes: w["pids"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|pid| by.get(&(pid.as_i64()? as i32)))
                .map(|row| Process::new(row, &agents))
                .collect(),
        });
        Self {
            groups: groups.collect(),
        }
    }

    pub fn group(&self, kind: &str, id: &str) -> Option<&Group> {
        self.groups.iter().find(|g| g.kind == kind && g.id == id)
    }

    /// New readings of the same machine. A process that started since joins the group of its
    /// nearest known parent; one without such a parent waits for the next full look.
    pub fn refresh(&mut self, rows: &[ProcessRow]) {
        let parents: HashMap<i32, i32> = rows.iter().map(|r| (r.pid, r.ppid)).collect();
        let agents = agents(rows);
        let mut member = HashMap::new();
        for (i, group) in self.groups.iter_mut().enumerate() {
            for process in group.processes.drain(..) {
                member.insert(process.pid, i);
            }
        }
        for row in rows {
            let mut at = row.pid;
            let mut seen = HashSet::new();
            let home = loop {
                if let Some(i) = member.get(&at) {
                    break Some(*i);
                }
                match parents.get(&at) {
                    // Everything descends from process 1, so that says nothing.
                    Some(&parent) if parent > 1 && seen.insert(at) => at = parent,
                    _ => break None,
                }
            };
            if let Some(i) = home {
                self.groups[i].processes.push(Process::new(row, &agents));
            }
        }
    }
}

impl Process {
    fn new(row: &ProcessRow, agents: &HashMap<i32, Agent>) -> Self {
        let (agent, session) = agents.get(&row.pid).cloned().unzip();
        Self {
            pid: row.pid,
            ppid: row.ppid,
            name: process_name(&row.cmd),
            cpu: row.cpu,
            rss_mb: row.rss_bytes as f64 / 1_048_576.0,
            age: row.etime_s,
            stuck: row.stuck,
            zombie: row.zombie,
            agent: agent.map(Into::into),
            session: session.flatten(),
        }
    }
}

/// Coding agents that run as a program of this name.
const AGENTS: [&str; 9] = [
    "claude",
    "codex",
    "opencode",
    "muse",
    "gemini",
    "amp",
    "grok",
    "copilot",
    "cursor-agent",
];

/// A coding agent, and its own ID for the chat.
type Agent = (&'static str, Option<String>);

/// The agent each process is or descends from. The nearest one counts.
fn agents(rows: &[ProcessRow]) -> HashMap<i32, Agent> {
    let parents: HashMap<i32, i32> = rows.iter().map(|r| (r.pid, r.ppid)).collect();
    let mut known: HashMap<i32, Agent> = rows
        .iter()
        .filter_map(|row| {
            let name = process_name(&row.cmd);
            let agent = AGENTS.iter().find(|agent| **agent == name)?;
            Some((row.pid, (*agent, chat_id(&row.cmd))))
        })
        .collect();
    if known.is_empty() {
        return known;
    }
    for row in rows {
        let (mut path, mut at) = (vec![row.pid], row.pid);
        let found = loop {
            if let Some(agent) = known.get(&at) {
                break Some(agent.clone());
            }
            match parents.get(&at) {
                Some(&parent) if parent > 1 && !path.contains(&parent) => {
                    path.push(parent);
                    at = parent;
                }
                _ => break None,
            }
        };
        if let Some(agent) = found {
            known.extend(path.into_iter().map(|pid| (pid, agent.clone())));
        }
    }
    known
}

/// The chat an agent's command line names. Only takes what has the shape of an ID, so nothing
/// else an argument may hold can end up here.
fn chat_id(cmd: &str) -> Option<String> {
    let is_id = |word: &str| {
        let uuid = word.len() == 36
            && word.bytes().enumerate().all(|(i, b)| match i {
                8 | 13 | 18 | 23 => b == b'-',
                _ => b.is_ascii_hexdigit(),
            });
        let opencode = word.len() == 30
            && word
                .strip_prefix("ses_")
                .is_some_and(|rest| rest.bytes().all(|b| b.is_ascii_alphanumeric()));
        uuid || opencode
    };
    let words: Vec<&str> = cmd.split([' ', '=']).collect();
    words
        .windows(2)
        .find(|pair| {
            matches!(
                pair[0],
                "--session-id" | "--resume" | "-r" | "resume" | "--session" | "-s"
            ) && is_id(pair[1])
        })
        .map(|pair| pair[1].to_string())
}

const INTERPRETERS: [&str; 7] = ["node", "python", "python3", "ruby", "bun", "deno", "Python"];
/// Script names that say nothing without their folder.
const GENERIC: [&str; 5] = ["index", "main", "cli", "server", "bin"];

/// A short name for a process. Shows the script an interpreter runs, and no other argument.
pub fn process_name(cmd: &str) -> String {
    let base = |path: &str| path.rsplit('/').next().unwrap_or(path).to_string();
    // Names of helpers inside an app may hold spaces.
    let program = cmd.split(" -").next().unwrap_or(cmd);
    let program = program.split(" /").next().unwrap_or(program);
    if program.starts_with('/')
        && let Some((_, name)) = program.rsplit_once("/Contents/MacOS/")
    {
        return name.trim().to_string();
    }
    let mut words = cmd.split_whitespace();
    let first = words.next().unwrap_or("");
    let name = base(first)
        .trim_start_matches('-')
        .trim_matches(['(', ')', ':'])
        .to_string();
    if !INTERPRETERS.contains(&name.as_str()) {
        return if name.is_empty() {
            "unknown".into()
        } else {
            name
        };
    }
    // Code given on the command line is not a script name.
    let script = words
        .find(|w| !w.starts_with('-') || matches!(*w, "-e" | "-c" | "-p" | "-m" | "--eval"))
        .filter(|w| !w.starts_with('-'));
    let is_script = |w: &&str| {
        w.starts_with('/')
            || [".js", ".mjs", ".cjs", ".ts", ".py", ".rb"]
                .iter()
                .any(|end| w.ends_with(end))
    };
    let Some(script) = script.filter(is_script) else {
        return name;
    };
    let file = base(script);
    let stem = file.split('.').next().unwrap_or("");
    let folder = script.rsplit('/').skip(1).find(|part| {
        !matches!(
            *part,
            "" | "." | ".." | "dist" | "bin" | "lib" | "src" | "build" | "out"
        )
    });
    match folder {
        Some(folder) if GENERIC.contains(&stem) => format!("{name} {folder}/{file}"),
        _ => format!("{name} {file}"),
    }
}

/// Bytes each process received and sent, since it opened the connections it has now.
#[derive(Clone, Debug)]
pub struct NetTotals {
    at: Instant,
    bytes: HashMap<i32, (u64, u64)>,
}

/// Bytes per second, down and up.
pub type NetRates = HashMap<i32, (f32, f32)>;

impl NetTotals {
    /// Reads macOS's own network statistics. There is no such list on other systems.
    pub fn read() -> Option<Self> {
        if !cfg!(target_os = "macos") {
            return None;
        }
        let out = run(
            &[
                "/usr/bin/nettop",
                "-P",
                "-n",
                "-x",
                "-L",
                "1",
                "-J",
                "bytes_in,bytes_out",
            ],
            10,
        );
        (out.code == 0).then(|| Self {
            at: Instant::now(),
            bytes: parse_nettop(&out.stdout),
        })
    }

    /// The rate since an earlier reading. A process that closed connections counts as quiet, not
    /// as negative.
    pub fn since(&self, before: &Self) -> NetRates {
        let seconds = self.at.duration_since(before.at).as_secs_f32().max(0.1);
        self.bytes
            .iter()
            .filter_map(|(pid, now)| {
                let was = before.bytes.get(pid)?;
                let rate = |now: u64, was: u64| now.saturating_sub(was) as f32 / seconds;
                let both = (rate(now.0, was.0), rate(now.1, was.1));
                (both.0 + both.1 > 0.).then_some((*pid, both))
            })
            .collect()
    }
}

/// Lines such as `Google Chrome H.4711,1200,340,`.
fn parse_nettop(text: &str) -> HashMap<i32, (u64, u64)> {
    text.lines()
        .filter_map(|line| {
            let mut fields = line.trim_end_matches(',').rsplitn(3, ',');
            let up = fields.next()?.parse().ok()?;
            let down = fields.next()?.parse().ok()?;
            let pid = fields.next()?.rsplit_once('.')?.1.parse().ok()?;
            Some((pid, (down, up)))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn row(pid: i32, ppid: i32, rss_mb: i64, cmd: &str) -> ProcessRow {
        ProcessRow::new(pid, ppid, 0.0, rss_mb * 1_048_576, "10:00", "S", cmd)
    }

    fn pids(group: &Group) -> Vec<i32> {
        group.processes.iter().map(|p| p.pid).collect()
    }

    #[test]
    fn names_never_show_arguments() {
        let chrome = "/Applications/Google Chrome.app/Contents/Frameworks/X.framework/Helpers/Google Chrome Helper (Renderer).app/Contents/MacOS/Google Chrome Helper (Renderer) --type=renderer --token=hunter2";
        for (cmd, name) in [
            (chrome, "Google Chrome Helper (Renderer)"),
            (
                "/opt/homebrew/bin/node /x/node_modules/vite/bin/vite.js --port 1",
                "node vite.js",
            ),
            (
                "node /x/node_modules/next/dist/bin/cli.js",
                "node next/cli.js",
            ),
            ("node -e fetch('/secret')", "node"),
            ("node --inspect ./server.js", "node server.js"),
            ("python3 -c print(1)", "python3"),
            ("python3 -m http.server", "python3"),
            ("claude --resume abc sk-secret", "claude"),
            ("-zsh", "zsh"),
            ("(node)", "node"),
            ("/usr/sbin/cfprefsd agent", "cfprefsd"),
            ("", "unknown"),
        ] {
            assert_eq!(process_name(cmd), name, "{cmd}");
        }
    }

    #[test]
    fn processes_know_the_chat_that_runs_them() {
        const ID: &str = "3f0c2a10-5b7e-4c1d-9a2b-0123456789ab";
        let rows = [
            row(1, 0, 1, "launchd"),
            row(5, 1, 1, "node server.mjs"),
            row(10, 5, 5, &format!("claude --session-id {ID} --model x")),
            row(11, 10, 5, "zsh -c secret"),
            row(12, 11, 5, "node /x/vite.js"),
            row(20, 5, 5, "codex app-server"),
            row(21, 20, 5, "cargo build"),
            row(30, 11, 5, "claude --resume=not-an-id"),
        ];
        let found = agents(&rows);
        let chat = ("claude", Some(ID.to_string()));
        for pid in [10, 11, 12] {
            assert_eq!(found[&pid], chat);
        }
        assert_eq!(found[&21], ("codex", None));
        assert_eq!(found[&30], ("claude", None), "the nearest agent counts");
        assert!(!found.contains_key(&5) && !found.contains_key(&1));
        assert_eq!(
            chat_id("claude --resume sk-ant-0123456789-abcdefghijklmnop"),
            None
        );
        assert_eq!(chat_id(&format!("claude -p {ID}")), None);
        assert_eq!(
            chat_id("opencode -s ses_0123456789abcdefghijABCDEF").as_deref(),
            Some("ses_0123456789abcdefghijABCDEF")
        );
    }

    #[test]
    fn new_processes_join_their_parents_group() {
        let rows = [
            row(1, 0, 1, "launchd"),
            row(10, 1, 5, "claude"),
            row(20, 1, 5, "Safari"),
        ];
        let mut all = Breakdown::new(
            &rows,
            &[
                json!({"kind": "chat", "id": "a", "pids": [10, 99]}),
                json!({"kind": "app", "id": "s", "pids": [20]}),
                json!({"kind": "app", "id": "launchd", "pids": [1]}),
            ],
        );
        assert_eq!(pids(all.group("chat", "a").unwrap()), [10]);
        assert_eq!(all.group("app", "a"), None);
        all.refresh(&[
            row(1, 0, 1, "launchd"),
            row(10, 1, 7, "claude"),
            row(11, 10, 1, "zsh"),
            row(12, 11, 9, "node x.js"),
            row(30, 1, 5, "Mail"),
        ]);
        let chat = all.group("chat", "a").unwrap();
        assert_eq!(pids(chat), [10, 11, 12]);
        assert_eq!(chat.total(|p| p.rss_mb), 17.);
        assert!(all.group("app", "s").unwrap().processes.is_empty());
        // A new app belongs to nobody yet, and surely not to process 1.
        assert_eq!(pids(all.group("app", "launchd").unwrap()), [1]);
    }

    #[test]
    fn the_tree_keeps_the_way_to_what_matters() {
        let rows = [
            row(10, 1, 5, "claude"),
            row(11, 10, 1, "zsh"),
            row(12, 11, 900, "node a.js"),
            row(13, 10, 40, "node b.js"),
            row(14, 10, 2, "caffeinate"),
            row(20, 1, 60, "helper"),
        ];
        let all = [json!({"kind": "chat", "id": "a", "pids": [10, 11, 12, 13, 14, 20]})];
        let all = Breakdown::new(&rows, &all);
        let (tree, left, sum) = all.groups[0].tree(2, |p| p.rss_mb);
        let shape: Vec<_> = tree.iter().map(|(depth, p)| (*depth, p.pid)).collect();
        assert_eq!(shape, [(0, 10), (1, 11), (2, 12), (0, 20)]);
        assert_eq!((left, sum), (2, 42.));
        let (all, left, _) = all.groups[0].tree(100, |p| p.rss_mb);
        assert_eq!((all.len(), left), (6, 0));
    }

    #[test]
    fn a_loop_of_parents_ends() {
        let rows = [
            row(10, 11, 5, "a"),
            row(11, 10, 5, "b"),
            row(12, 12, 1, "c"),
        ];
        let mut all = Breakdown::new(&rows, &[json!({"kind": "app", "id": "a", "pids": [12]})]);
        all.refresh(&rows);
        assert_eq!(all.groups[0].tree(9, |p| p.rss_mb).0.len(), 1);
    }

    #[test]
    fn network_rates_come_from_two_readings() {
        let text = ",bytes_in,bytes_out,\nlaunchd.1,0,0,\nmy, app.v2.42,1000,50,\n";
        let first = parse_nettop(text);
        assert_eq!(first, HashMap::from([(1, (0, 0)), (42, (1000, 50))]));
        let start = Instant::now();
        let before = NetTotals {
            at: start,
            bytes: first,
        };
        let after = NetTotals {
            at: start + std::time::Duration::from_secs(2),
            bytes: HashMap::from([(1, (0, 0)), (42, (5000, 10)), (7, (9, 9))]),
        };
        assert_eq!(after.since(&before), HashMap::from([(42, (2000., 0.))]));
    }
}
