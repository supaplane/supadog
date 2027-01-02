//! Tokens used by coding agents, from the logs they keep themselves. Of those logs only times,
//! token counts, model names, chat titles and folders are kept: never what was written. The result
//! stays on the machine.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use memchr::memmem;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::harnesses::{iso_from_epoch_ms, read_sqlite};
use crate::util::{atomic_write_json, parse_iso, read_json};

/// How far back tokens are counted.
pub const DAYS: i64 = 7;
/// Raised when what is kept per file changes meaning.
const NOTES_VERSION: u32 = 1;
const SAVE_EVERY: Duration = Duration::from_secs(600);

/// Tokens of one or more answers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Count {
    /// Read for the first time.
    pub fresh: u64,
    /// Read again from the provider's cache, which costs a fraction.
    pub cached: u64,
    /// Written, thinking included.
    pub output: u64,
    pub answers: u64,
}

impl Count {
    /// What the agent newly read and wrote.
    pub fn new_tokens(&self) -> u64 {
        self.fresh + self.output
    }

    pub fn add(&mut self, other: &Self) {
        self.fresh += other.fresh;
        self.cached += other.cached;
        self.output += other.output;
        self.answers += other.answers;
    }
}

/// One answer of a model.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Use {
    pub at: i64,
    /// Place in [`Tokens::chats`].
    pub chat: usize,
    pub model: String,
    pub count: Count,
}

/// A chat that used tokens.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Chat {
    pub agent: String,
    /// The agent's own ID.
    pub id: String,
    pub title: Option<String>,
    pub folder: Option<String>,
    /// The T3 Code chat that runs it.
    pub t3: Option<String>,
}

/// What a chat used in some stretch of time.
#[derive(Clone, Debug, PartialEq)]
pub struct Spent {
    pub chat: usize,
    pub count: Count,
    pub last: i64,
}

/// Every answer of the last week, oldest first.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Tokens {
    pub chats: Vec<Chat>,
    pub uses: Vec<Use>,
}

impl Tokens {
    fn within(&self, from: i64, to: i64) -> &[Use] {
        let start = self.uses.partition_point(|u| u.at < from);
        let end = self.uses.partition_point(|u| u.at < to);
        &self.uses[start..end.max(start)]
    }

    pub fn total(&self, from: i64, to: i64) -> Count {
        let mut sum = Count::default();
        self.within(from, to).iter().for_each(|u| sum.add(&u.count));
        sum
    }

    /// The chats that got answers in this time, the most new tokens first.
    pub fn by_chat(&self, from: i64, to: i64) -> Vec<Spent> {
        let mut chats: BTreeMap<usize, Spent> = BTreeMap::new();
        for u in self.within(from, to) {
            let spent = chats.entry(u.chat).or_insert(Spent {
                chat: u.chat,
                count: Count::default(),
                last: u.at,
            });
            spent.count.add(&u.count);
            spent.last = u.at;
        }
        let mut list: Vec<Spent> = chats.into_values().collect();
        list.sort_by_key(|s| std::cmp::Reverse(s.count.new_tokens()));
        list
    }

    /// The models behind the answers of this time, or of one chat in it, the busiest first.
    pub fn by_model(&self, from: i64, to: i64, chat: Option<usize>) -> Vec<(String, Count)> {
        let mut models: BTreeMap<&str, Count> = BTreeMap::new();
        for u in self.within(from, to) {
            if chat.is_none_or(|chat| chat == u.chat) {
                models.entry(&u.model).or_default().add(&u.count);
            }
        }
        let mut list: Vec<(String, Count)> = models
            .into_iter()
            .map(|(m, c)| (m.to_string(), c))
            .collect();
        list.sort_by_key(|(_, count)| std::cmp::Reverse(count.new_tokens()));
        list
    }

    /// The chat an agent knows by this ID.
    pub fn chat(&self, id: &str) -> Option<usize> {
        self.chats.iter().position(|c| c.id == id)
    }
}

/// Where the agents keep their logs.
pub struct Logs {
    pub home: PathBuf,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Agent {
    Claude,
    Codex,
    Muse,
    Pi,
}

impl Agent {
    fn id(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Muse => "muse",
            Self::Pi => "pi",
        }
    }
}

/// One answer as a file tells it. `id` is the same for every copy of it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Answer {
    id: u64,
    at: i64,
    model: String,
    count: Count,
}

