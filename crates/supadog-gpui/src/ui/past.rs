//! Looking back: what ran at a moment picked in a graph, or over the time a graph shows, which
//! chats were at work then, and the tokens they used.

use gpui_kit::assets::IconName;
use gpui_kit::component::{Disableable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;
use serde_json::json;
use supadog_core::history::{Past, PastProcess, PastProgram};
use supadog_core::processes::Process;
use supadog_core::tokens::{Count, Spent, Tokens};
use supadog_ui::{
    Fold, brand_icon, chip, facts, figure, ghost, icon_button, panel, row, section, small,
    two_lines,
};

use super::Main;
use super::activity::Chart;
use super::home::program_mark;
use super::lists::harness_name;
use crate::data;
use crate::model::{self, Part, Range, SelectedItem, Stat};
use crate::platform;

/// Rows in each list, and processes under an open one.
const ROWS: usize = 10;
const PROCESSES: usize = 12;
/// An answer takes minutes, and its tokens are written down at the end. So the chats at work at a
/// moment are the ones that got an answer within this many seconds around it.
const AROUND: i64 = 600;
/// "Now" for chats.
const LATELY: i64 = 300;

/// A stretch of time, its end left out.
pub(super) type Span = (i64, i64);

const COUNTED: &str = "Counted from what Claude Code, Codex, OpenCode, Muse and Pi write down themselves. “Reused” is text they read again from the cache, for a fraction of the price.";

/// What a chat is doing with a process, for the row it is on.
pub(super) struct RanBy {
    pub agent: String,
    pub chat: String,
}

/// "14:03", "yesterday at 14:03", or "14:00 to 14:05".
fn moment_label((from, to): Span) -> String {
    let now = platform::now();
    let day = match platform::day(from, now).as_str() {
        "today" => String::new(),
        day => format!("{day} at "),
    };
    if to - from > 60 {
        format!("{day}{} to {}", platform::clock(from), platform::clock(to))
    } else {
        format!("{day}{}", platform::clock(from))
    }
}

impl Main {
    // ---- Reading ------------------------------------------------------------

    /// Look at this moment in the open reading. `None` goes back to now.
    pub(super) fn look_at(&mut self, moment: Option<Span>, cx: &mut Context<Self>) {
        self.moment = moment;
        self.selected = None;
        self.load_past(cx);
        cx.notify();
    }

    /// The time the lists under the graph are about. `None` is now.
    fn looked_at(&self) -> Option<Span> {
        let (stat, _) = self.stat?;
        let past = stat == Stat::Tokens || stat.has_history() && self.range_of(stat) != Range::Live;
        self.moment
            .or_else(|| past.then(|| self.stat_chart(stat).span()).flatten())
    }

    /// Read what ran then. The old answer stays on screen until the new one is there.
    pub(super) fn load_past(&mut self, cx: &mut Context<Self>) {
        let Some((from, to)) = self.looked_at().filter(|_| !self.is_remote()) else {
            self.past = None;
            return;
        };
        self.past_generation += 1;
        let generation = self.past_generation;
        cx.spawn(async move |view, cx| {
            let past = cx
                .background_executor()
                .spawn(async move { data::past(from, to) })
                .await;
            let _ = view.update(cx, |this, cx| {
                if this.past_generation == generation && this.looked_at().is_some() {
                    this.past = Some(past);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Count the agents' tokens, unless that is going on already.
    pub(super) fn count_tokens(&mut self, cx: &mut Context<Self>) {
        let Some(mut counter) = self.counter.take().filter(|_| !self.is_remote()) else {
            return;
        };
        cx.spawn(async move |view, cx| {
            let (counter, tokens) = cx
                .background_executor()
                .spawn(async move {
                    let tokens = counter.count();
                    (counter, tokens)
                })
                .await;
            let _ = view.update(cx, |this, cx| {
                this.counter = Some(counter);
                this.spent = model::spent_by_id(&tokens, platform::now());
                this.tokens = Some(tokens);
                cx.notify();
            });
        })
        .detach();
    }

    // ---- Who ran it ---------------------------------------------------------

    fn chat_title(tokens: &Tokens, place: usize) -> String {
        let chat = &tokens.chats[place];
        chat.title.clone().unwrap_or_else(|| "Untitled chat".into())
    }

    /// The chat or agent behind a process.
    fn ran_by(&self, agent: Option<&str>, session: Option<&str>) -> Option<RanBy> {
        let agent = agent?;
        let chat = self
            .tokens
            .as_ref()
            .zip(session)
            .and_then(|(tokens, id)| Some(Self::chat_title(tokens, tokens.chat(id)?)));
        Some(RanBy {
            agent: agent.into(),
            chat: chat.unwrap_or_else(|| harness_name(agent).into()),
        })
    }

    /// The same, for the process where a chat begins. Everything below it in the tree is its work
    /// too, so saying it once is enough.
    pub(super) fn begins_chat(&self, p: &Process, all: &[Process]) -> Option<RanBy> {
        let above = all.iter().find(|q| q.pid == p.ppid);
        let begins = above.is_none_or(|q| (&q.agent, &q.session) != (&p.agent, &p.session));
        let by = self.ran_by(p.agent.as_deref(), p.session.as_deref())?;
        // "codex, Codex" says nothing.
        (begins && by.chat != harness_name(&p.name)).then_some(by)
    }

    // ---- Drawing ------------------------------------------------------------

    /// Under the graph: where in time the lists below are, and the way back to now.
    pub(super) fn time_strip(
        &self,
        stat: Stat,
        chart: &Chart,
        f: Fold,
        cx: &mut Context<Self>,
    ) -> Div {
        let step = chart.width.max(60);
        let span = chart.span().unwrap_or((0, 0));
        let at = self.moment;
        let earlier = match at {
            Some((from, to)) => (from - step, to - step),
            None => (span.1 - step, span.1 - step + chart.width),
        };
        let later = at.map(|(from, to)| (from + step, to + step));
        let text = match at {
            Some(moment) => format!("At {}", moment_label(moment)),
            None if stat == Stat::Tokens || self.range_of(stat) != Range::Live => {
                format!("All of {}", self.range_of(stat).phrase())
            }
            None => "Now".into(),
        };
        h_flex()
            .items_center()
            .gap(px(8.))
            .child(
                icon_button("earlier", IconName::ChevronLeft, "Earlier")
                    .disabled(earlier.0 < span.0)
                    .on_click(cx.listener(move |this, _, _, cx| this.look_at(Some(earlier), cx))),
            )
            .child(
                div()
                    .text_size(px(13.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(text),
            )
            .child(
                icon_button("later", IconName::ChevronRight, "Later")
                    .disabled(later.is_none())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.look_at(later.filter(|(from, _)| *from < span.1), cx)
                    })),
            )
            .child(div().flex_1())
            .child(if at.is_some() {
                let label = if stat != Stat::Tokens && !stat.has_history()
                    || self.range_of(stat) == Range::Live
                {
                    "Back to now".to_string()
                } else {
                    format!("Show all of {}", self.range_of(stat).phrase())
                };
                ghost("back-to-now", label)
                    .on_click(cx.listener(|this, _, _, cx| this.look_at(None, cx)))
                    .into_any_element()
            } else {
                small(f, "Click the graph to see what ran at that moment.").into_any_element()
            })
    }

    /// Whether the lists are about the past.
    pub(super) fn looks_back(&self) -> bool {
        self.looked_at().is_some()
    }

    fn when(&self, stat: Stat) -> String {
        match self.moment {
            Some(moment) => format!("at {}", moment_label(moment)),
            None => format!("in {}", self.range_of(stat).phrase()),
        }
    }

    /// The programs that ran then, the biggest first. Each opens its processes.
    pub(super) fn past_programs(&self, stat: Stat, f: Fold, cx: &mut Context<Self>) -> Div {
        let quiet = match &self.past {
            None => Some("Looking back".to_string()),
            Some(past) if past.programs.is_empty() => Some(self.nothing_recorded(past)),
            Some(_) => None,
        };
        let long = self.moment.is_none_or(|(from, to)| to - from > 120);
        let note = match (&quiet, long) {
            (Some(_), _) => "",
            (_, true) => "The most each one used. Open one to see its processes.",
            (_, false) => "Open one to see its processes and who ran them.",
        };
        let title = format!("Programs {}", self.when(stat));
        let head =
            |label: &'static str, width: f32| small(f, label).flex_none().w(px(width)).text_right();
        let list = panel(f);
        if let Some(text) = quiet {
            return section(f, title, note)
                .flex_none()
                .child(list.child(small(f, text).p(px(16.))));
        }
        let mut found: Vec<&PastProgram> =
            self.past.iter().flat_map(|past| &past.programs).collect();
        let size = |p: &&PastProgram| if stat == Stat::Cpu { p.cpu } else { p.mb };
        found.sort_by(|a, b| size(b).total_cmp(&size(a)));
        let mut list = list.child(
            h_flex()
                .px(px(16.))
                .py(px(8.))
                .gap(px(12.))
                .child(small(f, "Program").flex_1())
                .child(head("CPU", 64.))
                .child(head("Memory", 72.)),
        );
        for (i, p) in found.iter().take(ROWS).enumerate() {
            let item = SelectedItem::Workload {
                id: p.id.clone(),
                kind: p.kind.clone(),
            };
            let open = self.selected.as_ref() == Some(&item);
            let mark = json!({"title": p.title, "harness": p.harness});
            list = list.child(
                row(f, i + 1)
                    .id(("past", i))
                    .cursor_pointer()
                    .when(open, |el| el.bg(f.selected))
                    .hover(|st| st.bg(f.hover))
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.toggle_selected(item.clone(), cx)),
                    )
                    .child(program_mark(f, &mark))
                    .child(two_lines(f, p.title.clone(), model::process_count(p.count)))
                    .when(self.program_ended(p), |el| {
                        let seen = match self.moment {
                            Some(_) => "Closed since".to_string(),
                            None => format!("Closed, last seen {}", moment_label((p.last, p.last))),
                        };
                        el.child(chip(f, seen, Some(f.muted)))
                    })
                    .child(figure(64., format!("{:.0}%", p.cpu)))
                    .child(figure(72., model::size_label(p.mb))),
            );
            if open {
                let mut all: Vec<&PastProcess> = p.processes.iter().collect();
                let size = |p: &&PastProcess| if stat == Stat::Cpu { p.cpu } else { p.mb };
                all.sort_by(|a, b| size(b).total_cmp(&size(a)));
                list = list.child(self.past_processes(&all, None, f));
            }
        }
        section(f, title, note).flex_none().child(list)
    }

    fn nothing_recorded(&self, past: &Past) -> String {
        let until = self.looked_at().map_or(0, |(_, to)| to);
        match past.since {
            None => "supadog writes down what runs once a minute, and has only just started. The first record is a minute away.".into(),
            Some(since) if until <= since => format!(
                "supadog started to write down what runs {} at {}. Nobody recorded programs before that, but the chats below did.",
                platform::day(since, platform::now()),
                platform::clock(since),
            ),
            Some(_) => "Nothing was recorded then. The Mac slept, or supadog was off.".into(),
        }
    }

    fn program_ended(&self, p: &PastProgram) -> bool {
        let now = self.sessions_doc["workloads"].as_array();
        now.is_some_and(|all| {
            !all.is_empty() && !all.iter().any(|w| w["id"] == *p.id && w["kind"] == *p.kind)
        })
    }

    fn process_ended(&self, p: &PastProcess) -> bool {
        let mut all = self.breakdown.groups.iter().flat_map(|g| &g.processes);
        !self.breakdown.groups.is_empty() && !all.any(|q| q.pid == p.pid && q.name == p.name)
    }

    /// Processes that ran, each with the chat behind it. Within one chat that goes without saying,
    /// so there `program` says where each one ran.
    fn past_processes(&self, all: &[&PastProcess], programs: Option<&[&str]>, f: Fold) -> Div {
        v_flex()
            .w_full()
            .pb(px(12.))
            .bg(f.selected)
            .children(all.iter().take(PROCESSES).enumerate().map(|(i, p)| {
                let by = self
                    .ran_by(p.agent.as_deref(), p.session.as_deref())
                    .filter(|by| programs.is_none() && by.chat != harness_name(&p.name));
                let place = programs.and_then(|all| all.get(i)).map(ToString::to_string);
                process_row(f, p.name.clone(), 0)
                    .child(process_note(f, by, place))
                    .when(self.process_ended(p), |el| {
                        el.child(chip(f, "Ended", Some(f.muted)))
                    })
                    .child(figure(64., format!("{:.0}%", p.cpu)))
                    .child(figure(72., model::size_label(p.mb)))
            }))
            .when(all.len() > PROCESSES, |el| {
                let left = all.len() - PROCESSES;
                el.child(
                    small(f, format!("{left} smaller ones"))
                        .pl(px(46.))
                        .pt(px(4.)),
                )
            })
    }

    /// The chats at work then and the tokens they used. Each opens the processes it ran.
    pub(super) fn agents(&self, stat: Stat, f: Fold, cx: &mut Context<Self>) -> Div {
        let now = platform::now();
        let (from, to) = match (self.moment, self.looked_at()) {
            (Some((from, to)), _) if to - from < AROUND => {
                let middle = (from + to) / 2;
                (middle - AROUND / 2, middle + AROUND / 2)
            }
            (_, Some(span)) => span,
            _ => (now - LATELY, now + 1),
        };
        let (title, note) = match (self.moment, self.looked_at()) {
            (Some(moment), _) => (
                format!("Chats at work at {}", moment_label(moment)),
                if moment.1 - moment.0 < AROUND {
                    "They got an answer within five minutes of it. Open one to see what it ran."
                } else {
                    "Open one to see what it ran."
                },
            ),
            (_, Some(_)) => (
                format!("Chats at work {}", self.when(stat)),
                "Open one to see what it ran.",
            ),
            _ => (
                "Chats at work".into(),
                "They got an answer in the last five minutes. Open one to see what it runs.",
            ),
        };
        let heading = section(f, title, note).flex_none();
        let list = panel(f);
        let Some(tokens) = &self.tokens else {
            let text = "Counting tokens. The first time takes a few seconds.";
            return heading.child(list.child(small(f, text).p(px(16.))));
        };
        let spent = tokens.by_chat(from, to);
        if spent.is_empty() {
            return heading
                .child(list.child(small(f, "No chat got an answer then.").p(px(16.))))
                .child(small(f, COUNTED));
        }
        let head = |label: &'static str| small(f, label).flex_none().w(px(64.)).text_right();
        let mut list = list.child(
            h_flex()
                .px(px(16.))
                .py(px(8.))
                .gap(px(12.))
                .child(small(f, "Chat").flex_1())
                .child(head("Read"))
                .child(head("Written"))
                .child(head("Reused")),
        );
        for (i, s) in spent.iter().take(ROWS).enumerate() {
            let chat = &tokens.chats[s.chat];
            let item = SelectedItem::Session {
                harness: chat.agent.clone(),
                id: chat.id.clone(),
            };
            let open = self.selected.as_ref() == Some(&item);
            let folder = model::worktree_basename(&json!(chat.folder));
            let place = if folder == "—" {
                harness_name(&chat.agent).to_string()
            } else {
                format!("{} in {folder}", harness_name(&chat.agent))
            };
            let numbers = [s.count.fresh, s.count.output, s.count.cached];
            list = list.child(
                row(f, i + 1)
                    .id(("spent", i))
                    .cursor_pointer()
                    .when(open, |el| el.bg(f.selected))
                    .hover(|st| st.bg(f.hover))
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.toggle_selected(item.clone(), cx)),
                    )
                    .child(brand_icon(f, &chat.agent, 18.))
                    .child(two_lines(
                        f,
                        Self::chat_title(tokens, s.chat),
                        format!("{place}, {}", model::answers_label(s.count.answers)),
                    ))
                    .children(numbers.map(|n| figure(64., model::token_label(n as f32)))),
            );
            if open {
                list = list.child(self.chat_up_close(tokens, s, (from, to), f));
            }
        }
        let rest = spent
            .iter()
            .skip(ROWS)
            .fold(Count::default(), |sum, s| Count {
                fresh: sum.fresh + s.count.fresh,
                output: sum.output + s.count.output,
                ..sum
            });
        heading
            .child(list)
            .when(spent.len() > ROWS, |el| {
                el.child(small(
                    f,
                    format!(
                        "{} more chats read and wrote {} tokens.",
                        spent.len() - ROWS,
                        model::token_label(rest.new_tokens() as f32)
                    ),
                ))
            })
            .child(small(f, COUNTED))
    }

    fn chat_up_close(&self, tokens: &Tokens, s: &Spent, (from, to): Span, f: Fold) -> Div {
        let chat = &tokens.chats[s.chat];
        let models: Vec<String> = tokens
            .by_model(from, to, Some(s.chat))
            .into_iter()
            .map(|(name, count)| {
                let tokens = model::token_label(count.new_tokens() as f32);
                format!("{} ({tokens})", model::model_name(&name))
            })
            .collect();
        let close = facts(
            f,
            "",
            &[
                ("Folder", chat.folder.clone().unwrap_or_default()),
                ("Models", models.join(", ")),
                (
                    "Last answer",
                    model::capital(&moment_label((s.last, s.last))),
                ),
            ],
        )
        .pt(px(4.))
        .bg(f.selected);
        let owned = |session: &Option<String>| session.as_deref() == Some(chat.id.as_str());
        let mut ran: Vec<(PastProcess, &str)> = if self.looks_back() {
            self.past
                .iter()
                .flat_map(|past| &past.programs)
                .flat_map(|g| g.processes.iter().map(|p| (p.clone(), g.title.as_str())))
                .filter(|(p, _)| owned(&p.session))
                .collect()
        } else {
            let all = self.sessions_doc["workloads"].as_array();
            let title = |kind: &str, id: &str| {
                let found =
                    all.and_then(|all| all.iter().find(|w| w["kind"] == *kind && w["id"] == *id));
                found.and_then(|w| w["title"].as_str()).unwrap_or("")
            };
            self.breakdown
                .groups
                .iter()
                .flat_map(|g| g.processes.iter().map(move |p| (p, g)))
                .filter(|(p, _)| owned(&p.session))
                .map(|(p, g)| (now_process(p), title(&g.kind, &g.id)))
                .collect()
        };
        ran.sort_by(|a, b| b.0.mb.total_cmp(&a.0.mb));
        let processes: Vec<&PastProcess> = ran.iter().map(|(p, _)| p).collect();
        let programs: Vec<&str> = ran.iter().map(|(_, title)| *title).collect();
        v_flex().w_full().child(close).child(if ran.is_empty() {
            let text = match chat.agent.as_str() {
                "claude" => "No process of this chat was seen then.",
                _ => "This tool does not say which processes belong to which chat.",
            };
            div()
                .bg(f.selected)
                .child(small(f, text).px(px(16.)).pb(px(12.)))
        } else {
            self.past_processes(&processes, Some(&programs), f)
        })
    }

    /// The models behind the tokens, as parts of the whole.
    pub(super) fn models(&self) -> Vec<Part> {
        let Some((tokens, (from, to))) = self.tokens.as_ref().zip(self.looked_at()) else {
            return Vec::new();
        };
        model::model_parts(&tokens.by_model(from, to, None))
    }

    /// The tokens a chat of the Chats page used within a day, and within a week.
    pub(super) fn tokens_of(&self, id: &str) -> Option<[Count; 2]> {
        self.spent.get(id).copied()
    }
}

fn now_process(p: &Process) -> PastProcess {
    PastProcess {
        pid: p.pid,
        name: p.name.clone(),
        cpu: p.cpu,
        mb: p.rss_mb,
        last: platform::now(),
        agent: p.agent.clone(),
        session: p.session.clone(),
    }
}

/// A process under an open row, its name as deep as it sits in the tree.
pub(super) fn process_row(f: Fold, name: String, depth: usize) -> Div {
    h_flex()
        .w_full()
        .h(px(26.))
        .items_center()
        .gap(px(12.))
        // Under the program's name, past its mark.
        .pl(px(46. + 14. * depth.min(6) as f32))
        .pr(px(16.))
        .text_size(px(12.))
        .text_color(f.text)
        .child(div().flex_none().max_w(px(260.)).truncate().child(name))
}

/// Who ran a process or where, filling the space up to the numbers.
pub(super) fn process_note(f: Fold, by: Option<RanBy>, place: Option<String>) -> Div {
    h_flex()
        .flex_1()
        .min_w_0()
        .items_center()
        .gap(px(6.))
        .text_color(f.muted)
        .map(|el| match by {
            Some(by) => el
                .child(brand_icon(f, &by.agent, 12.))
                .child(div().min_w_0().truncate().child(by.chat)),
            None => el.child(div().min_w_0().truncate().child(place.unwrap_or_default())),
        })
}
