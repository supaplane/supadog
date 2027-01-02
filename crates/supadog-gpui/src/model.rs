//! Pure view-model logic for the supadog desktop window.
//! Kept free of GPUI types so it is unit-testable without launching a window.

use std::collections::{HashMap, VecDeque};

use serde_json::Value;
use supadog_core::cleanup::{Candidate, CleanResult, Outcome, Tier};
use supadog_core::disk::Reclaim;
use supadog_core::pulse::Pulse;
use supadog_core::tokens::{Count, Tokens};
use supadog_core::util::truncate;

/// Pages in sidebar order. ⌘1 to ⌘9 follow the same order, and ⌘, opens Settings.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Page {
    CleanUp,
    Chats,
    Programs,
    Services,
    Disk,
    Activity,
    Machines,
    Ai,
    Doctor,
    Settings,
}

impl Page {
    pub const ALL: [Page; 10] = [
        Page::CleanUp,
        Page::Chats,
        Page::Programs,
        Page::Services,
        Page::Disk,
        Page::Activity,
        Page::Machines,
        Page::Ai,
        Page::Doctor,
        Page::Settings,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::CleanUp => "Clean up",
            Self::Chats => "Chats",
            Self::Programs => "Programs",
            Self::Services => "Docker and services",
            Self::Disk => "Disk",
            Self::Activity => "Activity",
            Self::Machines => "Machines",
            Self::Ai => "AI and MCP",
            Self::Doctor => "Doctor",
            Self::Settings => "Settings",
        }
    }

    /// Its place in the sidebar, from 1.
    pub fn digit(self) -> usize {
        Self::ALL.iter().position(|p| *p == self).unwrap_or(0) + 1
    }
}

/// Ordered per-harness filter tabs shown in the AI Chats (Sessions) view.
pub const HARNESS_FILTERS: &[(&str, Option<&str>)] = &[
    ("All", None),
    ("AO", Some("ao")),
    ("T3", Some("t3")),
    ("OpenCode", Some("opencode")),
    ("Claude", Some("claude")),
    ("Codex", Some("codex")),
];

/// A reading that can be opened for a closer look: its graph, what it is made of, and who is
/// behind it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Stat {
    Memory,
    Cpu,
    Swap,
    Network,
    /// What coding agents read and wrote.
    Tokens,
}

impl Stat {
    pub fn label(self) -> &'static str {
        match self {
            Self::Memory => "Memory",
            Self::Cpu => "CPU",
            Self::Swap => "Swap",
            Self::Network => "Network",
            Self::Tokens => "Tokens",
        }
    }

    /// The watchdog's log has no network readings.
    pub fn has_history(self) -> bool {
        self != Self::Network
    }

    /// Order of the programs behind it. Whose memory is swapped is not known, so size stands in.
    pub fn sort(self) -> Sort {
        match self {
            Self::Cpu => Sort::Cpu,
            _ => Sort::Memory,
        }
    }
}

/// Put the `held` items first, in that order. The rest keeps its own order behind them.
pub fn hold_order<T>(list: &mut [T], item: impl Fn(&T) -> SelectedItem, held: &[SelectedItem]) {
    let place = |t: &T| {
        let item = item(t);
        held.iter().position(|h| *h == item).unwrap_or(held.len())
    };
    list.sort_by_key(place);
}

/// One part of what a reading is made of.
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub name: String,
    pub note: String,
    /// Of the whole, from 0 to 1.
    pub share: f64,
    pub label: String,
    /// Left over, so its place in the bar stays empty.
    pub spare: bool,
}

/// What a reading is made of. Empty when this machine does not say.
pub fn parts_of(stat: Stat, metrics: &Value) -> Vec<Part> {
    let part = |name: &str, note: &str, value: f64, whole: f64, label: String, spare| Part {
        name: name.into(),
        note: note.into(),
        share: value / whole,
        label,
        spare,
    };
    let gb = |v: f64| size_label(v * 1024.);
    let memory = &metrics["memory"];
    match stat {
        Stat::Memory => {
            let vm = |key: &str| memory["vm"][key].as_f64().unwrap_or(0.);
            let (active, wired, packed) = (vm("active_gb"), vm("wired_gb"), vm("compressor_gb"));
            let (ready, free) = (vm("inactive_gb") + vm("speculative_gb"), vm("free_gb"));
            let sum = active + wired + packed + ready + free;
            if active <= 0. {
                return Vec::new();
            }
            let whole = memory["total_gb"].as_f64().unwrap_or(sum).max(sum);
            let holds = format!("Holds {} of quiet memory, packed", gb(vm("compressed_gb")));
            let row = |name: &str, note: &str, v, spare| part(name, note, v, whole, gb(v), spare);
            vec![
                row("In use", "Touched a moment ago", active, false),
                row("System", "macOS itself. Never leaves memory", wired, false),
                row("Compressed", &holds, packed, false),
                row(
                    "Kept ready",
                    "Not used lately. Handed over when something needs it",
                    ready,
                    false,
                ),
                row("Free", "Holds nothing", free, true),
            ]
        }
        Stat::Cpu => {
            let cpu = |key: &str| metrics["cpu"][key].as_f64();
            let (Some(user), Some(system)) = (cpu("user_pct"), cpu("system_pct")) else {
                return Vec::new();
            };
            let row = |name: &str, note: &str, v: f64, spare| {
                part(name, note, v, 100., format!("{v:.0}%"), spare)
            };
            vec![
                row("Programs", "Work of apps, chats and tools", user, false),
                row(
                    "System",
                    "Work macOS does for them, such as reading files",
                    system,
                    false,
                ),
                row("Idle", "", (100. - user - system).max(0.), true),
            ]
        }
        Stat::Swap => {
            let swap = |key: &str| memory[key].as_f64().unwrap_or(0.);
            let (used, whole) = (swap("swap_used_gb"), swap("swap_total_gb"));
            if whole <= 0. {
                return Vec::new();
            }
            let row =
                |name: &str, note: &str, v: f64, spare| part(name, note, v, whole, gb(v), spare);
            vec![
                row("Used", "Memory parked on disk", used, false),
                row(
                    "Set aside",
                    "Grows and shrinks as needed",
                    (whole - used).max(0.),
                    true,
                ),
            ]
        }
        Stat::Network | Stat::Tokens => Vec::new(),
    }
}

/// The models as parts of all tokens, the small ones together.
pub fn model_parts(models: &[(String, Count)]) -> Vec<Part> {
    const SHOWN: usize = 5;
    let whole: u64 = models.iter().map(|(_, count)| count.new_tokens()).sum();
    let part = |name: String, counts: &[(String, Count)]| {
        let sum = |of: fn(&Count) -> u64| counts.iter().map(|(_, c)| of(c)).sum::<u64>();
        let tokens = sum(Count::new_tokens);
        Part {
            name,
            note: format!(
                "{}, {} written",
                answers_label(sum(|c| c.answers)),
                token_label(sum(|c| c.output) as f32)
            ),
            share: tokens as f64 / whole.max(1) as f64,
            label: token_label(tokens as f32),
            spare: false,
        }
    };
    // One more would fit where the sum of the rest goes.
    let shown = if models.len() == SHOWN + 1 {
        SHOWN + 1
    } else {
        SHOWN
    };
    let (big, rest) = models.split_at(shown.min(models.len()));
    let mut parts: Vec<Part> = big
        .iter()
        .map(|one| part(model_name(&one.0), std::slice::from_ref(one)))
        .collect();
    if !rest.is_empty() {
        parts.push(part(format!("{} others", rest.len()), rest));
    }
    parts
}

/// What each chat used within a day and within a week. A chat that T3 Code runs can be found by
/// T3's ID too.
pub fn spent_by_id(tokens: &Tokens, now: i64) -> HashMap<String, [Count; 2]> {
    let mut spent: HashMap<String, [Count; 2]> = HashMap::new();
    for used in &tokens.uses {
        let chat = &tokens.chats[used.chat];
        for id in [Some(&chat.id), chat.t3.as_ref()].into_iter().flatten() {
            let [day, week] = spent.entry(id.clone()).or_default();
            week.add(&used.count);
            if used.at >= now - 86_400 {
                day.add(&used.count);
            }
        }
    }
    spent
}

/// A model as people know it: without the provider in front and the date at the end.
pub fn model_name(id: &str) -> String {
    let name = id.rsplit('/').next().unwrap_or(id);
    let dated = |end: &str| end.len() == 8 && end.bytes().all(|b| b.is_ascii_digit());
    match name.rsplit_once('-') {
        _ if name.is_empty() => "Unknown model".into(),
        Some((front, end)) if dated(end) => front.into(),
        _ => name.into(),
    }
}

/// "950", "12K", "3.4M".
pub fn token_label(tokens: f32) -> String {
    match tokens {
        n if n >= 999_500_000. => format!("{:.1}B", n / 1e9),
        n if n >= 99_950_000. => format!("{:.0}M", n / 1e6),
        n if n >= 999_500. => format!("{:.1}M", n / 1e6),
        n if n >= 1_000. => format!("{:.0}K", n / 1e3),
        n => format!("{n:.0}"),
    }
}

pub fn answers_label(n: u64) -> String {
    match n {
        1 => "1 answer".into(),
        n => format!("{n} answers"),
    }
}

/// Currently selected row shown in the detail pane.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum SelectedItem {
    Workload { id: String, kind: String },
    Session { harness: String, id: String },
}

impl SelectedItem {
    pub fn program(workload: &Value) -> Self {
        let text = |key: &str| workload[key].as_str().unwrap_or("—").to_string();
        Self::Workload {
            id: text("id"),
            kind: text("kind"),
        }
    }
}

/// One reading of the machine, for the graphs.
#[derive(Clone, Debug, PartialEq)]
pub struct MetricSample {
    /// Seconds since the Unix epoch.
    pub at: i64,
    pub free_pct: f64,
    pub swap_gb: f64,
    /// Missing in logs written before supadog measured CPU use.
    pub cpu_pct: Option<f64>,
    pub load_per_core: f64,
}

/// How far back the graphs reach.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Range {
    /// Read directly by the window, a couple of seconds apart.
    Live,
    // The rest come from the watchdog's log.
    Hour,
    SixHours,
    Day,
    /// Only for tokens: the watchdog's log does not reach that far.
    Week,
}

