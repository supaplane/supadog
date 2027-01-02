//! What supadog knows, what the user is doing, and the pages that show it. The window and the
//! menu-bar popover both draw from [`Main`].

mod activity;
mod ai;
mod disk;
mod doctor;
mod frame;
mod home;
mod limits;
mod lists;
pub mod mini;
mod onboarding;
mod past;
mod services;
mod settings;
mod stat;

pub use mini::Mini;

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use gpui_kit::component::input::InputState;
use gpui_kit::prelude::*;
use gpui_kit::*;
use serde_json::{Value, json};
use supadog_core::ai::AiConfig;
use supadog_core::cleanup::{Candidate, CleanResult, Outcome};
use supadog_core::history::Past;
use supadog_core::inspector::RuntimeInspection;
use supadog_core::mcp::McpTarget;
use supadog_core::processes::{Breakdown, NetRates};
use supadog_core::pulse::Sampler;
use supadog_core::tokens::{Count, Tokens};
use supadog_ui::{Fold, Mood};

use crate::Tray;
use crate::data::{self, Snapshot};
use crate::model::{
    self, Advice, BarText, Beat, DoctorSnapshot, Gauge, Look, MetricSample, Page, Pending, Range,
    RemotePeerSummary, SelectedItem, Settings, Sort, Stat, TraySummary,
};
use crate::platform::{self, Sound};

/// Live readings kept in memory: ten minutes.
const BEATS: usize = 300;

/// Short message at the bottom of the window.
pub(crate) struct Notice {
    pub text: String,
    pub error: bool,
    id: u64,
}

pub struct Main {
    // What the machine looks like.
    status: Value,
    sessions_doc: Value,
    /// `None` until a live scan finishes, and always `None` for other machines.
    candidates: Option<Vec<Candidate>>,
    live: bool,
    runtime: Option<RuntimeInspection>,
    doctor: Option<DoctorSnapshot>,
    /// Readings from the watchdog's log, and from this window since.
    samples: Vec<MetricSample>,
    /// Readings taken every [`model::LIVE_STEP`] seconds.
    beats: VecDeque<Beat>,
    /// The processes behind each program on this machine.
    breakdown: Breakdown,
    /// What each process sends and receives. `None` until it has been measured.
    rates: Option<NetRates>,
    /// CPU use in percent since the last look: all, by programs, by the system.
    cpu_split: Option<(f64, f64, f64)>,
    /// What ran in the time the open reading looks back at.
    past: Option<Past>,
    past_generation: u64,
    /// What coding agents used this week. `None` until it has been counted.
    tokens: Option<Tokens>,
    /// The same for each chat, by every ID it goes by: within a day, and within a week.
    spent: HashMap<String, [Count; 2]>,
    /// Away while it counts.
    counter: Option<data::Counter>,
    remotes: Vec<RemotePeerSummary>,
    probing_remotes: bool,

    // Where the user is.
    page: Page,
    harness_filter: Option<String>,
    /// The reading opened for a closer look, and the page it was opened from.
    stat: Option<(Stat, Page)>,
    /// The moment picked in its graph.
    moment: Option<past::Span>,
    /// Keeps the open reading's processes current.
    watch: Option<Task<()>>,
    /// The order of the programs behind the open reading, kept while the pointer is on them.
    held: Vec<SelectedItem>,
    selected: Option<SelectedItem>,
    /// A row to open once its page is on screen.
    wanted: Option<SelectedItem>,
    selected_remote: Option<String>,
    range: Range,
    search: Entity<InputState>,
    sort: Sort,

    // What the user is doing.
    pending: Option<Pending>,
    /// The question was asked in the menu-bar popover, so it is shown there.
    asked_in_mini: bool,
    /// Keys of cleanup items, or container IDs, being worked on.
    working: Vec<String>,
    results: Vec<CleanResult>,
    /// Cleanups that worked, for the dog to nod at.
    cleaned: usize,
    notice: Option<Notice>,
    notice_count: u64,

    disk: disk::DiskState,