/// What has been read of one log file. Logs only grow, so the next look starts where this ended.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Notes {
    /// Bytes read so far, up to the end of a line.
    read: u64,
    modified: u64,
    session: Option<String>,
    /// The chat that started this one as a helper.
    parent: Option<String>,
    title: Option<String>,
    /// A name the user gave, which beats one the agent made up.
    named: bool,
    folder: Option<String>,
    model: String,
    /// Codex repeats its running total. Only a new total is a new answer.
    total: u64,
    answers: Vec<Answer>,
}

/// What earlier looks found, kept in the state directory.
#[derive(Default, Serialize, Deserialize)]
struct Notebook {
    version: u32,
    files: HashMap<String, (Agent, Notes)>,
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn same(parts: impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    parts.hash(&mut hasher);
    hasher.finish()
}

/// Counts the tokens of the last week. The first look reads whole logs and takes seconds; later
/// ones only read what was added. Never use it on the UI thread.
pub struct Reader {
    logs: Logs,
    path: PathBuf,
    book: Option<Notebook>,
    saved: Option<Instant>,
}

impl Reader {
    pub fn new(logs: Logs, state_dir: &Path) -> Self {
        Self {
            logs,
            path: state_dir.join("token-counts.json"),
            book: None,
            saved: None,
        }
    }

    pub fn read(&mut self) -> Tokens {
        let since = now() - DAYS * 86_400;
        let path = &self.path;
        let book = self.book.get_or_insert_with(|| {
            read_json(path)
                .and_then(|v| serde_json::from_value(v).ok())
                .filter(|book: &Notebook| book.version == NOTES_VERSION)
                .unwrap_or_default()
        });
        let changed = look(book, self.logs.files(since), since);
        // Only saves time at the next start, so it need not be the newest.
        if changed && self.saved.is_none_or(|at| at.elapsed() > SAVE_EVERY) {
            book.version = NOTES_VERSION;
            if let Ok(value) = serde_json::to_value(&*book) {
                atomic_write_json(path, &value);
            }
            self.saved = Some(Instant::now());
        }
        let home = &self.logs.home;
        gather(
            book,
            opencode(home, since),
            t3_titles(home, since),
            codex_titles(home),
        )
    }
}

impl Logs {
    /// The log files that changed since then, with their size and time.
    fn files(&self, since: i64) -> Vec<(PathBuf, Agent, u64, u64)> {
        let mut found = Vec::new();
        for (agent, folder) in [
            (Agent::Claude, ".claude/projects"),
            (Agent::Codex, ".codex/sessions"),
            (Agent::Codex, ".codex/archived_sessions"),
            (Agent::Muse, ".local/share/muse/sessions"),
            (Agent::Pi, ".pi/agent/sessions"),
        ] {
            let mut open = vec![(self.home.join(folder), 0)];
            while let Some((folder, depth)) = open.pop() {
                for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
                    let Ok(kind) = entry.file_type() else {
                        continue;
                    };
                    let path = entry.path();
                    if kind.is_dir() && depth < 6 {
                        open.push((path, depth + 1));
                        continue;
                    }
                    let log = path.extension().is_some_and(|end| end == "jsonl")
                        && (agent != Agent::Muse || path.ends_with("session.jsonl"));
                    if !kind.is_file() || !log {
                        continue;
                    }
                    let Ok(meta) = entry.metadata() else {
                        continue;
                    };
                    let modified = meta
                        .modified()
                        .ok()
                        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                        .map_or(0, |d| d.as_millis() as u64);
                    if modified as i64 / 1000 >= since {
                        found.push((path, agent, meta.len(), modified));
                    }
                }
            }
        }
        found
    }
}