/// Seconds between two live readings, and how many of them a graph shows.
pub const LIVE_STEP: i64 = 2;
const LIVE_COLUMNS: usize = 150;

impl Range {
    /// The ranges a reading can be seen over.
    pub fn choices(tokens: bool) -> [Range; 4] {
        if tokens {
            [Self::Hour, Self::SixHours, Self::Day, Self::Week]
        } else {
            [Self::Live, Self::Hour, Self::SixHours, Self::Day]
        }
    }

    /// This range, or the nearest one on offer.
    pub fn offered(self, tokens: bool) -> Self {
        match self {
            Self::Live if tokens => Self::Hour,
            Self::Week if !tokens => Self::Day,
            range => range,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Live => "Live",
            Self::Hour => "1 hour",
            Self::SixHours => "6 hours",
            Self::Day => "24 hours",
            Self::Week => "7 days",
        }
    }

    /// For the middle of a sentence.
    pub fn phrase(self) -> &'static str {
        match self {
            Self::Live => "the last five minutes",
            Self::Hour => "the last hour",
            Self::SixHours => "the last 6 hours",
            Self::Day => "the last 24 hours",
            Self::Week => "the last 7 days",
        }
    }

    /// Seconds each column of a graph of this range covers.
    pub fn width(self, tokens: bool) -> i64 {
        if tokens {
            self.token_buckets().1
        } else {
            self.buckets().1
        }
    }

    /// Answers come minutes apart, so their columns are wider.
    fn token_buckets(self) -> (usize, i64) {
        match self {
            Self::Live | Self::Hour => (60, 60),
            Self::SixHours => (72, 300),
            Self::Day => (96, 900),
            Self::Week => (168, 3600),
        }
    }

    /// Number of columns and seconds covered by each.
    fn buckets(self) -> (usize, i64) {
        match self {
            Self::Live => (LIVE_COLUMNS, LIVE_STEP),
            Self::Hour => (120, 30),
            Self::SixHours => (360, 60),
            Self::Day | Self::Week => (288, 300),
        }
    }
}

/// Evenly spaced values for a graph, oldest first. `None` where nothing was recorded.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Series {
    pub times: Vec<i64>,
    pub values: Vec<Option<f32>>,
}

impl Series {
    pub fn latest(&self) -> Option<f32> {
        self.values.iter().rev().flatten().next().copied()
    }

    pub fn lowest(&self) -> Option<f32> {
        self.values.iter().flatten().copied().reduce(f32::min)
    }

    pub fn highest(&self) -> Option<f32> {
        self.values.iter().flatten().copied().reduce(f32::max)
    }
}

/// Sort log samples into columns. Each column keeps its worst value, so a short spike still shows.
pub fn history(
    samples: &[MetricSample],
    range: Range,
    now: i64,
    worst: fn(f32, f32) -> f32,
    value: impl Fn(&MetricSample) -> Option<f64>,
) -> Series {
    let (count, width) = range.buckets();
    columns(samples, (count, width), now, worst, value)
}

fn columns(
    samples: &[MetricSample],
    (count, width): (usize, i64),
    now: i64,
    worst: fn(f32, f32) -> f32,
    value: impl Fn(&MetricSample) -> Option<f64>,
) -> Series {
    // End on the newest sample while the watchdog is running, so the last column is not empty.
    let newest = samples
        .last()
        .map(|s| s.at)
        .filter(|at| (0..90).contains(&(now - at)))
        .unwrap_or(now);
    let end = newest.div_euclid(width) * width + width;
    let start = end - count as i64 * width;
    let mut values: Vec<Option<f32>> = vec![None; count];
    for s in samples.iter().filter(|s| s.at >= start && s.at < end) {
        if let Some(v) = value(s).map(|v| v as f32) {
            let slot = &mut values[((s.at - start) / width) as usize];
            *slot = Some(slot.map_or(v, |old| worst(old, v)));
        }
    }
    // A pass that runs a little late leaves one column empty. That is not a real gap.
    for i in 1..count - 1 {
        if values[i].is_none()
            && let (Some(a), Some(b)) = (values[i - 1], values[i + 1])
        {
            values[i] = Some(worst(a, b));
        }
    }
    Series {
        times: (0..count as i64).map(|i| start + i * width).collect(),
        values,
    }
}

/// New tokens in each column. A column without an answer is a real zero.
pub fn token_history(tokens: &Tokens, range: Range, now: i64) -> Series {
    let (count, width) = range.token_buckets();
    let end = now.div_euclid(width) * width + width;
    let start = end - count as i64 * width;
    let mut values = vec![0u64; count];
    for used in tokens.uses.iter().filter(|u| u.at >= start && u.at < end) {
        values[((used.at - start) / width) as usize] += used.count.new_tokens();
    }
    Series {
        times: (0..count as i64).map(|i| start + i * width).collect(),
        values: values.into_iter().map(|v| Some(v as f32)).collect(),
    }
}

/// A live reading and when it was taken.
#[derive(Clone, Debug)]
pub struct Beat {
    pub at: i64,
    pub pulse: Pulse,
}

/// The newest `columns` live readings. Time asleep shows as empty columns.
pub fn live(
    beats: &VecDeque<Beat>,
    columns: usize,
    value: impl Fn(&Pulse) -> Option<f32>,
) -> Series {
    let mut series = Series::default();
    let mut later: Option<i64> = None;
    for beat in beats.iter().rev() {
        if let Some(later) = later {
            for i in 1..(later - beat.at) / LIVE_STEP {
                // Timers drift, so one missing step is no gap.
                if later - beat.at <= 2 * LIVE_STEP || series.values.len() >= columns {
                    break;
                }
                series.times.push(later - i * LIVE_STEP);
                series.values.push(None);
            }
        }
        if series.values.len() >= columns {
            break;
        }
        series.times.push(beat.at);
        series.values.push(value(&beat.pulse));
        later = Some(beat.at);
    }
    while series.values.len() < columns {
        series
            .times
            .push(series.times.last().map_or(0, |t| t - LIVE_STEP));
        series.values.push(None);
    }
    series.times.reverse();
    series.values.reverse();
    series
}

/// Bytes per second in the unit people read.
pub fn rate_label(bytes: f32) -> String {
    match bytes {
        b if b >= 1_000_000.0 => format!("{:.1} MB/s", b / 1_000_000.0),
        b if b >= 1_000.0 => format!("{:.0} KB/s", b / 1_000.0),
        b => format!("{b:.0} B/s"),
    }
}

/// A round number a little above `peak`, so a graph fills its height without touching the top.
pub fn ceiling(peak: f32, least: f32) -> f32 {
    let target = (peak * 1.1).max(least);
    let unit = 10f32.powf(target.log10().floor());
    [1.0, 2.0, 5.0, 10.0]
        .into_iter()
        .map(|step| step * unit)
        .find(|top| *top >= target)
        .unwrap_or(target)
}

/// Order of the Programs page.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Sort {
    Memory,
    Cpu,
}

/// Programs whose name, tool or folder contains `query`, biggest first.
pub fn programs(workloads: &[Value], query: &str, sort: Sort) -> Vec<Value> {
    let query = query.trim().to_lowercase();
    let mut found: Vec<Value> = workloads
        .iter()
        .filter(|w| {
            query.is_empty()
                || ["title", "harness", "worktree"].iter().any(|key| {
                    w[*key]
                        .as_str()
                        .is_some_and(|v| v.to_lowercase().contains(&query))
                })
        })
        .cloned()
        .collect();
    let key = match sort {
        Sort::Memory => "rss_mb",
        Sort::Cpu => "cpu",
    };
    let by = |w: &Value| w[key].as_f64().unwrap_or(0.0);
    found.sort_by(|a, b| by(b).total_cmp(&by(a)));
    found
}

/// What the menu bar shows beside the icon while all is well.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum BarText {
    #[default]
    Icon,
    Memory,
    Cpu,
}

impl BarText {
    pub const ALL: [BarText; 3] = [BarText::Icon, BarText::Memory, BarText::Cpu];

    pub fn label(self) -> &'static str {
        match self {
            Self::Icon => "Icon only",
            Self::Memory => "Free memory",
            Self::Cpu => "CPU use",
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::Icon => "icon",
            Self::Memory => "memory",
            Self::Cpu => "cpu",
        }
    }
}

/// Light or dark.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Look {
    #[default]
    System,
    Light,
    Dark,
}

impl Look {
    pub const ALL: [Look; 3] = [Look::System, Look::Light, Look::Dark];

    pub fn label(self) -> &'static str {
        match self {
            Self::System => "Follow macOS",
            Self::Light => "Light",
            Self::Dark => "Dark",
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }
}

/// What the menu-bar item shows.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct TraySummary {
    /// Empty until the first snapshot arrives.
    pub level: String,
    pub free_pct: Option<f64>,
    pub cpu_pct: Option<f64>,
    pub swap_used_gb: Option<f64>,
    pub top: Vec<String>,
    pub chats: Vec<String>,
    pub containers: Vec<String>,
    /// `None` while the live scan has not finished.
    pub ready: Option<usize>,
    pub ready_mb: f64,
    pub stale: bool,
    pub bar: BarText,
    pub generation: u64,
}

impl TraySummary {
    pub fn from_status(status: &Value, sessions_doc: &Value) -> Self {
        let mem = &status["metrics"]["memory"];
        let rows = |v: &Value| v.as_array().cloned().unwrap_or_default();
        let mut chats = rows(&sessions_doc["sessions"]);
        chats.sort_by(|a, b| {
            let rss = |s: &Value| s["rss_mb"].as_f64().unwrap_or(-1.0);
            rss(b).total_cmp(&rss(a))
        });
        Self {
            level: status["level"].as_str().unwrap_or("").to_string(),
            free_pct: mem["free_pct"].as_f64(),
            cpu_pct: status["metrics"]["cpu"]["used_pct"].as_f64(),
            swap_used_gb: mem["swap_used_gb"].as_f64(),
            top: rows(&status["workloads"])
                .iter()
                .take(6)
                .map(|w| {
                    format!(
                        "{}  {}",
                        truncate(w["title"].as_str().unwrap_or("?"), 40),
                        size_label(w["rss_mb"].as_f64().unwrap_or(0.0))
                    )
                })
                .collect(),
            chats: chats
                .iter()
                .take(10)
                .map(|s| {
                    format!(
                        "{}  {}",
                        truncate(s["title"].as_str().unwrap_or("?"), 40),
                        session_memory_label(s)
                    )
                })
                .collect(),
            ..Self::default()
        }
    }