    settings: Settings,
    settings_generation: u64,
    /// The setup step on screen, while setup is open.
    onboarding: Option<usize>,
    /// The reading whose limits are on screen.
    gauge: Gauge,
    /// The limits that suit this machine, in the order of [`Gauge::ALL`].
    advice: [Advice; 3],
    /// The limits setup filled in by itself.
    suggested: Option<[(f64, f64); 3]>,

    ai: AiConfig,
    /// The provider whose form is open.
    ai_open: Option<&'static str>,
    ai_url: Entity<InputState>,
    ai_model: Entity<InputState>,
    ai_key: Entity<InputState>,
    ai_models: Vec<String>,
    ai_busy: bool,
    ai_answer: Option<String>,
    ai_show_prompt: bool,
    /// Plan providers whose command-line tool is installed.
    ai_plans: Vec<&'static str>,
    mcp_targets: Vec<McpTarget>,
    mcp_busy: Vec<String>,

    refreshing: bool,
    generation: u64,
    tray_generation: u64,
    hidden: bool,
    pub mini_open: bool,
    pub mini_closed: Option<Instant>,
    /// What the menu bar last showed.
    summary: TraySummary,
    dragging: bool,
    focus: FocusHandle,
    _tasks: [Task<()>; 2],
    _subscriptions: [Subscription; 2],
}

impl Main {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let appearance = cx.observe_window_appearance(window, |this, window, cx| {
            supadog_ui::apply_fold(this.fold(window), window, cx)
        });
        let focus = cx.focus_handle();
        focus.focus(window, cx);

