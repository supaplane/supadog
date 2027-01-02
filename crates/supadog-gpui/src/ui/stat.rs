//! A closer look at one reading: its graph, what it is made of, the programs behind it, and the
//! processes inside each of them.

use std::time::Duration;

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;
use serde_json::{Value, json};
use supadog_core::collector::{cpu_ticks, cpu_usage_between, process_snapshot};
use supadog_core::processes::{Group, NetTotals, Process};
use supadog_ui::{Fold, chip, figure, ghost, page, panel, row, section, shares, small, two_lines};

use super::Main;
use super::activity::HISTORY_NOTE;
use super::home::program_mark;
use super::past::{process_note, process_row};
use crate::data;
use crate::model::{self, Page, Part, Range, SelectedItem, Stat};

/// Programs in the list, and processes under an open one.
const PROGRAMS: usize = 8;
const PROCESSES: usize = 12;
/// Seconds between two looks at the processes.
const LOOK: u64 = 4;

/// What a program uses right now.
#[derive(Clone, Copy, Default)]
struct Usage {
    count: usize,
    mb: f64,
    cpu: f64,
    down: f64,
    up: f64,
}

/// The two number columns of the list, right-aligned.
fn columns(stat: Stat) -> [(&'static str, f32); 2] {
    match stat {
        Stat::Network => [("Down", 84.), ("Up", 84.)],
        _ => [("CPU", 64.), ("Memory", 72.)],
    }
}

impl Main {
    pub fn open_stat(&mut self, stat: Stat, window: &mut Window, cx: &mut Context<Self>) {
        // From one reading to the next, the way back stays the same.
        let from = self.stat.map_or(self.page, |(_, from)| from);
        self.open_page(Page::Activity, window, cx);
        if self.page != Page::Activity || self.onboarding.is_some() || self.is_remote() {
            return;
        }
        self.selected = None;
        self.stat = Some((stat, from));
        self.watch_processes(stat, cx);
        self.load_past(cx);
        cx.notify();
    }

    /// Leave the open reading, and say where it was opened from.
    pub(super) fn close_stat(&mut self) -> Option<Page> {
        self.watch = None;
        self.rates = None;
        self.cpu_split = None;
        self.held.clear();
        self.moment = None;
        self.past = None;
        self.stat.take().map(|(_, from)| from)
    }

    /// Keep the numbers under the graph moving while they are on screen.
    fn watch_processes(&mut self, stat: Stat, cx: &mut Context<Self>) {
        let network = stat == Stat::Network;
        self.rates = None;
        if data::snapshot_only() {
            self.rates = network.then(data::saved_rates);
            return;
        }
        self.watch = Some(cx.spawn(async move |view, cx| {
            let background = cx.background_executor().clone();
            let mut before: Option<NetTotals> = None;
            let mut ticks = None;
            let mut first = true;
            loop {
                let Ok(shown) = view.update(cx, |this, _| this.on_screen()) else {
                    return;
                };
                if shown {
                    let (rows, totals, now) = background
                        .spawn(async move {
                            let totals = network.then(NetTotals::read).flatten();
                            (process_snapshot(), totals, cpu_ticks())
                        })
                        .await;
                    let rates = totals
                        .as_ref()
                        .zip(before.as_ref())
                        .map(|(now, before)| now.since(before));
                    let split = ticks.zip(now).and_then(|(a, b)| cpu_usage_between(a, b));
                    ticks = now;
                    let _ = view.update(cx, |this, cx| {
                        this.cpu_split = split.or(this.cpu_split);
                        if let Ok(rows) = rows {
                            this.breakdown.refresh(&rows);
                        }
                        if rates.is_some() {
                            this.rates = rates;
                        }
                        cx.notify();
                    });
                    // A rate takes two looks, so the second one comes soon.
                    let wait = if first { 1 } else { LOOK };
                    first = false;
                    before = totals;
                    background.timer(Duration::from_secs(wait)).await;
                } else {
                    (before, ticks, first) = (None, None, true);
                    background.timer(Duration::from_secs(LOOK)).await;
                }
            }
        }));
    }

    fn group(&self, w: &Value) -> Option<&Group> {
        self.breakdown.group(w["kind"].as_str()?, w["id"].as_str()?)
    }

    fn traffic(&self, p: &Process) -> (f64, f64) {
        let rate = self.rates.as_ref().and_then(|all| all.get(&p.pid));
        rate.map_or((0., 0.), |(down, up)| (f64::from(*down), f64::from(*up)))
    }

    /// The newest numbers for a program: from its processes, or from the last full look.
    fn usage(&self, w: &Value) -> Usage {
        let Some(group) = self.group(w) else {
            return Usage {
                count: w["process_count"].as_u64().unwrap_or(0) as usize,
                mb: w["rss_mb"].as_f64().unwrap_or(0.),
                cpu: w["cpu"].as_f64().unwrap_or(0.),
                ..Usage::default()
            };
        };
        Usage {
            count: group.processes.len(),
            mb: group.total(|p| p.rss_mb),
            cpu: group.total(|p| p.cpu),
            down: group.total(|p| self.traffic(p).0),
            up: group.total(|p| self.traffic(p).1),
        }
    }

    pub(super) fn stat_page(
        &self,
        stat: Stat,
        f: Fold,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let col = page("stat");
        if self.is_remote() {
            return col.child(self.only_here(f));
        }
        let chart = self.stat_chart(stat);
        let strip = self.time_strip(stat, &chart, f, cx);
        let tokens = stat == Stat::Tokens;
        let history = self.range_of(stat) != Range::Live && stat.has_history() && !tokens;
        let graphs = v_flex().flex_none().gap(px(12.)).map(|el| {
            if history && chart.is_empty() {
                return el.child(self.no_history(f));
            }
            let cpu = stat == Stat::Cpu;
            el.child(
                self.chart(chart, 150., None, f, cx)
                    .children(self.cores(f).filter(|_| cpu && self.moment.is_none())),
            )
            .child(strip)
            .when(history && self.moment.is_none(), |el| {
                el.child(small(f, HISTORY_NOTE))
            })
        });
        let col = col.child(graphs);
        if tokens {
            return col
                .child(self.agents(stat, f, cx))
                .children(self.which_models(f))
                .child(self.past_programs(stat, f, cx));
        }
        if self.looks_back() {
            return col
                .child(self.past_programs(stat, f, cx))
                .child(self.agents(stat, f, cx))
                .when(stat == Stat::Cpu && history, |el| {
                    el.child(self.chart(self.load_chart(), 110., None, f, cx))
                });
        }
        col.child(self.behind(stat, f, cx))
            .child(self.agents(stat, f, cx))
            .children(self.made_of(stat, f))
    }

    fn which_models(&self, f: Fold) -> Option<Div> {
        let parts = self.models();
        (!parts.is_empty()).then(|| {
            section(f, "Which models", "What they newly read and wrote.")
                .flex_none()
                .child(parts_panel(f, &parts, 190.))
        })
    }

    /// The parts a reading is made of.
    fn made_of(&self, stat: Stat, f: Fold) -> Option<Div> {
        let mut metrics = self.status["metrics"].clone();
        if let Some((used, user, system)) = self.cpu_split {
            metrics["cpu"] = json!({"used_pct": used, "user_pct": user, "system_pct": system});
        }
        let parts = model::parts_of(stat, &metrics);
        if parts.is_empty() {
            return None;
        }
        let list = parts_panel(f, &parts, 92.);
        let number = |v: &Value| v.as_f64().map_or("—".into(), |v| format!("{v:.1}"));
        let note = match stat {
            Stat::Memory => "“Free memory” above counts most of “Kept ready” too, because macOS can hand it over at once.".to_string(),
            Stat::Cpu => {
                let load = &metrics["load"];
                format!(
                    "Load was {} over the last minute, {} over five and {} over fifteen. Above {} means work waits for a core.",
                    number(&load["1"]),
                    number(&load["5"]),
                    number(&load["15"]),
                    metrics["cpu_count"].as_i64().unwrap_or(1),
                )
            }
            _ => "Swap is slow. A little is normal. A lot, together with little free memory, makes a Mac drag.".into(),
        };
        let title = match stat {
            Stat::Cpu => "What the cores do",
            Stat::Swap => "On disk",
            _ => "Where it is",
        };
        Some(
            section(f, title, "")
                .flex_none()
                .child(list)
                .child(small(f, note)),
        )
    }

    /// The programs behind a reading, biggest first. Each opens its processes.
    fn behind(&self, stat: Stat, f: Fold, cx: &mut Context<Self>) -> Div {
        let none = Vec::new();
        let all = self.sessions_doc["workloads"].as_array().unwrap_or(&none);
        let size = |u: &Usage| match stat {
            Stat::Cpu => u.cpu,
            Stat::Network => u.down + u.up,
            _ => u.mb,
        };
        let mut found: Vec<(&Value, Usage)> = all
            .iter()
            .map(|w| (w, self.usage(w)))
            .filter(|(_, u)| match stat {
                Stat::Cpu => u.cpu >= 0.5,
                Stat::Network => u.down + u.up >= 1.,
                _ => u.count > 0,
            })
            .collect();
        found.sort_by(|a, b| size(&b.1).total_cmp(&size(&a.1)));
        let items: Vec<_> = found
            .iter()
            .map(|(w, _)| SelectedItem::program(w))
            .collect();
        model::hold_order(&mut found, |(w, _)| SelectedItem::program(w), &self.held);
        let note = match stat {
            Stat::Memory | Stat::Tokens => "Open one to see its processes.",
            Stat::Cpu => "100% is one core working flat out. Open one to see its processes.",
            Stat::Swap => {
                "macOS does not say whose memory is on disk. The biggest programs are the likeliest."
            }
            Stat::Network => {
                "What each program sends and receives right now. Open one to see its processes."
            }
        };
        let quiet = match stat {
            Stat::Network if !cfg!(target_os = "macos") => {
                "Only macOS says which program uses the network."
            }
            Stat::Network if self.rates.is_none() => "Measuring",
            Stat::Network => "Nothing is using the network.",
            _ if all.is_empty() => "Reading processes",
            _ => "Nothing is working hard.",
        };
        let [first, second] = columns(stat);
        let head = |(label, width): (&'static str, f32)| {
            small(f, label).flex_none().w(px(width)).text_right()
        };
        let candidates = self.candidates.as_deref().unwrap_or_default();
        // Rows that trade places under the pointer invite the wrong click.
        let on_hover = cx.listener(move |this, over: &bool, _, cx| {
            this.held = if *over { items.clone() } else { Vec::new() };
            cx.notify();
        });
        let mut list = panel(f).id("behind-list").on_hover(on_hover).map(|el| {
            if found.is_empty() {
                return el.child(small(f, quiet).p(px(16.)));
            }
            el.child(
                h_flex()
                    .px(px(16.))
                    .py(px(8.))
                    .gap(px(12.))
                    .child(small(f, "Program").flex_1())
                    .child(head(first))
                    .child(head(second)),
            )
        });
        for (i, (w, u)) in found.iter().take(PROGRAMS).enumerate() {
            let item = SelectedItem::program(w);
            let open = self.selected.as_ref() == Some(&item);
            list = list.child(
                row(f, i + 1)
                    .id(("behind", i))
                    .cursor_pointer()
                    .when(open, |el| el.bg(f.selected))
                    .hover(|st| st.bg(f.hover))
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.toggle_selected(item.clone(), cx)),
                    )
                    .child(program_mark(f, w))
                    .child(two_lines(
                        f,
                        w["title"].as_str().unwrap_or("—").to_string(),
                        model::process_count(u.count),
                    ))
                    .when_some(
                        model::candidate_for_workload(candidates, w),
                        |el, candidate| el.child(self.candidate_button(candidate, cx)),
                    )
                    .children(numbers(stat, u.cpu, u.mb, (u.down, u.up))),
            );
            if open {
                list = list.children(self.process_list(w, stat, f));
            }
        }
        let sort = stat.sort();
        section(f, "Programs", note).flex_none().child(list).when(
            stat != Stat::Network && found.len() > PROGRAMS,
            |el| {
                el.child(
                    h_flex().child(
                        ghost("stat-all", "Show all programs")
                            .ml(px(-10.))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.sort = sort;
                                this.open_page(Page::Programs, window, cx)
                            })),
                    ),
                )
            },
        )
    }

    /// The processes of an open program, as a tree. `None` when they are not known.
    pub(super) fn process_list(&self, w: &Value, stat: Stat, f: Fold) -> Option<Div> {
        let group = self.group(w).filter(|g| !g.processes.is_empty())?;
        let size = |p: &Process| match stat {
            Stat::Cpu => p.cpu,
            Stat::Network => {
                let (down, up) = self.traffic(p);
                down + up
            }
            _ => p.rss_mb,
        };
        // Processes that use none of it only matter as parents of ones that do.
        let using = group.processes.iter().filter(|p| size(p) > 0.).count();
        let (tree, left, sum) = group.tree(using.clamp(1, PROCESSES), size);
        let rest = match stat {
            Stat::Cpu if sum < 1. => "idle".into(),
            Stat::Network if sum < 1. => "quiet".into(),
            Stat::Cpu => format!("using {sum:.0}%"),
            Stat::Network => format!("at {}", model::rate_label(sum as f32)),
            _ => format!("holding {}", model::size_label(sum)),
        };
        Some(
            v_flex()
                .w_full()
                .pb(px(12.))
                .bg(f.selected)
                .children(tree.into_iter().map(|(depth, p)| {
                    process_row(f, p.name.clone(), depth)
                        .when(p.stuck, |el| el.child(chip(f, "Frozen", Some(f.crashed))))
                        .when(p.zombie, |el| el.child(chip(f, "Zombie", Some(f.muted))))
                        .child(process_note(f, self.begins_chat(p, &group.processes), None))
                        .child(
                            figure(56., model::age_label(p.age as f64))
                                .font_weight(FontWeight::NORMAL)
                                .text_color(f.muted),
                        )
                        .child(
                            figure(56., p.pid.to_string())
                                .font_weight(FontWeight::NORMAL)
                                .text_color(f.muted),
                        )
                        .children(numbers(stat, p.cpu, p.rss_mb, self.traffic(p)))
                }))
                .when(left > 0, |el| {
                    el.child(
                        small(f, format!("{left} more, {rest}"))
                            .pl(px(46.))
                            .pt(px(4.)),
                    )
                }),
        )
    }
}