    /// Text beside the icon. Trouble always shows; otherwise it is what the user picked.
    pub fn title(&self) -> String {
        let percent = |v: Option<f64>| v.map_or(String::new(), |v| format!("{v:.0}%"));
        match (self.level.as_str(), self.bar) {
            ("EMERGENCY", _) => "Critical".into(),
            ("WARN", _) => "High use".into(),
            (_, BarText::Icon) => String::new(),
            (_, BarText::Memory) => percent(self.free_pct),
            (_, BarText::Cpu) => percent(self.cpu_pct),
        }
    }

    /// Whether the menu bar should stand out.
    pub fn trouble(&self) -> bool {
        matches!(self.level.as_str(), "EMERGENCY" | "WARN")
    }

    /// Whether the dog pricks its ear: something is wrong, or something can go.
    pub fn alert(&self) -> bool {
        self.trouble() || self.ready.is_some_and(|n| n > 0)
    }

    pub fn status_line(&self) -> String {
        if self.level.is_empty() {
            return "Checking this Mac".into();
        }
        let old = if self.stale { " (out of date)" } else { "" };
        format!("{}{old}", level_word(&self.level))
    }

    pub fn detail_line(&self) -> String {
        let mut parts = Vec::new();
        if let Some(v) = self.free_pct {
            parts.push(format!("{v:.0}% memory free"));
        }
        if let Some(v) = self.cpu_pct {
            parts.push(format!("CPU {v:.0}%"));
        }
        if let Some(v) = self.swap_used_gb {
            parts.push(format!("Swap {v:.1} GB"));
        }
        parts.join(", ")
    }

    pub fn clean_label(&self) -> String {
        match self.ready {
            None => "Looking for Things to Clean…".into(),
            Some(0) => "Nothing to Clean Up".into(),
            Some(n) => format!(
                "Clean Up {n} {} ({})…",
                if n == 1 { "Item" } else { "Items" },
                size_label(self.ready_mb)
            ),
        }
    }

    pub fn tooltip(&self) -> String {
        format!("supadog: {}. {}", self.status_line(), self.detail_line())
    }
}

/// Plain word for a health level.
pub fn level_word(level: &str) -> &'static str {
    match level {
        "EMERGENCY" => "Critical",
        "WARN" => "High use",
        "OK" => "Healthy",
        _ => "Checking",
    }
}

/// Turn the watchdog's machine-readable reasons (`free_pct=14.6<=18`) into sentences.
pub fn explain_reasons(status: &Value) -> Vec<String> {
    status["reasons"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|raw| {
            let parts = raw
                .split_once("<=")
                .or_else(|| raw.split_once(">="))
                .and_then(|(left, limit)| left.split_once('=').map(|(k, v)| (k, v, limit)));
            match (raw, parts) {
                ("memory_pressure=critical", _) => "macOS reports critical memory pressure".into(),
                ("memory_pressure=warning", _) => "macOS reports memory pressure".into(),
                (_, Some(("free_pct", v, limit))) => {
                    format!("Only {v}% of memory is free (limit {limit}%)")
                }
                (_, Some(("swap_used_gb", v, limit))) => {
                    format!("Swap is at {v} GB (limit {limit} GB)")
                }
                (_, Some(("stuck", v, limit))) => format!("{v} stuck processes (limit {limit})"),
                (_, Some(("zombie", v, limit))) => format!("{v} zombie processes (limit {limit})"),
                (_, Some(("load_per_core", v, limit))) => {
                    format!("CPU load is {v} per core (limit {limit})")
                }
                _ => raw.to_string(),
            }
        })
        .collect()
}

pub fn process_count(n: usize) -> String {
    match n {
        1 => "1 process".into(),
        n => format!("{n} processes"),
    }
}

/// Memory size in the unit people read: MB below one GB, GB above.
pub fn size_label(mb: f64) -> String {
    if mb >= 102_400.0 {
        format!("{:.0} GB", mb / 1024.0)
    } else if mb >= 1000.0 {
        format!("{:.1} GB", mb / 1024.0)
    } else {
        format!("{mb:.0} MB")
    }
}

/// Something waiting for the user's yes.
#[derive(Clone, Debug, PartialEq)]
pub enum Pending {
    Clean(Vec<Candidate>),
    /// Delete these from disk.
    Disk(Vec<Reclaim>),
    Docker {
        action: &'static str,
        id: String,
        name: String,
    },
}

impl Pending {
    pub fn title(&self) -> String {
        match self {
            Self::Clean(items) => match items.as_slice() {
                [one] => format!("{} “{}”?", one.verb, one.title),
                many => format!("Clean up {} items?", many.len()),
            },
            Self::Disk(items) => match items.as_slice() {
                [one] => format!("Delete “{}”?", one.title),
                many => format!("Delete {} caches?", many.len()),
            },
            Self::Docker { action, name, .. } => format!("{} “{name}”?", docker_verb(action)),
        }
    }

    /// What happens, one line per item.
    pub fn lines(&self) -> Vec<String> {
        match self {
            Self::Clean(items) => items.iter().map(describe_step).collect(),
            Self::Disk(items) => items
                .iter()
                .map(|i| format!("{}, {}. {}", i.title, size_label(i.mb), i.detail))
                .collect(),
            Self::Docker { action, .. } => vec![
                match *action {
                    "rm" => "Deletes the container. Data outside its volumes is lost.",
                    "stop" => "Stops the container. You can start it again from here.",
                    _ => "Starts the container.",
                }
                .to_string(),
            ],
        }
    }

    pub fn safety_note(&self) -> Option<&'static str> {
        match self {
            Self::Clean(_) => Some(
                "Right before ending anything, supadog checks its process ID, start time, and command again. Anything that changed is left alone.",
            ),
            Self::Disk(_) => Some(
                "This does not go to the Trash. Right before deleting, supadog checks again that each folder is the same one and that nothing is using it.",
            ),
            Self::Docker { .. } => None,
        }
    }

    pub fn verb(&self) -> String {
        match self {
            Self::Clean(items) => match items.as_slice() {
                [one] => one.verb.clone(),
                _ => "Clean up".into(),
            },
            Self::Disk(_) => "Delete".into(),
            Self::Docker { action, .. } => docker_verb(action).into(),
        }
    }
}

pub fn docker_verb(action: &str) -> &'static str {
    match action {
        "rm" => "Remove",
        "stop" => "Stop",
        _ => "Start",
    }
}

fn describe_step(c: &Candidate) -> String {
    let count = match c.processes {
        1 => "1 process".to_string(),
        n => format!("{n} processes"),
    };
    match c.action.as_str() {
        "exit_idle_ao_session" => format!("{}: closes this idle Agent Orchestrator chat", c.title),
        "close_idle_app" => format!(
            "{}: asks the app to quit, so it can still ask you to save",
            c.title
        ),
        "stop_dev_server" => format!("{}: stops an idle dev server ({count})", c.title),
        _ => format!(
            "{}: ends a {} ({count})",
            c.title,
            action_class_label(&c.action)
        ),
    }
}

/// Items for the main list and the "could also close" list.
pub fn split_candidates(all: &[Candidate]) -> (Vec<Candidate>, Vec<Candidate>) {
    all.iter().cloned().partition(|c| c.tier == Tier::Safe)
}

/// One sentence about a finished cleanup.
pub fn summarize_results(results: &[CleanResult]) -> String {
    let count = |o: Outcome| results.iter().filter(|r| r.outcome == o).count();
    let (done, skipped, failed) = (
        count(Outcome::Done),
        count(Outcome::Skipped),
        count(Outcome::Failed),
    );
    let freed: f64 = results.iter().map(|r| r.freed_mb).sum();
    let mut parts = Vec::new();
    if done > 0 {
        parts.push(format!(
            "Cleaned {done}, freeing about {}",
            size_label(freed)
        ));
    }
    if skipped > 0 {
        parts.push(format!("{skipped} left alone"));
    }
    if failed > 0 {
        parts.push(format!("{failed} could not be cleaned"));
    }
    parts.join(". ")
}

/// Like [`summarize_results`], for things deleted from disk.
pub fn summarize_deleted(results: &[CleanResult]) -> String {
    let done = results
        .iter()
        .filter(|r| r.outcome == Outcome::Done)
        .count();
    let freed: f64 = results.iter().map(|r| r.freed_mb).sum();
    match results.len() - done {
        0 => format!("Freed about {}", size_label(freed)),
        left => format!("Freed about {}. {left} left alone", size_label(freed)),
    }
}

/// The cleanup item that would close this chat, if it is idle enough to offer.
pub fn candidate_for_session<'a>(all: &'a [Candidate], session: &Value) -> Option<&'a Candidate> {
    if session["harness"].as_str() != Some("ao") {
        return None;
    }
    let id = session["id"].as_str()?;
    all.iter()
        .find(|c| c.key == format!("exit_idle_ao_session|{id}"))
}

/// The cleanup item that would quit this app.
pub fn candidate_for_workload<'a>(all: &'a [Candidate], workload: &Value) -> Option<&'a Candidate> {
    let title = workload["title"].as_str()?;
    all.iter()
        .find(|c| c.action == "close_idle_app" && c.title.eq_ignore_ascii_case(title))
}

/// Background service shown under Diagnostics.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DoctorService {
    pub label: String,
    pub loaded: bool,
    pub detail: String,
}

/// File or data source shown under Diagnostics.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DoctorPath {
    pub name: String,
    pub present: bool,
    pub path: String,
}

/// Diagnostics, audit log, and history, gathered off the UI thread.
#[derive(Clone, Debug, Default)]
pub struct DoctorSnapshot {
    pub services: Vec<DoctorService>,
    pub paths: Vec<DoctorPath>,
    pub token_count: usize,
    pub audit_tail: Vec<Value>,
    pub log_tail: Vec<String>,
    pub history: Vec<MetricSample>,
}

/// Another machine running supadog. It can be viewed, never cleaned, from here.
#[derive(Clone, Debug, PartialEq)]
pub struct RemotePeerSummary {
    pub name: String,
    pub url: String,
    pub ok: Option<bool>,
    pub level: Option<String>,
    pub free_pct: Option<f64>,
    pub stuck: Option<i64>,
    pub zombie: Option<i64>,
    pub error: Option<String>,
}