/// Read what is new, on a few threads. Says whether anything was.
fn look(book: &mut Notebook, files: Vec<(PathBuf, Agent, u64, u64)>, since: i64) -> bool {
    let mut earlier = std::mem::take(&mut book.files);
    let mut work = Vec::new();
    for (path, agent, size, modified) in files {
        let key = path.to_string_lossy().into_owned();
        match earlier.remove(&key) {
            Some((_, notes)) if notes.modified == modified => {
                book.files.insert(key, (agent, notes));
            }
            // A file that shrank was written anew.
            Some((_, notes)) if notes.read <= size => work.push((key, agent, modified, notes)),
            _ => work.push((key, agent, modified, Notes::default())),
        }
    }
    if work.is_empty() {
        return !earlier.is_empty();
    }
    let next = AtomicUsize::new(0);
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get() / 2);
    let read: Vec<(String, (Agent, Notes))> = std::thread::scope(|scope| {
        let (work, next) = (&work, &next);
        let hands: Vec<_> = (0..threads.clamp(1, 4).min(work.len()))
            .map(|_| {
                scope.spawn(move || {
                    let mut done = Vec::new();
                    while let Some((key, agent, modified, notes)) =
                        work.get(next.fetch_add(1, Ordering::Relaxed))
                    {
                        let mut notes = notes.clone();
                        if read_file(Path::new(key), *agent, &mut notes, since).is_ok() {
                            notes.modified = *modified;
                        }
                        done.push((key.clone(), (*agent, notes)));
                    }
                    done
                })
            })
            .collect();
        hands
            .into_iter()
            .flat_map(|hand| hand.join().unwrap_or_default())
            .collect()
    });
    book.files.extend(read);
    true
}