/// The parts of a whole, as a bar and a row for each. `name` is the width of their names.
fn parts_panel(f: Fold, parts: &[Part], name: f32) -> Div {
    let tone = |i: usize, spare: bool| if spare { f.track } else { f.tone(i) };
    let bar: Vec<_> = parts
        .iter()
        .enumerate()
        .filter(|(_, part)| !part.spare)
        .map(|(i, part)| (part.share, f.tone(i)))
        .collect();
    panel(f)
        .child(
            div()
                .px(px(16.))
                .pt(px(16.))
                .pb(px(8.))
                .child(shares(f, &bar)),
        )
        .children(parts.iter().enumerate().map(|(i, part)| {
            row(f, 0)
                .min_h(px(32.))
                .py(px(4.))
                .child(
                    div()
                        .flex_none()
                        .size(px(8.))
                        .rounded(px(2.))
                        .bg(tone(i, part.spare)),
                )
                .child(
                    div()
                        .flex_none()
                        .w(px(name))
                        .truncate()
                        .child(part.name.clone()),
                )
                .child(small(f, part.note.clone()).flex_1().min_w_0().truncate())
                .child(figure(72., part.label.clone()))
        }))
        .child(div().h(px(8.)))
}

/// The number columns of a row, whether it is a program or a process.
fn numbers(stat: Stat, cpu: f64, mb: f64, (down, up): (f64, f64)) -> [Div; 2] {
    let [(_, first), (_, second)] = columns(stat);
    match stat {
        Stat::Network => [
            figure(first, model::rate_label(down as f32)),
            figure(second, model::rate_label(up as f32)),
        ],
        _ => [
            figure(first, format!("{cpu:.0}%")),
            figure(second, model::size_label(mb)),
        ],
    }
}