/// A limit the user can step up and down.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Limit {
    WarnFree,
    EmergencyFree,
    WarnSwap,
    EmergencySwap,
    WarnLoad,
    EmergencyLoad,
    SimulatorStuck,
}

/// A reading with limits, and everything needed to judge where they belong.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Gauge {
    Memory,
    Swap,
    Load,
}

/// Readings past a limit closer together than this are one and the same moment.
const SAME_MOMENT: i64 = 30 * 60;
/// Less history than this says little about a Mac.
const ENOUGH_HISTORY: i64 = 24 * 3600;
const DAY: f64 = 86_400.0;

impl Gauge {
    pub const ALL: [Gauge; 3] = [Gauge::Memory, Gauge::Swap, Gauge::Load];

    pub fn label(self) -> &'static str {
        match self {
            Self::Memory => "Free memory",
            Self::Swap => "Swap",
            Self::Load => "Load per core",
        }
    }

    pub fn limits(self) -> (Limit, Limit) {
        match self {
            Self::Memory => (Limit::WarnFree, Limit::EmergencyFree),
            Self::Swap => (Limit::WarnSwap, Limit::EmergencySwap),
            Self::Load => (Limit::WarnLoad, Limit::EmergencyLoad),
        }
    }

    pub fn read(self, sample: &MetricSample) -> f64 {
        match self {
            Self::Memory => sample.free_pct,
            Self::Swap => sample.swap_gb,
            Self::Load => sample.load_per_core,
        }
    }

    pub fn low_is_bad(self) -> bool {
        self == Self::Memory
    }

    /// Whether supadog speaks up at this value. The watchdog compares the same way.
    pub fn past(self, value: f64, limit: f64) -> bool {
        if self.low_is_bad() {
            value <= limit
        } else {
            value >= limit
        }
    }

    pub fn write_limit(self, value: f64) -> String {
        match self {
            Self::Memory => format!("{value:.0}%"),
            Self::Swap => format!("{value:.0} GB"),
            Self::Load => format!("{value:.0}"),
        }
    }

    pub fn write(self, value: f64) -> String {
        match self {
            Self::Memory => format!("{value:.0}%"),
            Self::Swap => format!("{value:.1} GB"),
            Self::Load => format!("{value:.1}"),
        }
    }

    /// The top of the graph: room above the critical limit, whatever the spikes did.
    pub fn scale(self, critical: f64) -> f32 {
        match self {
            Self::Memory => 100.0,
            _ => ((critical * 1.25 / 10.0).ceil() * 10.0) as f32,
        }
    }

    /// Everything recorded about it, in about as many columns as fit the setup page.
    pub fn record(self, samples: &[MetricSample], now: i64) -> Series {
        const COLUMNS: i64 = 92;
        let first = samples.first().map_or(now, |s| s.at);
        let width = ((now - first) / COLUMNS + 1).max(30);
        let worst = if self.low_is_bad() {
            f32::min
        } else {
            f32::max
        };
        columns(samples, (COLUMNS as usize, width), now, worst, |s| {
            Some(self.read(s))
        })
    }

    /// The value that half of all readings stay under.
    pub fn usual(self, samples: &[MetricSample]) -> Option<f64> {
        let mut all: Vec<f64> = samples.iter().map(|s| self.read(s)).collect();
        all.sort_by(f64::total_cmp);
        all.get(all.len() / 2).copied()
    }

    /// When supadog would have spoken up with this limit, oldest first.
    pub fn moments(self, samples: &[MetricSample], limit: f64) -> Vec<Moment> {
        let mut out: Vec<Moment> = Vec::new();
        for s in samples.iter().filter(|s| self.past(self.read(s), limit)) {
            match out.last_mut() {
                Some(last) if s.at - last.to <= SAME_MOMENT => last.to = s.at,
                _ => out.push(Moment {
                    from: s.at,
                    to: s.at,
                }),
            }
        }
        out
    }

    /// The limits that suit this Mac: the usual ones for its size, moved only as far as its own
    /// history asks for. A limit that speaks up more than about once a day gets ignored.
    pub fn advise(self, samples: &[MetricSample], ram_gb: Option<f64>) -> Advice {
        // The far end is where staying quiet would hide real trouble.
        let (usual, critical, far) = match self {
            Self::Memory => (18.0, 8.0, 10.0),
            Self::Swap => {
                let ram = ram_gb.unwrap_or(32.0);
                let usual = (ram * 0.75).round().max(2.0);
                (usual, (ram * 1.06).round().max(3.0), (ram * 1.25).round())
            }
            Self::Load => (8.0, 24.0, 16.0),
        };
        let watched = match (samples.first(), samples.last()) {
            (Some(first), Some(last)) => last.at - first.at,
            _ => 0,
        };
        let days = (watched as f64 / DAY).max(1.0);
        let a_day = |limit: f64| self.moments(samples, limit).len() as f64 / days;
        let toward = if far > usual { 1.0 } else { -1.0 };
        let mut warn = usual;
        if watched >= ENOUGH_HISTORY {
            while a_day(warn) > 1.0 && warn != far {
                warn += toward;
            }
        }
        // Critical is where supadog acts by itself, so it keeps its distance from the warning.
        let critical = if self.low_is_bad() {
            critical
        } else {
            f64::max(critical, (warn * 1.3).ceil())
        };
        let basis = if watched < ENOUGH_HISTORY {
            Basis::Size
        } else if warn == usual {
            Basis::Usual
        } else if a_day(warn) > 1.0 {
            Basis::Strained { a_day: a_day(warn) }
        } else {
            Basis::Moved {
                usual,
                a_day: a_day(usual),
            }
        };
        Advice {
            warn,
            critical,
            basis,
        }
    }
}

/// A stretch of time past a limit, in seconds since the Unix epoch.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Moment {
    pub from: i64,
    pub to: i64,
}

/// A length of time in words: "12 min", "1 h 38 min", "2 days".
pub fn minutes_label(seconds: i64) -> String {
    match seconds / 60 {
        0 => "a moment".into(),
        m if m < 60 => format!("{m} min"),
        m if m < 48 * 60 && m % 60 == 0 => format!("{} h", m / 60),
        m if m < 48 * 60 => format!("{} h {} min", m / 60, m % 60),
        m => format!("{} days", m / (24 * 60)),
    }
}

/// Recommended limits, and what they rest on.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Advice {
    pub warn: f64,
    pub critical: f64,
    pub basis: Basis,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Basis {
    /// Too little history, so only the size of the Mac counts.
    Size,
    /// The usual limit, which history agrees with.
    Usual,
    /// The usual limit would speak up this often.
    Moved { usual: f64, a_day: f64 },
    /// As far as it should go, and still this often.
    Strained { a_day: f64 },
}

impl Advice {
    pub fn why(&self, gauge: Gauge, ram_gb: Option<f64>) -> String {
        let size = ram_gb.map_or("this Mac".into(), |gb| format!("a Mac with {gb:.0} GB"));
        let usual = match gauge {
            Gauge::Swap => format!("The usual limits for {size}"),
            _ => "The usual limits".into(),
        };
        let times = |a_day: f64| format!("{:.0} times a day", a_day.max(2.0));
        match self.basis {
            Basis::Size => {
                format!("{usual}. Look again in Settings once supadog has watched for a day.")
            }
            Basis::Usual => format!("{usual}, and rarely reached here."),
            Basis::Moved { usual, a_day } => format!(
                "The usual {} would speak up about {} here. This keeps it to the worst.",
                gauge.write_limit(usual),
                times(a_day)
            ),
            Basis::Strained { a_day } => format!(
                "Even here it would speak up about {}. This Mac is often short of {}.",
                times(a_day),
                if gauge == Gauge::Load {
                    "CPU"
                } else {
                    "memory"
                }
            ),
        }
    }
}

/// Settings the window can edit.
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub warn_free_pct: f64,
    pub emergency_free_pct: f64,
    pub warn_swap_gb: f64,
    pub emergency_swap_gb: f64,
    pub warn_load: f64,
    pub emergency_load: f64,
    pub simulator_stuck: i64,
    pub emergency_close_idle_apps: bool,
    pub include_pids: bool,
    pub include_command_lines: bool,
    pub onboarding_completed: bool,
    pub sounds: bool,
    pub bar: BarText,
    pub look: Look,
}

impl Settings {
    pub fn from_config(cfg: &Value) -> Self {
        use supadog_core::config::{cfg_bool, cfg_f64, cfg_i64};
        let limit = |key: &str, default: f64| cfg_f64(cfg, &["thresholds", key], default);
        Self {
            warn_free_pct: limit("warn_free_pct", 18.0),
            emergency_free_pct: limit("emergency_free_pct", 8.0),
            warn_swap_gb: limit("warn_swap_gb", 24.0),
            emergency_swap_gb: limit("emergency_swap_gb", 34.0),
            warn_load: limit("warn_load_per_core", 8.0),
            emergency_load: limit("emergency_load_per_core", 24.0),
            simulator_stuck: cfg_i64(cfg, &["actions", "simulator_stuck_threshold"], 5),
            emergency_close_idle_apps: cfg_bool(
                cfg,
                &["actions", "emergency_close_idle_apps"],
                true,
            ),
            include_pids: cfg_bool(cfg, &["privacy", "include_pids"], false),
            include_command_lines: cfg_bool(cfg, &["privacy", "include_command_lines"], false),
            onboarding_completed: cfg_bool(cfg, &["ui", "onboarding_completed"], false),
            sounds: cfg_bool(cfg, &["ui", "sounds"], true),
            bar: {
                let id = supadog_core::config::cfg_str(cfg, &["ui", "menu_bar"], "icon");
                BarText::ALL
                    .into_iter()
                    .find(|b| b.id() == id)
                    .unwrap_or_default()
            },
            look: {
                let id = supadog_core::config::cfg_str(cfg, &["ui", "appearance"], "system");
                Look::ALL
                    .into_iter()
                    .find(|l| l.id() == id)
                    .unwrap_or_default()
            },
        }
    }