        // With a menu-bar item, closing the window only hides it: supadog keeps watching.
        let view = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            if !cx.global::<Tray>().0.is_visible() {
                return true;
            }
            let _ = view.update(cx, |this, _| this.hidden = true);
            platform::hide_window(window);
            false
        });

        let (cfg, paths) = supadog_core::load_config();
        let settings = Settings::from_config(&cfg);
        let skip_setup =
            std::env::var_os("SUPADOG_SKIP_ONBOARDING").is_some_and(|v| v != "0" && !v.is_empty());
        let ai = supadog_core::ai::load_ai_config(&paths);
        let mut input = |hint: &str, secret: bool| {
            let hint = hint.to_string();
            cx.new(|cx| InputState::new(window, cx).placeholder(hint).masked(secret))
        };
        let ai_url = input("https://…/v1", false);
        let ai_model = input("Model name", false);
        let ai_key = input("Paste your key", true);
        let search = input("Find a program", false);
        let searching = cx.observe(&search, |_, _, cx| cx.notify());

        let mut this = Self {
            status: json!({}),
            sessions_doc: json!({"sessions": [], "workloads": []}),
            candidates: None,
            live: false,
            runtime: None,
            doctor: None,
            samples: Vec::new(),
            beats: VecDeque::new(),
            breakdown: Breakdown::default(),
            rates: None,
            cpu_split: None,
            past: None,
            past_generation: 0,
            tokens: None,
            spent: HashMap::new(),
            counter: Some(data::Counter::new()),
            remotes: Vec::new(),
            probing_remotes: false,
            page: Page::CleanUp,
            harness_filter: None,
            stat: None,
            moment: None,
            watch: None,
            held: Vec::new(),
            selected: None,
            wanted: None,
            selected_remote: None,
            range: Range::Live,
            search,
            sort: Sort::Memory,
            pending: None,
            asked_in_mini: false,
            working: Vec::new(),
            results: Vec::new(),
            cleaned: 0,
            notice: None,
            notice_count: 0,
            onboarding: (!settings.onboarding_completed && !skip_setup).then_some(0),
            gauge: Gauge::Memory,
            advice: Gauge::ALL.map(|gauge| gauge.advise(&[], None)),
            suggested: None,
            disk: disk::DiskState::default(),
            settings,
            settings_generation: 0,
            ai,
            ai_open: None,
            ai_url,
            ai_model,
            ai_key,
            ai_models: Vec::new(),
            ai_busy: false,
            ai_answer: None,
            ai_show_prompt: false,
            ai_plans: Vec::new(),
            mcp_targets: Vec::new(),
            mcp_busy: Vec::new(),
            refreshing: false,
            generation: 0,
            tray_generation: 0,
            hidden: false,
            mini_open: false,
            mini_closed: None,
            summary: TraySummary::default(),
            dragging: false,
            focus,
            _tasks: [Self::poll(cx), Self::keep_time(cx)],
            _subscriptions: [appearance, searching],
        };
        supadog_ui::apply_fold(this.fold(window), window, cx);
        this.load(true, true, cx);
        this.load_doctor(cx);
        this.load_tools(cx);
        this
    }

    /// The colors to draw with: the user's choice, or the system's.
    fn fold(&self, window: &Window) -> Fold {
        match self.settings.look {
            Look::System => Fold::for_window(window),
            Look::Light => Fold::light(),
            Look::Dark => Fold::dark(),
        }
    }

    // ---- Loading ------------------------------------------------------------

    fn is_remote(&self) -> bool {
        self.selected_remote.is_some()
    }

    /// Only things found running on this machine, in this session, can be cleaned.
    fn can_act(&self) -> bool {
        self.live && !self.is_remote()
    }

    fn stale(&self) -> Option<String> {
        if self.status["observed_at"].is_null() && self.refreshing {
            return None;
        }
        let age = self.status["observed_at"]
            .as_str()
            .and_then(supadog_core::util::parse_iso_age_seconds);
        model::stale_label(&self.status, age)
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.load(false, true, cx);
        match self.page {
            Page::Doctor | Page::Activity => self.load_doctor(cx),
            Page::Machines => self.probe_remotes(cx),
            Page::Ai => self.load_tools(cx),
            Page::Disk => self.scan_disk(cx),
            _ => {}
        }
    }

    /// Read the machine on screen. `first` shows the last saved snapshot while the live one runs.
    fn load(&mut self, first: bool, with_runtime: bool, cx: &mut Context<Self>) {
        self.generation += 1;
        let generation = self.generation;
        self.refreshing = true;
        let remote = self.selected_remote.clone();
        cx.notify();
        cx.spawn(async move |view, cx| {
            let background = cx.background_executor().clone();
            if first && let Some(saved) = background.spawn(async { data::saved() }).await {
                let _ = view.update(cx, |this, cx| this.show_snapshot(generation, saved, cx));
            }
            let (result, runtime) = match remote {
                Some(name) => (
                    background
                        .spawn(async move { data::remote_snapshot(&name) })
                        .await,
                    None,
                ),
                None => match background.spawn(async { data::live() }).await {
                    Ok((snapshot, input)) => (Ok(snapshot), Some(input)),
                    Err(error) => (Err(error), None),
                },
            };
            let _ = view.update(cx, |this, cx| {
                if generation == this.generation {
                    this.refreshing = false;
                    match result {
                        Ok(snapshot) => this.show_snapshot(generation, snapshot, cx),
                        Err(error) => this.say(error, true, cx),
                    }
                }
                cx.notify();
            });
            if let Some(input) = runtime.filter(|_| with_runtime) {
                let runtime = background.spawn(async move { data::runtime(&input) }).await;
                let _ = view.update(cx, |this, cx| {
                    this.runtime = Some(runtime);
                    this.publish_tray(cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn show_snapshot(&mut self, generation: u64, snapshot: Snapshot, cx: &mut Context<Self>) {
        if generation != self.generation {
            return;
        }
        let was = self.status["level"].as_str().unwrap_or("").to_string();
        self.status = snapshot.status;
        self.sessions_doc = snapshot.sessions;
        if snapshot.candidates.is_some() || self.is_remote() {
            self.candidates = snapshot.candidates;
            self.live = snapshot.live;
        }
        if self.live
            && !self.is_remote()
            && let Some(sample) = model::sample_from_status(&self.status, platform::now())
        {
            self.samples.push(sample);
            self.take_advice();
            // Only when it turns critical while watching, never on every reading.
            if self.status["level"] == "EMERGENCY" && !matches!(was.as_str(), "" | "EMERGENCY") {
                self.sound(Sound::Alert);
            }
        }
        if self.is_remote() {
            self.breakdown = Breakdown::default();
        } else if let Some(breakdown) = snapshot.breakdown {
            self.breakdown = breakdown;
        }
        self.remotes = snapshot
            .remotes
            .into_iter()
            .map(|(name, url)| {
                self.remotes
                    .iter()
                    .find(|r| r.name == name && r.url == url)
                    .cloned()
                    .unwrap_or(RemotePeerSummary {
                        name,
                        url,
                        ok: None,
                        level: None,
                        free_pct: None,
                        stuck: None,
                        zombie: None,
                        error: None,
                    })
            })
            .collect();
        // An open reading also lists things that are gone.
        if self.stat.is_none()
            && self
                .selected
                .as_ref()
                .is_some_and(|s| !model::selected_still_valid(s, &self.sessions_doc))
        {
            self.selected = None;
        }
        // A picked moment stays what it was. A range moves on.
        if self.stat.is_some() && self.moment.is_none() {
            self.load_past(cx);
        }
        self.publish_tray(cx);
        cx.notify();
    }

    /// The menu bar always describes this machine, even while the window shows another one.
    fn publish_tray(&mut self, cx: &mut Context<Self>) {
        if self.is_remote() {
            return;
        }
        self.tray_generation += 1;
        let ready = self
            .candidates
            .as_ref()
            .map(|all| model::split_candidates(all).0);
        let summary = TraySummary {
            ready_mb: ready
                .as_ref()
                .map_or(0.0, |r| r.iter().map(|c| c.rss_mb).sum()),
            ready: ready.map(|r| r.len()),
            containers: self
                .runtime
                .iter()
                .flat_map(|r| &r.containers)
                .take(10)
                .map(|c| format!("{}  {}", c.name, c.state))
                .collect(),
            stale: self.stale().is_some(),
            bar: self.settings.bar,
            generation: self.tray_generation,
            ..TraySummary::from_status(&self.status, &self.sessions_doc)
        };
        cx.update_global::<Tray, _>(|tray, _| tray.0.update(&summary));
        self.summary = summary;
    }

    /// Keep the number beside the menu-bar icon current between full readings.
    fn publish_beat(&mut self, cx: &mut Context<Self>) {
        let Some(beat) = self.beats.back() else {
            return;
        };
        if self.settings.bar == BarText::Icon || self.is_remote() {
            return;
        }
        self.summary.free_pct = beat.pulse.free_pct.map(f64::from).or(self.summary.free_pct);
        self.summary.cpu_pct = beat.pulse.cpu_pct.map(f64::from).or(self.summary.cpu_pct);
        cx.update_global::<Tray, _>(|tray, _| tray.0.update_title(&self.summary));
    }

    fn poll(cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |view, cx| {
            let mut tick = 0u32;
            loop {
                cx.background_executor()
                    .timer(Duration::from_secs(30))
                    .await;
                tick += 1;
                let alive = view.update(cx, |this, cx| {
                    // Behind a hidden window, a slower look is enough for the menu bar.
                    let due = this.on_screen() || tick.is_multiple_of(4);
                    let counts = matches!(this.page, Page::Activity | Page::Chats);
                    if this.on_screen() && counts && tick.is_multiple_of(2) {
                        this.count_tokens(cx);
                    }
                    if due && !this.refreshing && this.working.is_empty() {
                        let runtime = this.page == Page::Services || tick.is_multiple_of(10);
                        this.load(false, runtime && !this.hidden, cx);
                    }
                });
                if alive.is_err() {
                    return;
                }
            }
        })
    }

    fn on_screen(&self) -> bool {
        !self.hidden || self.mini_open
    }

    /// Take a live reading every couple of seconds. Cheap enough to keep going while hidden, so
    /// the popover opens with its graphs already drawn.
    fn keep_time(cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |view, cx| {
            let background = cx.background_executor().clone();
            if data::snapshot_only() {
                let beats = background.spawn(async { data::saved_beats() }).await;
                let _ = view.update(cx, |this, cx| {
                    this.beats = beats;
                    cx.notify();
                });
                return;
            }
            let mut sampler = background.spawn(async { Sampler::new() }).await;
            loop {
                background
                    .timer(Duration::from_secs(model::LIVE_STEP as u64))
                    .await;
                let (back, pulse) = background
                    .spawn(async move {
                        let pulse = sampler.sample();
                        (sampler, pulse)
                    })
                    .await;
                sampler = back;
                let alive = view.update(cx, |this, cx| {
                    this.beats.push_back(Beat {
                        at: platform::now(),
                        pulse,
                    });
                    if this.beats.len() > BEATS {
                        this.beats.pop_front();
                    }
                    this.publish_beat(cx);
                    let shown = this.mini_open
                        || !this.hidden
                            && matches!(this.page, Page::CleanUp | Page::Activity | Page::Settings);
                    if shown {
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    return;
                }
            }
        })
    }

    fn load_doctor(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |view, cx| {
            let doctor = cx
                .background_executor()
                .spawn(async { data::doctor() })
                .await;
            let _ = view.update(cx, |this, cx| {
                // The log is the longer record. Keep readings the watchdog has not logged.
                let logged = doctor.history.last().map_or(0, |s| s.at);
                this.samples.retain(|s| s.at > logged);
                let mut samples = doctor.history.clone();
                samples.append(&mut this.samples);
                this.samples = samples;
                this.take_advice();
                if this.onboarding == Some(1) {
                    this.suggest_limits(cx);
                }
                this.doctor = Some(doctor);
                cx.notify();
            });
        })
        .detach();
    }

    /// Look for installed AI tools.
    fn load_tools(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |view, cx| {
            let (targets, plans) = cx
                .background_executor()
                .spawn(async {
                    let plans = supadog_core::ai::PROVIDERS
                        .iter()
                        .filter(|p| supadog_core::ai::plan_available(p))
                        .map(|p| p.id)
                        .collect();
                    let home = supadog_core::util::home_dir();
                    (supadog_core::mcp::detect_mcp_targets(&home), plans)
                })
                .await;
            let _ = view.update(cx, |this, cx| {
                this.mcp_targets = targets;
                this.ai_plans = plans;
                cx.notify();
            });
        })
        .detach();
    }

    fn probe_remotes(&mut self, cx: &mut Context<Self>) {
        if self.probing_remotes {
            return;
        }
        self.probing_remotes = true;
        cx.notify();
        cx.spawn(async move |view, cx| {
            let peers = cx
                .background_executor()
                .spawn(async { data::remote_summaries() })
                .await;
            let _ = view.update(cx, |this, cx| {
                this.remotes = peers;
                this.probing_remotes = false;
                cx.notify();
            });
        })
        .detach();
    }

    // ---- Getting around -----------------------------------------------------

    /// The window is back on screen. Catch up if the last reading is old.
    pub fn shown(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.hidden) && !self.refreshing {
            self.load(false, true, cx);
        }
    }

    pub fn open_page(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        self.hidden = false;
        self.pending = None;
        if self.onboarding.is_some() {
            return cx.notify();
        }
        // Keep keyboard shortcuts working after a text field on the old page goes away.
        self.focus.focus(window, cx);
        self.close_stat();
        if self.page != page {
            self.page = page;
            self.selected = None;
            match page {
                Page::Doctor => self.load_doctor(cx),
                Page::Activity => {
                    self.load_doctor(cx);
                    self.count_tokens(cx);
                }
                Page::Chats => self.count_tokens(cx),
                Page::Machines => self.probe_remotes(cx),
                Page::Ai => self.load_tools(cx),
                Page::Disk if !self.is_remote() => self.open_disk(cx),
                Page::Services if !self.refreshing => self.load(false, true, cx),
                _ => {}
            }
        }
        if let Some(item) = self.wanted.take() {
            self.selected = Some(item);
        }
        cx.notify();
    }

    /// Programs, with this one open.
    fn open_program(&mut self, item: SelectedItem, window: &mut Window, cx: &mut Context<Self>) {
        self.search
            .update(cx, |search, cx| search.set_value("", window, cx));
        self.wanted = Some(item);
        self.open_page(Page::Programs, window, cx);
    }

    /// What the dog in the corner is up to. The regular looks every half minute are not worth a
    /// gesture.
    fn mood(&self) -> Mood {
        let first_look = self.candidates.is_none() && !self.is_remote();
        if first_look || !self.working.is_empty() || self.disk.scanning || self.ai_busy {
            Mood::Busy
        } else {
            Mood::Nod(self.cleaned)
        }
    }

    fn select_remote(&mut self, remote: Option<String>, cx: &mut Context<Self>) {
        if self.selected_remote == remote {
            return;
        }
        self.selected_remote = remote;
        self.selected = None;
        self.candidates = None;
        self.live = false;
        self.pending = None;
        self.results.clear();
        self.status = json!({});
        self.sessions_doc = json!({"sessions": [], "workloads": []});
        self.close_stat();
        self.page = Page::CleanUp;
        self.load(false, false, cx);
    }

    fn toggle_selected(&mut self, item: SelectedItem, cx: &mut Context<Self>) {
        self.selected = (self.selected.as_ref() != Some(&item)).then_some(item);
        cx.notify();
    }

    /// Escape steps back once: the dialog, then the open row, then the picked moment, then the
    /// reading, then the filter.
    fn step_back(&mut self, cx: &mut Context<Self>) {
        if self.pending.take().is_none() && self.selected.take().is_none() {
            if self.moment.is_some() {
                self.look_at(None, cx);
            } else if let Some(from) = self.close_stat() {
                self.page = from;
            } else if self.page == Page::Chats {
                self.harness_filter = None;
            }
        }
        cx.notify();
    }

    /// Show a message at the bottom of the window. Good news leaves on its own.
    fn say(&mut self, text: impl Into<String>, error: bool, cx: &mut Context<Self>) {
        self.notice_count += 1;
        let id = self.notice_count;
        self.notice = Some(Notice {
            text: text.into(),
            error,
            id,
        });
        cx.notify();
        if error {
            return;
        }
        cx.spawn(async move |view, cx| {
            cx.background_executor().timer(Duration::from_secs(6)).await;
            let _ = view.update(cx, |this, cx| {
                if this.notice.as_ref().is_some_and(|n| n.id == id) {
                    this.notice = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    // ---- Acting -------------------------------------------------------------

    /// Ask before cleaning. Nothing ends without this step.
    fn confirm(&mut self, pending: Pending, cx: &mut Context<Self>) {
        self.pending = Some(pending);
        self.asked_in_mini = false;
        cx.notify();
    }

    /// From the menu bar or ⇧⌘K: go to Clean Up and ask about everything that is ready.
    pub fn confirm_clean_ready(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_remote() {
            self.select_remote(None, cx);
        }
        self.onboarding = None;
        self.open_page(Page::CleanUp, window, cx);
        let (ready, _) = model::split_candidates(self.candidates.as_deref().unwrap_or_default());
        if !ready.is_empty() && self.working.is_empty() {
            self.confirm(Pending::Clean(ready), cx);
        }
    }

    fn run_pending(&mut self, cx: &mut Context<Self>) {
        if self.is_remote() {
            return;
        }
        match self.pending.take() {
            Some(Pending::Clean(items)) if self.can_act() => self.clean(items, cx),
            Some(Pending::Disk(items)) => self.delete(items, cx),
            Some(Pending::Docker { action, id, name }) => self.docker(action, id, name, cx),
            _ => {}
        }
        cx.notify();
    }

    fn sound(&self, sound: Sound) {
        if self.settings.sounds && !data::snapshot_only() {
            platform::play(sound);
        }
    }

    fn clean(&mut self, items: Vec<Candidate>, cx: &mut Context<Self>) {
        self.working = items.iter().map(|c| c.key.clone()).collect();
        self.results.clear();
        cx.spawn(async move |view, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move { data::clean(&items) })
                .await;
            let _ = view.update(cx, |this, cx| {
                this.working.clear();
                match outcome {
                    Ok(results) => {
                        if results.iter().any(|r| r.outcome == Outcome::Done) {
                            this.cleaned += 1;
                            this.sound(Sound::Done);
                        }
                        this.say(model::summarize_results(&results), false, cx);
                        this.results = results;
                    }
                    Err(error) => this.say(error, true, cx),
                }
                this.load(false, false, cx);
                this.load_doctor(cx);
            });
        })
        .detach();
    }

    fn docker(&mut self, action: &'static str, id: String, name: String, cx: &mut Context<Self>) {
        self.working = vec![id.clone()];
        cx.spawn(async move |view, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move { data::docker(action, &id) })
                .await;
            let _ = view.update(cx, |this, cx| {
                this.working.clear();
                match outcome {
                    Ok(_) => {
                        let done = match action {
                            "rm" => "removed",
                            "stop" => "stopped",
                            _ => "started",
                        };
                        this.say(format!("{name} {done}"), false, cx);
                    }
                    Err(error) => this.say(error, true, cx),
                }
                this.load(false, true, cx);
            });
        })
        .detach();
    }

    // ---- Settings -----------------------------------------------------------

    /// Apply a change and save it shortly after, so stepping through values writes once.
    fn change_settings(&mut self, change: impl FnOnce(&mut Settings), cx: &mut Context<Self>) {
        change(&mut self.settings);
        self.settings_generation += 1;
        let generation = self.settings_generation;
        self.publish_tray(cx);
        cx.notify();
        cx.spawn(async move |view, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(400))
                .await;
            let Ok(Some(patch)) = view.update(cx, |this, _| {
                (this.settings_generation == generation).then(|| this.settings.to_patch())
            }) else {
                return;
            };
            let saved = cx
                .background_executor()
                .spawn(async move {
                    supadog_core::config::update_user_config(&supadog_core::home_paths(), &patch)
                })
                .await;
            let _ = view.update(cx, |this, cx| match saved {
                Ok(_) if !this.refreshing => this.load(false, false, cx),
                Ok(_) => {}
                Err(error) => this.say(error, true, cx),
            });
        })
        .detach();
    }
}

/// A state of the window worth a picture.
#[cfg(feature = "shots")]
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Scene {
    Page(Page),
    /// A reading up close, with its first program open.
    Stat(Stat),
    /// A moment in the past, with the busiest program open.
    Moment,
    /// The tokens of a day, with a chat open.
    Spent,
    Setup(usize),
    /// Asking before a cleanup.
    Question,
    /// A row opened, and a message at the bottom.
    Details,
    /// Asking before deleting from disk.
    DiskQuestion,
    Popover,
    PopoverQuestion,
}

#[cfg(feature = "shots")]
impl Scene {
    /// The scenes of the main window.
    pub fn all() -> impl Iterator<Item = Self> {
        Page::ALL
            .into_iter()
            .map(Self::Page)
            .chain([Stat::Memory, Stat::Cpu, Stat::Swap, Stat::Network].map(Self::Stat))
            .chain([Self::Stat(Stat::Tokens), Self::Moment, Self::Spent])
            .chain((0..4).map(Self::Setup))
            .chain([Self::Question, Self::DiskQuestion, Self::Details])
    }

    pub fn name(self) -> String {
        match self {
            Self::Page(page) => format!("{}-{}", page.digit(), page.label().replace(' ', "-")),
            Self::Stat(stat) => format!("stat-{}", stat.label()),
            Self::Moment => "moment".into(),
            Self::Spent => "spent".into(),
            Self::Setup(step) => format!("setup-{}", step + 1),
            Self::Question => "question".into(),
            Self::DiskQuestion => "disk-question".into(),
            Self::Details => "details".into(),
            Self::Popover | Self::PopoverQuestion => "popover".into(),
        }
        .to_lowercase()
    }
}

#[cfg(feature = "shots")]
impl Main {
    /// Escape leaves an open reading one step at a time, for the page it was opened from.
    pub fn check_way_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_page(Page::Programs, window, cx);
        self.open_stat(Stat::Memory, window, cx);
        self.open_stat(Stat::Cpu, window, cx);
        self.toggle_selected(self.program_at(0), cx);
        let place = |this: &Self| (this.page, this.stat.is_some(), this.selected.is_some());
        assert_eq!(place(self), (Page::Activity, true, true));
        self.step_back(cx);
        assert_eq!(place(self), (Page::Activity, true, false));
        self.step_back(cx);
        assert_eq!(place(self), (Page::Programs, false, false));
        // The sidebar goes to the overview, not back into the reading.
        self.open_stat(Stat::Swap, window, cx);
        self.open_page(Page::Activity, window, cx);
        assert_eq!(place(self), (Page::Activity, false, false));
    }

    /// The limits in the graph.
    pub fn shown_limits(&self) -> (f64, f64) {
        self.settings.limits_of(self.gauge)
    }

    /// The open reading, the moment picked in it, and how many programs ran then.
    pub fn shown_past(&self) -> (Option<Stat>, Option<(i64, i64)>, usize) {
        let programs = self.past.as_ref().map_or(0, |past| past.programs.len());
        (self.stat.map(|(stat, _)| stat), self.moment, programs)
    }

    fn program_at(&self, index: usize) -> SelectedItem {
        SelectedItem::program(&self.sessions_doc["workloads"][index])
    }

    pub fn stage(&mut self, scene: Scene, look: Look, window: &mut Window, cx: &mut Context<Self>) {
        self.settings.look = look;
        supadog_ui::apply_fold(self.fold(window), window, cx);
        self.onboarding = None;
        self.notice = None;
        self.range = Range::Live;
        match scene {
            Scene::Page(page) => self.open_page(page, window, cx),
            Scene::Stat(stat) => {
                self.open_page(Page::CleanUp, window, cx);
                self.open_stat(stat, window, cx);
                if !matches!(stat, Stat::Swap | Stat::Tokens) {
                    self.selected = Some(self.program_at(0));
                }
            }
            Scene::Moment => {
                self.open_page(Page::CleanUp, window, cx);
                self.open_stat(Stat::Cpu, window, cx);
                self.range = Range::Hour;
                let at = (platform::now() - 35 * 60) / 30 * 30;
                self.look_at(Some((at, at + 30)), cx);
                self.selected = Some(self.program_at(0));
            }
            Scene::Spent => {
                self.open_page(Page::CleanUp, window, cx);
                self.range = Range::Day;
                self.open_stat(Stat::Tokens, window, cx);
                self.selected = self.tokens.as_ref().map(|tokens| SelectedItem::Session {
                    harness: tokens.chats[1].agent.clone(),
                    id: tokens.chats[1].id.clone(),
                });
            }
            Scene::Setup(step) => self.open_step(step, cx),
            Scene::Question => {
                self.open_page(Page::CleanUp, window, cx);
                let all = self.candidates.clone().unwrap_or_default();
                self.confirm(Pending::Clean(model::split_candidates(&all).0), cx);
            }
            Scene::DiskQuestion => {
                self.open_page(Page::Disk, window, cx);
                self.look_for_big(cx);
                let mut items = data::disk().items;
                items
                    .retain(|i| i.tier == supadog_core::cleanup::Tier::Safe && i.blocked.is_none());
                self.confirm(Pending::Disk(items), cx);
            }
            Scene::Popover => self.pending = None,
            Scene::PopoverQuestion => {
                let all = self.candidates.clone().unwrap_or_default();
                self.confirm(Pending::Clean(model::split_candidates(&all).0), cx);
                self.asked_in_mini = true;
            }
            Scene::Details => {
                self.open_page(Page::Programs, window, cx);
                self.selected = Some(self.program_at(1));
                self.say("Cleaned 2 items, about 922 MB", false, cx);
            }
        }
        cx.notify();
    }
}