fn read_file(path: &Path, agent: Agent, notes: &mut Notes, since: i64) -> std::io::Result<()> {
    notes.answers.retain(|a| a.at >= since);
    if notes.session.is_none() {
        // Claude and Muse name the file, or its folder, after the chat. The log itself may say
        // more.
        let name = match agent {
            Agent::Muse => path.parent().and_then(Path::file_name),
            _ => path.file_stem(),
        };
        notes.session = name.map(|n| n.to_string_lossy().into_owned());
    }
    let mut file = fs::File::open(path)?;
    file.seek(SeekFrom::Start(notes.read))?;
    let mut reader = BufReader::with_capacity(1 << 20, file);
    let usage = memmem::Finder::new(br#""usage":{"#);
    let completed = memmem::Finder::new(br#""model_completed""#);
    let mut line = Vec::new();
    loop {
        line.clear();
        let count = reader.read_until(b'\n', &mut line)?;
        // The agent is still writing this one.
        if count == 0 || line.last() != Some(&b'\n') {
            return Ok(());
        }
        notes.read += count as u64;
        let head = &line[..line.len().min(400)];
        let has = |needle: &[u8]| memmem::find(head, needle).is_some();
        // Most lines hold no count, and some are megabytes long. Only parse the ones that do.
        let parse = || serde_json::from_slice::<Value>(&line).unwrap_or_default();
        let answer = match agent {
            Agent::Claude if usage.find(&line).is_some() => notes.claude(&parse()),
            Agent::Claude if has(b"-title\"") => {
                notes.claude_title(&parse());
                None
            }
            Agent::Codex if has(b"\"token_count\"") => notes.codex_count(&parse()),
            Agent::Codex if has(b"\"session_meta\"") || has(b"\"turn_context\"") => {
                notes.codex_about(&parse());
                None
            }
            Agent::Muse if completed.find(&line).is_some() => notes.muse(&parse()),
            Agent::Pi if usage.find(&line).is_some() => notes.pi(&parse()),
            Agent::Pi if has(b"\"type\":\"session\"") => {
                let v = parse();
                notes.session = text(&v["id"]).or(notes.session.take());
                notes.folder = text(&v["cwd"]);
                None
            }
            _ => None,
        };
        let used = |c: &Count| c.fresh + c.cached + c.output > 0;
        if let Some(answer) = answer.filter(|a| a.at >= since && used(&a.count)) {
            match notes
                .answers
                .iter_mut()
                .rev()
                .take(50)
                .find(|a| a.id == answer.id)
            {
                // Claude writes one line for each part of an answer, all with the same count.
                Some(known) if known.count.output >= answer.count.output => {}
                Some(known) => *known = answer,
                None => notes.answers.push(answer),
            }
        }
    }
}

fn text(v: &Value) -> Option<String> {
    v.as_str().filter(|s| !s.is_empty()).map(ToOwned::to_owned)
}

fn number(v: &Value) -> u64 {
    v.as_u64().unwrap_or(0)
}

impl Notes {
    fn claude(&mut self, v: &Value) -> Option<Answer> {
        let message = &v["message"];
        if v["type"] != "assistant" {
            return None;
        }
        self.session = text(&v["sessionId"]).or(self.session.take());
        self.folder = text(&v["cwd"]).or(self.folder.take());
        let usage = &message["usage"];
        Some(Answer {
            id: same(message["id"].as_str()?),
            at: parse_iso(v["timestamp"].as_str()?)? as i64,
            model: text(&message["model"])?,
            count: Count {
                fresh: number(&usage["input_tokens"])
                    + number(&usage["cache_creation_input_tokens"]),
                cached: number(&usage["cache_read_input_tokens"]),
                output: number(&usage["output_tokens"]),
                answers: 1,
            },
        })
    }

    fn claude_title(&mut self, v: &Value) {
        let (title, named) = match v["type"].as_str() {
            Some("custom-title") => (text(&v["customTitle"]), true),
            Some("ai-title") => (text(&v["aiTitle"]), false),
            _ => return,
        };
        if title.is_some() && (named || !self.named) {
            self.title = title;
            self.named = named;
        }
    }

    fn codex_about(&mut self, v: &Value) {
        let about = &v["payload"];
        match v["type"].as_str() {
            // A chat that continues another repeats that one's description further down.
            Some("session_meta") if self.folder.is_none() => {
                self.session = text(&about["id"]).or(self.session.take());
                self.parent = text(&about["parent_thread_id"]);
                self.folder = text(&about["cwd"]);
            }
            Some("turn_context") => {
                self.model = text(&about["model"]).unwrap_or_else(|| self.model.clone());
            }
            _ => {}
        }
    }

    fn codex_count(&mut self, v: &Value) -> Option<Answer> {
        let info = &v["payload"]["info"];
        let total = number(&info["total_token_usage"]["total_tokens"]);
        if v["payload"]["type"] != "token_count" || total == self.total {
            return None;
        }
        self.total = total;
        let usage = &info["last_token_usage"];
        let (input, cached) = (
            number(&usage["input_tokens"]),
            number(&usage["cached_input_tokens"]),
        );
        let time = v["timestamp"].as_str()?;
        Some(Answer {
            // A forked chat starts with a copy of the original's lines.
            id: same((time, total)),
            at: parse_iso(time)? as i64,
            model: self.model.clone(),
            count: Count {
                fresh: input.saturating_sub(cached),
                cached,
                output: number(&usage["output_tokens"]),
                answers: 1,
            },
        })
    }

    fn muse(&mut self, v: &Value) -> Option<Answer> {
        let event = &v["payload"]["event"];
        if event["kind"] != "model_completed" {
            return None;
        }
        let usage = &event["usage"];
        let (input, cached) = (
            number(&usage["input_tokens"]),
            number(&usage["cached_tokens"]),
        );
        Some(Answer {
            id: same(v["id"].to_string()),
            // Microseconds.
            at: v["recorded_at"].as_i64()? / 1_000_000,
            model: text(&event["model"]).unwrap_or_default(),
            count: Count {
                fresh: input.saturating_sub(cached),
                cached,
                output: number(&usage["output_tokens"]),
                answers: 1,
            },
        })
    }

    fn pi(&mut self, v: &Value) -> Option<Answer> {
        let message = &v["message"];
        let usage = &message["usage"];
        let time = v["timestamp"].as_str()?;
        Some(Answer {
            id: same((v["id"].as_str(), time)),
            at: parse_iso(time)? as i64,
            model: text(&message["model"]).unwrap_or_default(),
            count: Count {
                fresh: number(&usage["input"]) + number(&usage["cacheWrite"]),
                cached: number(&usage["cacheRead"]),
                output: number(&usage["output"]),
                answers: 1,
            },
        })
    }
}

/// OpenCode keeps a database. Chats, each with its parent, then their answers.
fn opencode(home: &Path, since: i64) -> Vec<Notes> {
    let query = format!(
        "SELECT s.id AS id, s.parent_id AS parent, s.title AS title, s.directory AS folder, \
         m.time_created / 1000 AS at, \
         coalesce(json_extract(m.data, '$.model.id'), '') AS model, \
         coalesce(json_extract(m.data, '$.tokens.input'), 0) \
           + coalesce(json_extract(m.data, '$.tokens.cache.write'), 0) AS fresh, \
         coalesce(json_extract(m.data, '$.tokens.cache.read'), 0) AS cached, \
         coalesce(json_extract(m.data, '$.tokens.output'), 0) \
           + coalesce(json_extract(m.data, '$.tokens.reasoning'), 0) AS output \
         FROM session_v2 s JOIN session_message m ON m.session_id = s.id \
         WHERE s.time_updated >= {since}000 AND m.time_created >= {since}000 \
         AND m.type = 'assistant' ORDER BY m.time_created"
    );
    let (rows, _) = read_sqlite(&home.join(".local/share/opencode/opencode.db"), &query);
    let mut chats: BTreeMap<String, Notes> = BTreeMap::new();
    for row in rows.unwrap_or_default() {
        let Some(id) = text(&row["id"]) else {
            continue;
        };
        let notes = chats.entry(id.clone()).or_insert_with(|| Notes {
            session: Some(id),
            parent: text(&row["parent"]),
            title: text(&row["title"]),
            folder: text(&row["folder"]),
            ..Notes::default()
        });
        let count = Count {
            fresh: number(&row["fresh"]),
            cached: number(&row["cached"]),
            output: number(&row["output"]),
            answers: 1,
        };
        if count.fresh + count.cached + count.output > 0 {
            let at = row["at"].as_i64().unwrap_or(0);
            notes.answers.push(Answer {
                // A forked chat holds copies under new IDs.
                id: same((at, count.fresh, count.cached, count.output)),
                at,
                model: text(&row["model"]).unwrap_or_default(),
                count,
            });
        }
    }
    chats.into_values().collect()
}

/// The T3 Code chat behind each agent's own chat: its ID and title.
fn t3_titles(home: &Path, since: i64) -> HashMap<String, (String, Option<String>)> {
    let query = format!(
        "SELECT p.thread_id AS t3, t.title AS title, \
         json_extract(p.payload_json, '$.nativeThreadRef.nativeId') AS id \
         FROM orchestration_v2_projection_provider_threads p \
         JOIN orchestration_v2_projection_threads t ON t.thread_id = p.thread_id \
         WHERE p.updated_at >= '{}'",
        iso_from_epoch_ms(since as f64)
    );
    let (rows, _) = read_sqlite(&home.join(".t3/userdata/statev2.sqlite"), &query);
    rows.unwrap_or_default()
        .iter()
        .filter_map(|row| Some((text(&row["id"])?, (text(&row["t3"])?, text(&row["title"])))))
        .collect()
}

/// The names Codex gives its chats. Later lines replace earlier ones.
fn codex_titles(home: &Path) -> HashMap<String, String> {
    fs::read_to_string(home.join(".codex/session_index.jsonl"))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter_map(|v| Some((text(&v["id"])?, text(&v["thread_name"])?)))
        .collect()
}

/// Put everything together: each answer once, and helpers under the chat that started them.
fn gather(
    book: &Notebook,
    opencode: Vec<Notes>,
    t3: HashMap<String, (String, Option<String>)>,
    codex: HashMap<String, String>,
) -> Tokens {
    let mut files: Vec<(&str, &Notes)> = book
        .files
        .values()
        .map(|(agent, notes)| (agent.id(), notes))
        .chain(opencode.iter().map(|notes| ("opencode", notes)))
        .collect();
    // The first copy of an answer counts, so the order must not change between looks.
    files.sort_by(|a, b| a.1.session.cmp(&b.1.session).then(a.1.read.cmp(&b.1.read)));
    let parents: HashMap<&str, &str> = files
        .iter()
        .filter_map(|(_, n)| Some((n.session.as_deref()?, n.parent.as_deref()?)))
        .collect();
    let root = |id: &str| -> String {
        let (mut at, mut seen) = (id, HashSet::new());
        while let Some(parent) = parents.get(at).filter(|_| seen.insert(at)) {
            at = parent;
        }
        at.to_string()
    };
    let mut tokens = Tokens::default();
    let mut places: HashMap<(&str, String), usize> = HashMap::new();
    let mut known = HashSet::new();
    for (agent, notes) in files {
        let Some(own) = notes.session.as_deref() else {
            continue;
        };
        let id = root(own);
        let leads = id == own;
        let place = *places.entry((agent, id.clone())).or_insert_with(|| {
            let (thread, title) = t3.get(&id).map_or((None, None), |(t3, title)| {
                (Some(t3.clone()), title.clone())
            });
            tokens.chats.push(Chat {
                agent: agent.into(),
                title: title.or_else(|| codex.get(&id).cloned()),
                id,
                folder: None,
                t3: thread,
            });
            tokens.chats.len() - 1
        });
        let chat = &mut tokens.chats[place];
        if leads {
            chat.title = chat.title.take().or_else(|| notes.title.clone());
            chat.folder = notes.folder.clone().or(chat.folder.take());
        } else if chat.folder.is_none() {
            chat.folder = notes.folder.clone();
        }
        for answer in notes.answers.iter().filter(|a| known.insert((agent, a.id))) {
            tokens.uses.push(Use {
                at: answer.at,
                chat: place,
                model: answer.model.clone(),
                count: answer.count,
            });
        }
    }
    tokens.uses.sort_by_key(|u| u.at);
    tokens
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::iso_from_epoch;
    use serde_json::json;
    use std::io::Write;

    fn count(fresh: u64, cached: u64, output: u64, answers: u64) -> Count {
        Count {
            fresh,
            cached,
            output,
            answers,
        }
    }

    fn append(path: &Path, lines: &[Value]) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut file = fs::File::options()
            .create(true)
            .append(true)
            .open(path)
            .unwrap();
        for line in lines {
            writeln!(file, "{line}").unwrap();
        }
    }

    struct Machine {
        dir: tempfile::TempDir,
    }

    impl Machine {
        fn new() -> Self {
            Self {
                dir: tempfile::tempdir().unwrap(),
            }
        }

        fn file(&self, path: &str) -> PathBuf {
            self.dir.path().join(path)
        }

        fn read(&self) -> Tokens {
            let logs = Logs {
                home: self.dir.path().into(),
            };
            Reader::new(logs, &self.file("state")).read()
        }
    }

    fn ago(seconds: i64) -> String {
        iso_from_epoch((now() - seconds) as f64)
    }

    fn claude(id: &str, seconds: i64, output: u64) -> Value {
        json!({"type": "assistant", "sessionId": "chat-1", "cwd": "/x/shop", "timestamp": ago(seconds),
               "message": {"id": id, "model": "claude-opus", "content": [{"type": "text", "text": "secret words"}],
                           "usage": {"input_tokens": 10, "cache_creation_input_tokens": 90,
                                     "cache_read_input_tokens": 1000, "output_tokens": output}}})
    }

    #[test]
    fn claude_answers_count_once_and_later_looks_only_read_what_is_new() {
        let mac = Machine::new();
        let log = mac.file(".claude/projects/shop/chat-1.jsonl");
        append(
            &log,
            &[
                json!({"type": "ai-title", "aiTitle": "Made up", "sessionId": "chat-1"}),
                json!({"type": "custom-title", "customTitle": "Fix the shop", "sessionId": "chat-1"}),
                json!({"type": "user", "message": {"content": "\"usage\":{\"input_tokens\":9}"}}),
                claude("m0", 9 * 86_400, 7),
                claude("m1", 300, 5),
                claude("m1", 299, 5),
                claude("m2", 200, 20),
            ],
        );
        // A helper's log names the chat that started it.
        append(
            &mac.file(".claude/projects/shop/chat-1/subagents/agent-a.jsonl"),
            &[claude("m3", 100, 1)],
        );
        let tokens = mac.read();
        assert_eq!(tokens.chats.len(), 1);
        let chat = &tokens.chats[0];
        assert_eq!(chat.title.as_deref(), Some("Fix the shop"));
        assert_eq!(chat.folder.as_deref(), Some("/x/shop"));
        let all = |t: &Tokens| t.total(0, now() + 1);
        assert_eq!(all(&tokens), count(300, 3000, 26, 3));

        append(&log, &[claude("m4", 1, 4)]);
        // Half a line: the agent is still writing it.
        let mut file = fs::File::options().append(true).open(&log).unwrap();
        file.write_all(b"{\"type\":\"assistant\"").unwrap();
        assert_eq!(all(&mac.read()), count(400, 4000, 30, 4));
        assert_eq!(all(&mac.read()), count(400, 4000, 30, 4));

        let notes = fs::read_to_string(mac.file("state/token-counts.json")).unwrap();
        assert!(!notes.contains("secret"), "what was written is never kept");
    }

    #[test]
    fn codex_totals_repeat_and_helpers_belong_to_their_chat() {
        let mac = Machine::new();
        let tokens = |seconds: i64, total: u64| {
            json!({"timestamp": ago(seconds), "type": "event_msg", "payload": {"type": "token_count", "info": {
                "total_token_usage": {"total_tokens": total},
                "last_token_usage": {"input_tokens": 100, "cached_input_tokens": 80, "output_tokens": 7}}}})
        };
        let about = |id: &str, parent: Option<&str>| {
            json!({"timestamp": ago(50), "type": "session_meta",
                   "payload": {"id": id, "parent_thread_id": parent, "cwd": "/x/pay"}})
        };
        let model =
            json!({"timestamp": ago(49), "type": "turn_context", "payload": {"model": "gpt-big"}});
        let (first, second) = (tokens(40, 107), tokens(30, 214));
        append(
            &mac.file(".codex/sessions/2027/01/02/rollout-a.jsonl"),
            &[
                about("a", None),
                model.clone(),
                json!({"timestamp": ago(45), "type": "event_msg", "payload": {"type": "token_count", "info": null}}),
                first.clone(),
                first.clone(),
                second,
            ],
        );
        // The helper starts with a copy of what the chat did before.
        append(
            &mac.file(".codex/sessions/2027/01/02/rollout-b.jsonl"),
            &[
                about("b", Some("a")),
                about("a", None),
                model,
                first,
                tokens(20, 300),
            ],
        );
        append(
            &mac.file(".codex/session_index.jsonl"),
            &[json!({"id": "a", "thread_name": "Review payments"})],
        );
        let found = mac.read();
        assert_eq!(found.chats.len(), 1);
        assert_eq!(found.chats[0].title.as_deref(), Some("Review payments"));
        assert_eq!(found.total(0, now() + 1), count(60, 240, 21, 3));
        let models = found.by_model(0, now() + 1, Some(0));
        assert_eq!(models, [("gpt-big".into(), count(60, 240, 21, 3))]);
    }

    #[test]
    fn muse_and_pi_logs_count_too() {
        let mac = Machine::new();
        append(
            &mac.file(".local/share/muse/sessions/2027/01/02/chat-m/session.jsonl"),
            &[
                json!({"id": 4, "recorded_at": (now() - 60) * 1_000_000, "payload": {"event": {
                "kind": "model_completed", "model": "muse-x",
                "usage": {"input_tokens": 50, "cached_tokens": 30, "output_tokens": 5}}}}),
            ],
        );
        append(
            &mac.file(".pi/agent/sessions/x/log.jsonl"),
            &[
                json!({"type": "session", "id": "chat-p", "cwd": "/x/p"}),
                json!({"type": "message", "id": "e", "timestamp": ago(30), "message": {"model": "k",
                       "usage": {"input": 3, "output": 2, "cacheRead": 9, "cacheWrite": 1}}}),
            ],
        );
        let tokens = mac.read();
        let spent = tokens.by_chat(0, now() + 1);
        let name = |s: &Spent| (tokens.chats[s.chat].id.as_str(), s.count);
        assert_eq!(name(&spent[0]), ("chat-m", count(20, 30, 5, 1)));
        assert_eq!(name(&spent[1]), ("chat-p", count(4, 9, 2, 1)));
        assert_eq!(tokens.total(now() - 40, now()), count(4, 9, 2, 1));
    }

    /// Reads this machine's real logs. Prints sums only.
    #[test]
    #[ignore]
    fn real_logs() {
        let state = tempfile::tempdir().unwrap();
        let logs = Logs {
            home: crate::util::home_dir(),
        };
        let mut reader = Reader::new(logs, state.path());
        for _ in 0..3 {
            let start = Instant::now();
            let tokens = reader.read();
            println!("{:?}, {} chats", start.elapsed(), tokens.chats.len());
            let mut agents: BTreeMap<&str, (Count, usize)> = BTreeMap::new();
            for s in tokens.by_chat(0, i64::MAX) {
                let chat = &tokens.chats[s.chat];
                let sum = agents.entry(&chat.agent).or_default();
                sum.0.add(&s.count);
                sum.1 += usize::from(chat.title.is_some());
            }
            println!("{agents:#?}");
        }
        let size = fs::metadata(state.path().join("token-counts.json"))
            .unwrap()
            .len();
        println!("notes: {size} bytes");
    }
}