    pub fn to_patch(&self) -> Value {
        serde_json::json!({
            "thresholds": {
                "warn_free_pct": self.warn_free_pct,
                "emergency_free_pct": self.emergency_free_pct,
                "warn_swap_gb": self.warn_swap_gb,
                "emergency_swap_gb": self.emergency_swap_gb,
                "warn_load_per_core": self.warn_load,
                "emergency_load_per_core": self.emergency_load,
            },
            "actions": {
                "simulator_stuck_threshold": self.simulator_stuck,
                "emergency_close_idle_apps": self.emergency_close_idle_apps,
            },
            "privacy": {
                "include_pids": self.include_pids,
                "include_command_lines": self.include_command_lines,
            },
            "ui": {
                "onboarding_completed": self.onboarding_completed,
                "sounds": self.sounds,
                "menu_bar": self.bar.id(),
                "appearance": self.look.id(),
            },
        })
    }

    pub fn value(&self, limit: Limit) -> f64 {
        match limit {
            Limit::WarnFree => self.warn_free_pct,
            Limit::EmergencyFree => self.emergency_free_pct,
            Limit::WarnSwap => self.warn_swap_gb,
            Limit::EmergencySwap => self.emergency_swap_gb,
            Limit::WarnLoad => self.warn_load,
            Limit::EmergencyLoad => self.emergency_load,
            Limit::SimulatorStuck => self.simulator_stuck as f64,
        }
    }

    /// Move a limit one step. The critical limit always stays beyond the warning one.
    pub fn step(&mut self, limit: Limit, up: bool) {
        self.set(limit, self.value(limit) + if up { 1.0 } else { -1.0 });
    }

    /// Put a limit at a whole number, as far as the other one allows.
    pub fn set(&mut self, limit: Limit, to: f64) {
        let to = to.round();
        match limit {
            Limit::WarnFree => self.warn_free_pct = to.clamp(self.emergency_free_pct + 1.0, 60.0),
            Limit::EmergencyFree => {
                self.emergency_free_pct = to.clamp(2.0, self.warn_free_pct - 1.0)
            }
            Limit::WarnSwap => self.warn_swap_gb = to.clamp(1.0, self.emergency_swap_gb - 1.0),
            Limit::EmergencySwap => {
                self.emergency_swap_gb = to.clamp(self.warn_swap_gb + 1.0, 256.0)
            }
            Limit::WarnLoad => self.warn_load = to.clamp(1.0, self.emergency_load - 1.0),
            Limit::EmergencyLoad => self.emergency_load = to.clamp(self.warn_load + 1.0, 100.0),
            Limit::SimulatorStuck => self.simulator_stuck = (to as i64).clamp(2, 50),
        }
    }

    /// Both limits of a gauge at once, so that neither holds the other back.
    pub fn set_both(&mut self, gauge: Gauge, warn: f64, critical: f64) {
        match gauge {
            Gauge::Memory => (self.warn_free_pct, self.emergency_free_pct) = (warn, critical),
            Gauge::Swap => (self.warn_swap_gb, self.emergency_swap_gb) = (warn, critical),
            Gauge::Load => (self.warn_load, self.emergency_load) = (warn, critical),
        }
    }

    pub fn limits_of(&self, gauge: Gauge) -> (f64, f64) {
        let (warn, critical) = gauge.limits();
        (self.value(warn), self.value(critical))
    }
}

/// Format a JSON number with fixed decimals, returning `"—"` when null or missing.
pub fn fmt_num(value: &Value, decimals: usize) -> String {
    match value.as_f64() {
        Some(v) => format!("{v:.decimals$}"),
        None => "—".to_string(),
    }
}

/// Extract the trailing directory name from a worktree/cwd JSON string.
pub fn worktree_basename(value: &Value) -> String {
    let raw = value.as_str().unwrap_or("").trim_end_matches('/');
    if raw.is_empty() {
        return "—".to_string();
    }
    raw.rsplit('/').next().unwrap_or(raw).to_string()
}

pub fn session_is_pooled(session: &Value) -> bool {
    session["shared_pool"].as_bool() == Some(true)
}

/// Displayed RSS label. Pooled sessions never show a per-chat RSS copied from a pool.
pub fn session_rss_label(session: &Value) -> String {
    if session_is_pooled(session) {
        return match session["reported_rss_mb"].as_f64() {
            Some(reported) => format!("pooled (reported {reported:.0} MB, not summed)"),
            None => "pooled".to_string(),
        };
    }
    match session["rss_mb"].as_f64() {
        Some(mb) => format!("{mb:.0} MB"),
        None => "—".to_string(),
    }
}

/// Short memory label for lists. A pooled chat has no memory figure of its own.
pub fn session_memory_label(session: &Value) -> String {
    if session_is_pooled(session) {
        return "shared".into();
    }
    match session["rss_mb"].as_f64() {
        Some(mb) => size_label(mb),
        None => "—".into(),
    }
}

pub fn filter_sessions(sessions: &[Value], harness: Option<&str>) -> Vec<Value> {
    match harness {
        None => sessions.to_vec(),
        Some(h) => sessions
            .iter()
            .filter(|s| s["harness"].as_str() == Some(h))
            .cloned()
            .collect(),
    }
}

/// Count sessions matching each tab in `HARNESS_FILTERS`.
pub fn harness_counts(sessions: &[Value]) -> Vec<(Option<&'static str>, &'static str, usize)> {
    HARNESS_FILTERS
        .iter()
        .map(|(label, key)| {
            let count = match key {
                None => sessions.len(),
                Some(h) => sessions
                    .iter()
                    .filter(|s| s["harness"].as_str() == Some(*h))
                    .count(),
            };
            (*key, *label, count)
        })
        .collect()
}

pub fn age_label(seconds: f64) -> String {
    match seconds {
        s if s < 90.0 => format!("{s:.0} s"),
        s if s < 5400.0 => format!("{:.0} min", s / 60.0),
        s if s < 172_800.0 => format!("{:.0} h", s / 3600.0),
        s => format!("{:.0} days", s / 86_400.0),
    }
}

/// Compute a stale indicator string from the snapshot's observed age or remote `stale` flag.
pub fn stale_label(status: &Value, now_age_seconds: Option<f64>) -> Option<String> {
    let stale_after = status["stale_after_seconds"].as_f64().unwrap_or(120.0);
    let age = now_age_seconds.or_else(|| status["age_seconds"].as_f64());
    if status["stale"].as_bool() == Some(true) {
        return match age {
            Some(a) => Some(format!("{} old", age_label(a))),
            None => Some("out of date".to_string()),
        };
    }
    match age {
        None => Some("no data yet".to_string()),
        Some(a) if a > stale_after => Some(format!("{} old", age_label(a))),
        _ => None,
    }
}

/// Whether several chats run on this workload. An app's own rollup is marked shared as well, but
/// no chat runs on it.
pub fn is_chat_server(workload: &Value) -> bool {
    match workload["attribution"].as_str() {
        Some(kind) => kind == "shared-pool",
        None => workload["shared"].as_bool() == Some(true) && workload["kind"] != "app",
    }
}

/// How the memory shown for a workload or chat was counted.
pub fn attribution_explanation(item: &Value, is_workload: bool) -> &'static str {
    if is_workload {
        match item["attribution"].as_str().unwrap_or("") {
            "shared-pool" => "Several chats share this server. Its memory is counted once, here.",
            "app-rollup" => "All processes of this app that no chat claims.",
            _ if item["shared"].as_bool() == Some(true) => {
                "Several chats share this server. Its memory is counted once, here."
            }
            _ => "Its own processes. No memory is shared with other rows.",
        }
    } else if session_is_pooled(item) {
        "This chat runs on a shared server. The server's memory is on the Programs page and is never added up per chat."
    } else {
        "This chat has its own processes, so the memory shown belongs to it alone."
    }
}

/// PID preview for the detail pane. Always omitted for remote peers; local peers show up to 8 PIDs
/// only when privacy settings included them in the snapshot.
pub fn detail_pid_preview(workload: &Value, is_remote: bool) -> Option<String> {
    if is_remote {
        return None;
    }
    let pids = workload["pids"].as_array()?;
    if pids.is_empty() {
        return None;
    }
    let shown: Vec<String> = pids
        .iter()
        .take(8)
        .filter_map(|v| v.as_i64().map(|p| p.to_string()))
        .collect();
    if shown.is_empty() {
        return None;
    }
    if pids.len() > shown.len() {
        Some(format!(
            "{} (+{} more)",
            shown.join(", "),
            pids.len() - shown.len()
        ))
    } else {
        Some(shown.join(", "))
    }
}

/// Plain name for a kind of cleanup.
/// What was done, for the list of past cleanups.
fn past_action(action: &str) -> &'static str {
    match action {
        "kill_stuck_simctl" => "Ended a stuck simulator command",
        "kill_wedged_simulator" => "Ended a frozen simulator",
        "kill_detached_ao_host" => "Ended a leftover chat host",
        "exit_idle_ao_session" => "Closed an idle chat",
        "close_idle_app" | "quit_app" => "Quit an app",
        "stop_dev_server" => "Stopped an idle dev server",
        "free_disk_space" => "Freed disk space",
        _ => "Cleaned up",
    }
}

pub fn action_class_label(action: &str) -> &'static str {
    match action {
        "kill_stuck_simctl" => "stuck simulator command",
        "kill_wedged_simulator" => "frozen simulator",
        "kill_detached_ao_host" => "leftover chat host",
        "exit_idle_ao_session" => "idle chat",
        "close_idle_app" | "quit_app" => "idle app",
        "stop_dev_server" => "idle dev server",
        _ => "cleanup",
    }
}

pub fn resolve_selected_workload<'a>(
    selected: &SelectedItem,
    sessions_doc: &'a Value,
) -> Option<&'a Value> {
    let SelectedItem::Workload { id, kind } = selected else {
        return None;
    };
    sessions_doc["workloads"].as_array()?.iter().find(|w| {
        w["id"].as_str() == Some(id.as_str()) && w["kind"].as_str() == Some(kind.as_str())
    })
}

pub fn resolve_selected_session<'a>(
    selected: &SelectedItem,
    sessions_doc: &'a Value,
) -> Option<&'a Value> {
    let SelectedItem::Session { harness, id } = selected else {
        return None;
    };
    sessions_doc["sessions"].as_array()?.iter().find(|s| {
        s["harness"].as_str() == Some(harness.as_str()) && s["id"].as_str() == Some(id.as_str())
    })
}

pub fn selected_still_valid(selected: &SelectedItem, sessions_doc: &Value) -> bool {
    resolve_selected_workload(selected, sessions_doc).is_some()
        || resolve_selected_session(selected, sessions_doc).is_some()
}

/// Parse the last `max_lines` valid JSON objects from an audit JSONL text, newest first.
pub fn parse_jsonl_tail(text: &str, max_lines: usize) -> Vec<Value> {
    let mut parsed: Vec<Value> = text
        .lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .collect();
    if parsed.len() > max_lines {
        parsed = parsed.split_off(parsed.len() - max_lines);
    }
    parsed.reverse();
    parsed
}

/// Return the last `max_lines` non-empty lines from a log file, newest first.
pub fn parse_log_tail(text: &str, max_lines: usize) -> Vec<String> {
    let mut lines: Vec<String> = text
        .lines()
        .map(str::trim_end)
        .filter(|l| !l.is_empty())
        .map(ToOwned::to_owned)
        .collect();
    if lines.len() > max_lines {
        lines = lines.split_off(lines.len() - max_lines);
    }
    lines.reverse();
    lines
}

/// Read graph samples from `supadog.log`. The watchdog writes one line per pass:
/// `[2026-12-31T00:15:37Z] WARN free=14.6% swap=26.4/32.0GB load=9.4/8.1/6.8 cpu=41% procs=…`.
/// The log has the plain load average, so it is divided by `cores` here.
pub fn parse_log_history(text: &str, now: i64, cores: f64) -> Vec<MetricSample> {
    let mut out = Vec::new();
    for line in text.lines() {
        let Some((ts, body)) = line.strip_prefix('[').and_then(|l| l.split_once(']')) else {
            continue;
        };
        let Some(age) = supadog_core::util::parse_iso_age_seconds(ts) else {
            continue;
        };
        let field = |name: &str| {
            body.split_whitespace()
                .find_map(|t| t.strip_prefix(name)?.strip_prefix('='))
                .and_then(|v| v.split('/').next())
                .and_then(|v| v.trim_end_matches('%').parse::<f64>().ok())
        };
        let Some(free_pct) = field("free") else {
            continue;
        };
        out.push(MetricSample {
            at: now - age.round() as i64,
            free_pct,
            swap_gb: field("swap").unwrap_or(0.0),
            cpu_pct: field("cpu"),
            load_per_core: field("load").unwrap_or(0.0) / cores.max(1.0),
        });
    }
    out
}

/// A graph sample from the snapshot the window is showing.
pub fn sample_from_status(status: &Value, at: i64) -> Option<MetricSample> {
    let mem = &status["metrics"]["memory"];
    Some(MetricSample {
        at,
        free_pct: mem["free_pct"].as_f64()?,
        swap_gb: mem["swap_used_gb"].as_f64().unwrap_or(0.0),
        cpu_pct: status["metrics"]["cpu"]["used_pct"].as_f64(),
        load_per_core: status["metrics"]["load"]["per_core"]
            .as_f64()
            .unwrap_or(0.0),
    })
}

/// One past cleanup: what was done, why, and whether the user asked for it.
pub fn describe_audit(record: &Value) -> (&'static str, String, &'static str) {
    let by = if record["requested_by"].as_str() == Some("user") {
        "You"
    } else {
        "Watchdog"
    };
    (
        past_action(record["action"].as_str().unwrap_or("")),
        capital(record["reason"].as_str().unwrap_or("")),
        by,
    )
}

/// The text with its first letter in upper case.
pub fn capital(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or(String::new(), |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

/// How long a process has run, from the system's `[[days-]hours:]minutes:seconds`.
pub fn uptime_label(etime: &str) -> Option<String> {
    let (days, clock) = match etime.trim().split_once('-') {
        Some((days, clock)) => (days.parse::<f64>().ok()?, clock),
        None => (0., etime.trim()),
    };
    let mut seconds = 0.;
    for part in clock.split(':') {
        seconds = seconds * 60. + part.parse::<f64>().ok()?;
    }
    Some(age_label(days * 86_400. + seconds))
}

/// A path with the home folder written as `~`.
pub fn tidy_path(path: &str, home: &str) -> String {
    match path.strip_prefix(home) {
        Some(rest) if !home.is_empty() && (rest.is_empty() || rest.starts_with('/')) => {
            format!("~{rest}")
        }
        _ => path.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn tokens_add_up_by_column_chat_and_model() {
        use supadog_core::tokens::{Chat, Use};
        let now = 1_798_804_830;
        let used = |ago: i64, chat, model: &str, fresh, output| Use {
            at: now - ago,
            chat,
            model: model.into(),
            count: Count {
                fresh,
                output,
                cached: 1_000,
                answers: 1,
            },
        };
        let tokens = Tokens {
            chats: vec![
                Chat {
                    id: "a".into(),
                    t3: Some("t3-a".into()),
                    ..Chat::default()
                },
                Chat {
                    id: "b".into(),
                    ..Chat::default()
                },
            ],
            uses: vec![
                used(3 * 86_400, 0, "x/big-20261001", 500, 5),
                used(70, 1, "small", 30, 3),
                used(5, 0, "x/big-20261001", 100, 10),
                used(1, 0, "x/big-20261001", 100, 10),
            ],
        };
        let hour = token_history(&tokens, Range::Hour, now);
        assert_eq!(hour.values.len(), 60);
        assert_eq!(hour.latest(), Some(220.));
        assert_eq!(hour.values.iter().flatten().sum::<f32>(), 253.);
        let week = token_history(&tokens, Range::Week, now);
        assert_eq!(week.values.iter().flatten().sum::<f32>(), 758.);
        // A graph of an hour asked for live is the same one.
        assert_eq!(Range::Live.offered(true), Range::Hour);
        assert_eq!(Range::Week.offered(false), Range::Day);

        let spent = spent_by_id(&tokens, now);
        assert_eq!(spent["a"], spent["t3-a"]);
        assert_eq!(spent["a"].map(|c| c.new_tokens()), [220, 725]);

        let parts = model_parts(&tokens.by_model(0, now + 1, None));
        assert_eq!(
            (parts[0].name.as_str(), parts[0].label.as_str()),
            ("big", "725")
        );
        assert_eq!(parts[0].note, "3 answers, 25 written");
        let many: Vec<_> = (1..9u64)
            .map(|i| {
                (
                    format!("m{i}"),
                    Count {
                        fresh: 9 - i,
                        ..Count::default()
                    },
                )
            })
            .collect();
        let parts = model_parts(&many);
        assert_eq!((parts.len(), parts[5].name.as_str()), (6, "3 others"));
        assert!((parts.iter().map(|p| p.share).sum::<f64>() - 1.).abs() < 1e-9);
        assert_eq!(model_parts(&many[..6]).len(), 6);
    }

    #[test]
    fn token_counts_stay_short() {
        for (n, label) in [
            (0., "0"),
            (950., "950"),
            (1_200., "1K"),
            (999_900., "1.0M"),
            (3_440_000., "3.4M"),
            (732_000_000., "732M"),
            (6_086_000_000., "6.1B"),
        ] {
            assert_eq!(token_label(n), label);
        }
    }

    #[test]
    fn parts_add_up_to_the_whole() {
        let metrics = json!({
            "memory": {
                "total_gb": 32.0, "swap_used_gb": 3.0, "swap_total_gb": 4.0,
                "vm": {"active_gb": 12.0, "inactive_gb": 7.0, "speculative_gb": 1.0, "wired_gb": 4.0,
                       "compressor_gb": 6.0, "compressed_gb": 15.0, "free_gb": 2.0},
            },
            "cpu": {"used_pct": 40.0, "user_pct": 30.0, "system_pct": 10.0},
        });
        for stat in [Stat::Memory, Stat::Cpu, Stat::Swap] {
            let parts = parts_of(stat, &metrics);
            let sum: f64 = parts.iter().map(|p| p.share).sum();
            assert!((sum - 1.).abs() < 1e-9, "{stat:?} adds up to {sum}");
            assert!(parts.last().is_some_and(|p| p.spare));
        }
        assert_eq!(parts_of(Stat::Memory, &metrics)[3].label, "8.0 GB");
        assert_eq!(parts_of(Stat::Swap, &metrics)[0].share, 0.75);
        // Other machines, and Linux, say less. Then nothing is made up.
        for stat in [Stat::Memory, Stat::Cpu, Stat::Swap, Stat::Network] {
            assert!(parts_of(stat, &json!({})).is_empty());
        }
    }

    #[test]
    fn a_held_order_survives_new_numbers() {
        let item = |id: &&str| SelectedItem::Workload {
            id: id.to_string(),
            kind: "app".into(),
        };
        let held: Vec<_> = ["a", "b", "gone", "c"].iter().map(item).collect();
        let mut list = ["new", "c", "a", "newer", "b"];
        hold_order(&mut list, item, &held);
        assert_eq!(list, ["a", "b", "c", "new", "newer"]);
        let mut free = ["c", "a"];
        hold_order(&mut free, item, &[]);
        assert_eq!(free, ["c", "a"]);
    }

    #[test]
    fn the_ear_goes_up_when_there_is_something_to_do() {
        let summary = |level: &str, ready| TraySummary {
            level: level.into(),
            ready,
            ..TraySummary::default()
        };
        assert!(!summary("OK", None).alert());
        assert!(!summary("OK", Some(0)).alert());
        assert!(summary("OK", Some(2)).alert());
        assert!(summary("WARN", Some(0)).alert());
    }

    fn candidate(action: &str, tier: Tier, title: &str) -> Candidate {
        Candidate {
            key: format!("{action}|1"),
            action: action.into(),
            tier,
            title: title.into(),
            detail: String::new(),
            verb: "Clean".into(),
            rss_mb: 600.0,
            processes: 3,
        }
    }

    #[test]
    fn deleting_says_what_goes_and_that_it_is_final() {
        let item = |title: &str| Reclaim {
            id: "x".into(),
            key: "x".into(),
            group: supadog_core::disk::Group::Cache,
            tier: Tier::Safe,
            title: title.into(),
            detail: "Downloaded again when needed".into(),
            path: None,
            mb: 2048.0,
            blocked: None,
        };
        let one = Pending::Disk(vec![item("npm downloads")]);
        assert_eq!(one.title(), "Delete “npm downloads”?");
        assert_eq!(
            one.lines(),
            ["npm downloads, 2.0 GB. Downloaded again when needed"]
        );
        assert_eq!(one.verb(), "Delete");
        assert!(one.safety_note().unwrap().contains("not go to the Trash"));
        let two = Pending::Disk(vec![item("a"), item("b")]);
        assert_eq!(two.title(), "Delete 2 caches?");
    }

    #[test]
    fn shortcuts_follow_the_sidebar() {
        for (i, page) in Page::ALL.iter().enumerate() {
            assert_eq!(page.digit(), i + 1);
        }
    }

    #[test]
    fn pooled_session_never_shows_copied_rss() {
        let pooled = json!({"shared_pool": true, "rss_mb": null, "reported_rss_mb": 512.0});
        let label = session_rss_label(&pooled);
        assert!(label.contains("pooled"), "{label}");
        assert!(label.contains("not summed"), "{label}");
        assert_eq!(session_memory_label(&pooled), "shared");
        let bare_pool = json!({"shared_pool": true, "rss_mb": null, "reported_rss_mb": null});
        assert_eq!(session_rss_label(&bare_pool), "pooled");
        let unique = json!({"shared_pool": false, "rss_mb": 128.0});
        assert_eq!(session_rss_label(&unique), "128 MB");
        assert_eq!(session_memory_label(&unique), "128 MB");
        let missing = json!({"shared_pool": false, "rss_mb": null});
        assert_eq!(session_rss_label(&missing), "—");
        assert_eq!(session_memory_label(&missing), "—");
    }

    #[test]
    fn only_chat_servers_are_shared_by_chats() {
        let app = json!({"kind": "app", "shared": true, "attribution": "app-rollup"});
        let pool = json!({"kind": "pool", "shared": true, "attribution": "shared-pool"});
        let chat = json!({"kind": "claude", "shared": false, "attribution": "process-tree"});
        assert!(!is_chat_server(&app));
        assert!(is_chat_server(&pool));
        assert!(!is_chat_server(&chat));
    }

    #[test]
    fn sessions_filter_and_counts() {
        let sessions = vec![
            json!({"harness": "ao", "id": "a1"}),
            json!({"harness": "t3", "id": "t1"}),
            json!({"harness": "t3", "id": "t2"}),
            json!({"harness": "claude", "id": "c1"}),
        ];
        assert_eq!(filter_sessions(&sessions, Some("claude")).len(), 1);
        assert_eq!(filter_sessions(&sessions, Some("t3")).len(), 2);
        assert_eq!(filter_sessions(&sessions, Some("codex")).len(), 0);
        assert_eq!(filter_sessions(&sessions, None).len(), 4);
        let counts: Vec<usize> = harness_counts(&sessions).iter().map(|c| c.2).collect();
        assert_eq!(counts, vec![4, 1, 2, 0, 1, 0]);
    }

    #[test]
    fn stale_presentation_local_and_remote() {
        let status = json!({"stale_after_seconds": 120});
        assert_eq!(stale_label(&status, Some(30.0)), None);
        assert_eq!(stale_label(&status, Some(300.0)).unwrap(), "5 min old");
        assert!(stale_label(&status, None).is_some());
        let remote_stale = json!({"stale": true, "age_seconds": 245.2, "stale_after_seconds": 120});
        assert_eq!(stale_label(&remote_stale, None).unwrap(), "4 min old");
        let remote_fresh = json!({"stale": false, "age_seconds": 12.0, "stale_after_seconds": 120});
        assert_eq!(stale_label(&remote_fresh, None), None);
    }

    #[test]
    fn null_safe_formatters_never_emit_null() {
        assert_eq!(fmt_num(&Value::Null, 1), "—");
        assert_eq!(fmt_num(&json!(14.26), 1), "14.3");
        assert_eq!(size_label(256.4), "256 MB");
        assert_eq!(size_label(2048.0), "2.0 GB");
        assert_eq!(worktree_basename(&Value::Null), "—");
        assert_eq!(
            worktree_basename(&json!("/Users/dev/worktrees/supadog/")),
            "supadog"
        );
    }

    #[test]
    fn detail_selection_and_remote_pid_privacy() {
        let doc = json!({
            "workloads": [
                {"kind": "claude", "id": "c1", "attribution": "process-tree", "pids": [100, 101, 102]},
                {"kind": "pool", "id": "t3-pool", "shared": true, "attribution": "shared-pool"}
            ],
            "sessions": [{"harness": "t3", "id": "th-1", "shared_pool": true}]
        });
        let sel_wl = SelectedItem::Workload {
            id: "c1".into(),
            kind: "claude".into(),
        };
        let wl = resolve_selected_workload(&sel_wl, &doc).unwrap();
        assert_eq!(
            detail_pid_preview(wl, false).as_deref(),
            Some("100, 101, 102")
        );
        assert_eq!(detail_pid_preview(wl, true), None);
        assert!(selected_still_valid(&sel_wl, &doc));
        let missing = SelectedItem::Session {
            harness: "ao".into(),
            id: "gone".into(),
        };
        assert!(!selected_still_valid(&missing, &doc));
        let sel_sess = SelectedItem::Session {
            harness: "t3".into(),
            id: "th-1".into(),
        };
        let sess = resolve_selected_session(&sel_sess, &doc).unwrap();
        assert!(attribution_explanation(sess, false).contains("never added up"));
    }

    #[test]
    fn confirmation_names_every_action_and_the_recheck() {
        let safe = candidate("kill_wedged_simulator", Tier::Safe, "Frozen iOS Simulator");
        let chat = candidate("exit_idle_ao_session", Tier::Safe, "Fix login");
        let app = Candidate {
            verb: "Quit".into(),
            ..candidate("close_idle_app", Tier::Optional, "Firefox")
        };
        let all = Pending::Clean(vec![safe.clone(), chat, app.clone()]);
        assert_eq!(all.title(), "Clean up 3 items?");
        let lines = all.lines().join("\n");
        assert!(
            lines.contains("ends a frozen simulator (3 processes)"),
            "{lines}"
        );
        assert!(
            lines.contains("closes this idle Agent Orchestrator chat"),
            "{lines}"
        );
        assert!(lines.contains("asks the app to quit"), "{lines}");
        assert!(all.safety_note().unwrap().contains("start time"));

        assert_eq!(Pending::Clean(vec![app.clone()]).title(), "Quit “Firefox”?");
        assert_eq!(Pending::Clean(vec![app.clone()]).verb(), "Quit");
        let (ready, optional) = split_candidates(&[app.clone(), safe.clone()]);
        assert_eq!((ready, optional), (vec![safe], vec![app]));

        let rm = Pending::Docker {
            action: "rm",
            id: "x".into(),
            name: "db".into(),
        };
        assert_eq!(rm.title(), "Remove “db”?");
        assert!(rm.lines()[0].contains("lost"));
    }

    #[test]
    fn rows_only_offer_their_own_cleanup() {
        let mut chat = candidate("exit_idle_ao_session", Tier::Optional, "Fix login");
        chat.key = "exit_idle_ao_session|ao-1".into();
        let all = [chat, candidate("close_idle_app", Tier::Optional, "Firefox")];
        let session = |harness: &str, id: &str| json!({"harness": harness, "id": id});
        assert!(candidate_for_session(&all, &session("ao", "ao-1")).is_some());
        assert!(candidate_for_session(&all, &session("ao", "ao-2")).is_none());
        assert!(candidate_for_session(&all, &session("t3", "ao-1")).is_none());
        assert!(candidate_for_workload(&all, &json!({"title": "firefox"})).is_some());
        assert!(candidate_for_workload(&all, &json!({"title": "Fix login"})).is_none());
    }

    #[test]
    fn results_are_reported_honestly() {
        let result = |outcome, freed_mb| CleanResult {
            title: "x".into(),
            outcome,
            detail: String::new(),
            freed_mb,
        };
        assert_eq!(
            summarize_results(&[
                result(Outcome::Done, 1500.0),
                result(Outcome::Skipped, 0.0),
                result(Outcome::Failed, 0.0),
            ]),
            "Cleaned 1, freeing about 1.5 GB. 1 left alone. 1 could not be cleaned"
        );
        assert_eq!(
            summarize_results(&[result(Outcome::Skipped, 0.0)]),
            "1 left alone"
        );
    }

    #[test]
    fn reasons_read_as_sentences() {
        let status = json!({"reasons": ["free_pct=14.6<=18", "swap_used_gb=26.4>=24", "memory_pressure=warning", "odd"]});
        assert_eq!(
            explain_reasons(&status),
            vec![
                "Only 14.6% of memory is free (limit 18%)",
                "Swap is at 26.4 GB (limit 24 GB)",
                "macOS reports memory pressure",
                "odd",
            ]
        );
    }

    #[test]
    fn tray_summary_covers_every_level() {
        let doc = json!({"sessions": [
            {"title": "Pooled", "shared_pool": true},
            {"title": "Big chat", "rss_mb": 900.0},
        ]});
        let mut ok = TraySummary::from_status(
            &json!({"level": "OK", "metrics": {"memory": {"free_pct": 44.2, "swap_used_gb": 2.0}, "cpu": {"used_pct": 12.0}}, "workloads": [{"title": "T3 server", "rss_mb": 900.0}]}),
            &doc,
        );
        assert_eq!(ok.title(), "", "a healthy machine keeps the menu bar quiet");
        assert_eq!(ok.status_line(), "Healthy");
        assert_eq!(ok.detail_line(), "44% memory free, CPU 12%, Swap 2.0 GB");
        assert_eq!(ok.top, vec!["T3 server  900 MB"]);
        assert_eq!(ok.chats, vec!["Big chat  900 MB", "Pooled  shared"]);
        assert_eq!(ok.clean_label(), "Looking for Things to Clean…");
        ok.ready = Some(0);
        assert_eq!(ok.clean_label(), "Nothing to Clean Up");
        ok.ready = Some(3);
        ok.ready_mb = 2048.0;
        assert_eq!(ok.clean_label(), "Clean Up 3 Items (2.0 GB)…");
        ok.bar = BarText::Memory;
        assert_eq!(ok.title(), "44%");
        ok.bar = BarText::Cpu;
        assert_eq!(ok.title(), "12%");

        let mut bad = TraySummary::from_status(&json!({"level": "EMERGENCY"}), &json!({}));
        bad.stale = true;
        assert_eq!(bad.title(), "Critical");
        assert_eq!(bad.status_line(), "Critical (out of date)");
        assert_eq!(TraySummary::default().status_line(), "Checking this Mac");
    }

    #[test]
    fn log_history_and_gaps() {
        let now = 1_800_000_000;
        let log = "noise\n[2026-12-31T00:10:00Z] OK free=32.0% swap=4.2/32.0GB load=16.0/2.9/2.4 procs=510 stuck=0\n\
                   [2026-12-31T00:15:37Z] WARN free=14.6% swap=26.4/32.0GB load=9.4/8.1/6.8 cpu=41% procs=612 stuck=12\n";
        let hist = parse_log_history(log, now, 8.0);
        assert_eq!(hist.len(), 2);
        assert_eq!(hist[0].cpu_pct, None);
        assert_eq!(hist[0].load_per_core, 2.0);
        assert_eq!(hist[1].cpu_pct, Some(41.0));
        assert_eq!(hist[1].swap_gb, 26.4);

        let sample = |at, free_pct| MetricSample {
            at,
            free_pct,
            swap_gb: 0.0,
            cpu_pct: None,
            load_per_core: 0.0,
        };
        let samples = [
            sample(now - 99_999, 99.0),
            sample(now - 600, 40.0),
            sample(now - 70, 30.0),
            sample(now - 12, 20.0),
            sample(now - 5, 10.0),
        ];
        let low = history(&samples, Range::Hour, now, f32::min, |s| Some(s.free_pct));
        assert_eq!(low.values.len(), 120);
        assert!(low.times.windows(2).all(|w| w[1] - w[0] == 30));
        assert_eq!(low.latest(), Some(10.0), "the worst of two in one column");
        assert_eq!((low.lowest(), low.highest()), (Some(10.0), Some(40.0)));
        assert_eq!(
            low.values.iter().flatten().count(),
            4,
            "one late pass is bridged, longer gaps stay empty"
        );
        let cpu = history(&samples, Range::Hour, now, f32::max, |s| s.cpu_pct);
        assert_eq!(cpu.latest(), None);
    }

    #[test]
    fn live_series_ends_now_and_shows_sleep_as_a_gap() {
        let beat = |at, cpu| Beat {
            at,
            pulse: Pulse {
                cpu_pct: Some(cpu),
                ..Pulse::default()
            },
        };
        // 100 to 104 with one late timer, then ten seconds asleep.
        let beats = VecDeque::from([beat(97, 1.0), beat(100, 2.0), beat(110, 3.0)]);
        let s = live(&beats, 8, |p| p.cpu_pct);
        assert_eq!(
            s.values,
            vec![
                None,
                Some(1.0),
                Some(2.0),
                None,
                None,
                None,
                None,
                Some(3.0)
            ]
        );
        assert_eq!(s.times.last(), Some(&110));
        assert!(s.times.windows(2).all(|w| w[0] < w[1]), "{:?}", s.times);
        assert_eq!(live(&VecDeque::new(), 5, |p| p.cpu_pct).values.len(), 5);
    }

    #[test]
    fn graph_ceilings_are_round() {
        assert_eq!(ceiling(4.6, 1.0), 10.0);
        assert_eq!(ceiling(1.7, 1.0), 2.0);
        assert_eq!(ceiling(0.0, 8.0), 10.0);
        assert_eq!(rate_label(1_540_000.0), "1.5 MB/s");
        assert_eq!(rate_label(900.0), "900 B/s");
    }

    #[test]
    fn programs_can_be_searched_and_sorted() {
        let all = [
            json!({"title": "Fix login", "harness": "claude", "rss_mb": 900.0, "cpu": 1.0}),
            json!({"title": "Firefox", "rss_mb": 300.0, "cpu": 80.0}),
        ];
        let names = |found: Vec<Value>| -> Vec<String> {
            found
                .iter()
                .map(|w| w["title"].as_str().unwrap().to_string())
                .collect()
        };
        assert_eq!(
            names(programs(&all, "", Sort::Memory)),
            ["Fix login", "Firefox"]
        );
        assert_eq!(
            names(programs(&all, "", Sort::Cpu)),
            ["Firefox", "Fix login"]
        );
        assert_eq!(names(programs(&all, " CLAUDE ", Sort::Cpu)), ["Fix login"]);
        assert!(programs(&all, "nothing", Sort::Cpu).is_empty());
    }

    #[test]
    fn limits_never_cross() {
        let mut s = Settings::from_config(&supadog_core::config::default_config());
        assert_eq!(s.warn_free_pct, 18.0);
        assert!(!s.onboarding_completed);
        for _ in 0..40 {
            s.step(Limit::WarnFree, false);
            s.step(Limit::WarnSwap, true);
            s.step(Limit::WarnLoad, true);
        }
        assert!(s.warn_free_pct > s.emergency_free_pct);
        assert!(s.warn_swap_gb < s.emergency_swap_gb);
        assert!(s.warn_load < s.emergency_load);
        s.step(Limit::SimulatorStuck, true);
        assert_eq!(s.value(Limit::SimulatorStuck), 6.0);
        s.sounds = false;
        s.bar = BarText::Cpu;
        s.look = Look::Dark;
        let cfg = supadog_core::config::deep_merge(
            &supadog_core::config::default_config(),
            &s.to_patch(),
        );
        assert_eq!(Settings::from_config(&cfg), s, "a save round-trips");
    }

    /// One reading every half minute for `hours`, as the watchdog takes them.
    fn watched(hours: i64, load: impl Fn(i64) -> f64) -> Vec<MetricSample> {
        (0..hours * 120)
            .map(|i| MetricSample {
                at: i * 30,
                free_pct: 50.0,
                swap_gb: 4.0,
                cpu_pct: None,
                load_per_core: load(i * 30),
            })
            .collect()
    }

    #[test]
    fn readings_close_together_are_one_moment() {
        // Ten minutes of trouble with a short break, then again three hours later.
        let samples = watched(6, |at| match at / 60 {
            10..14 | 16..20 | 200..201 => 9.0,
            _ => 1.0,
        });
        let found = Gauge::Load.moments(&samples, 8.0);
        assert_eq!(found.len(), 2);
        assert_eq!((found[0].from, found[0].to), (600, 1170));
        assert!(Gauge::Load.moments(&samples, 10.0).is_empty());
        // Free memory counts the other way round, and the limit itself is past it.
        assert_eq!(Gauge::Memory.moments(&samples, 50.0).len(), 1);
        assert!(Gauge::Memory.moments(&samples, 49.0).is_empty());
    }

    #[test]
    fn advice_moves_a_limit_only_as_far_as_history_asks() {
        // A short spike to 11 every two hours, for three days.
        let spiky = watched(72, |at| if at % 7200 == 0 { 11.0 } else { 1.0 });
        let advice = Gauge::Load.advise(&spiky, Some(32.0));
        assert_eq!((advice.warn, advice.critical), (12.0, 24.0));
        assert!(matches!(advice.basis, Basis::Moved { usual: 8.0, a_day } if a_day > 11.0));

        // The same Mac is calm about memory, so nothing moves there.
        let memory = Gauge::Memory.advise(&spiky, Some(32.0));
        assert_eq!((memory.warn, memory.critical), (18.0, 8.0));
        assert_eq!(memory.basis, Basis::Usual);

        // Too strained to fix by looking away: the limit stops where trouble is real.
        let strained = watched(72, |at| if at % 7200 == 0 { 90.0 } else { 1.0 });
        let advice = Gauge::Load.advise(&strained, None);
        assert_eq!(advice.warn, 16.0);
        assert!(matches!(advice.basis, Basis::Strained { .. }));
    }

    #[test]
    fn advice_without_history_goes_by_the_size_of_the_mac() {
        let swap = |gb: f64| {
            let advice = Gauge::Swap.advise(&[], Some(gb));
            assert_eq!(advice.basis, Basis::Size);
            (advice.warn, advice.critical)
        };
        assert_eq!(swap(32.0), (24.0, 34.0), "the defaults of the watchdog");
        assert_eq!(swap(8.0), (6.0, 8.0));
        assert_eq!(swap(64.0), (48.0, 68.0));
        // An hour is not enough to go by, however bad it was.
        let hour = watched(1, |_| 40.0);
        assert_eq!(Gauge::Load.advise(&hour, None).warn, 8.0);
    }

    #[test]
    fn a_line_stops_at_the_other_one() {
        let mut s = Settings::from_config(&supadog_core::config::default_config());
        s.set(Limit::WarnFree, 3.2);
        assert_eq!(s.warn_free_pct, 9.0);
        s.set(Limit::WarnFree, 42.4);
        s.set(Limit::EmergencyFree, 80.0);
        assert_eq!(s.limits_of(Gauge::Memory), (42.0, 41.0));
        s.set_both(Gauge::Swap, 48.0, 68.0);
        assert_eq!(s.limits_of(Gauge::Swap), (48.0, 68.0));
    }

    #[test]
    fn the_record_covers_everything_and_ends_now() {
        let samples = watched(60, |_| 1.0);
        let now = samples.last().unwrap().at;
        let series = Gauge::Load.record(&samples, now);
        assert!(series.times[0] <= 3600 && series.latest() == Some(1.0));
        assert!(series.values.iter().flatten().count() >= 90);
    }

    #[test]
    fn audit_lines_say_who_asked() {
        let user = json!({"action": "quit_app", "reason": "firefox, unused for 5 h", "requested_by": "user"});
        assert_eq!(
            describe_audit(&user),
            ("Quit an app", "Firefox, unused for 5 h".into(), "You")
        );
        let dog = json!({"action": "kill_stuck_simctl"});
        assert_eq!(
            describe_audit(&dog),
            ("Ended a stuck simulator command", String::new(), "Watchdog")
        );
    }

    #[test]
    fn uptimes_and_paths_read_easily() {
        assert_eq!(uptime_label("3-04:12:08").as_deref(), Some("3 days"));
        assert_eq!(uptime_label("02:41:19").as_deref(), Some("3 h"));
        assert_eq!(uptime_label("51:02").as_deref(), Some("51 min"));
        assert_eq!(uptime_label("?"), None);
        assert_eq!(tidy_path("/Users/sam/.codex", "/Users/sam"), "~/.codex");
        assert_eq!(
            tidy_path("/Users/samuel/x", "/Users/sam"),
            "/Users/samuel/x"
        );
        assert_eq!(tidy_path("/opt/x", ""), "/opt/x");
    }
}
