//! Activity: live graphs, and the same readings over the last day. Each graph opens its reading.

use gpui_kit::assets::IconName;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;
use supadog_core::pulse::Pulse;
use supadog_core::tokens::Tokens;
use supadog_ui::{
    DotGraph, Fold, core_grid, empty, figure, icon, page, panel, row, section, small,
};

use super::Main;
use super::home::program_mark;
use crate::model::{self, MetricSample, Page, Range, SelectedItem, Series, Sort, Stat};
use crate::platform;

/// Columns in a live graph: five minutes.
const LIVE: usize = 150;

pub(super) const HISTORY_NOTE: &str = "Each column shows the worst reading in its time. Empty columns mean the Mac slept or the watchdog was off.";

fn percent(v: f32) -> String {
    format!("{v:.0}%")
}

fn gigabytes(v: f32) -> String {
    format!("{v:.1} GB")
}

fn plain(v: f32) -> String {
    format!("{v:.1}")
}

/// A graph with its name, the newest value, and what the range held.
pub(super) struct Chart {
    id: &'static str,
    name: &'static str,
    note: String,
    series: Series,
    below: Option<Series>,
    max: f32,
    format: fn(f32) -> String,
    limits: Option<(f64, f64)>,
    low_is_bad: bool,
    live: bool,
    /// Seconds each value covers.
    pub(super) width: i64,
    /// Shown in place of the newest value.
    sum: Option<String>,
}

impl Main {
    pub(super) fn shows_range(&self) -> bool {
        let history = self.stat.is_none_or(|(stat, _)| stat.has_history());
        self.page == Page::Activity && !self.is_remote() && history
    }

    /// Whether the ranges on offer are the ones for tokens.
    pub(super) fn counts_tokens(&self) -> bool {
        self.stat.is_some_and(|(stat, _)| stat == Stat::Tokens)
    }

    /// The range the graph of a reading shows.
    pub(super) fn range_of(&self, stat: Stat) -> Range {
        self.range.offered(stat == Stat::Tokens)
    }

    /// The graph of one reading, over the range the user picked.
    pub(super) fn stat_chart(&self, stat: Stat) -> Chart {
        let range = self.range_of(stat);
        let live = range == Range::Live || !stat.has_history();
        let s = &self.settings;
        let beat = |value: fn(&Pulse) -> Option<f32>| model::live(&self.beats, LIVE, value);
        let log = |worst: fn(f32, f32) -> f32, value: fn(&MetricSample) -> Option<f64>| {
            model::history(&self.samples, range, platform::now(), worst, value)
        };
        let latest = self.beats.back().map(|b| &b.pulse);
        let base = Chart {
            id: "",
            name: "",
            note: String::new(),
            series: Series::default(),
            below: None,
            max: 100.,
            format: percent,
            limits: None,
            low_is_bad: false,
            live,
            width: if live {
                model::LIVE_STEP
            } else {
                range.width(stat == Stat::Tokens)
            },
            sum: None,
        };
        match stat {
            Stat::Memory => Chart {
                id: "g-free",
                name: "Free memory",
                note: self.status["metrics"]["memory"]["total_gb"]
                    .as_f64()
                    .map_or(String::new(), |gb| format!("Of {gb:.0} GB")),
                series: if live {
                    beat(|p| p.free_pct)
                } else {
                    log(f32::min, |s| Some(s.free_pct))
                },
                limits: Some((s.warn_free_pct, s.emergency_free_pct)),
                low_is_bad: true,
                ..base
            },
            Stat::Cpu => Chart {
                id: "g-cpu",
                name: "CPU",
                note: match latest.filter(|_| live) {
                    Some(pulse) => format!("Load {:.1}", pulse.load),
                    None => "All cores together".into(),
                },
                series: if live {
                    beat(|p| p.cpu_pct)
                } else {
                    log(f32::max, |s| s.cpu_pct)
                },
                ..base
            },
            Stat::Swap => {
                let series = if live {
                    beat(|p| p.swap_gb)
                } else {
                    log(f32::max, |s| Some(s.swap_gb))
                };
                let least = if live { 1. } else { s.emergency_swap_gb as f32 };
                let max = model::ceiling(series.highest().unwrap_or(0.), least);
                let disk = latest.and_then(|p| p.disk_free_gb.zip(p.disk_total_gb));
                Chart {
                    id: "g-swap",
                    name: "Swap",
                    note: match disk.filter(|_| live) {
                        Some((free, total)) => format!("{free:.0} GB of {total:.0} GB disk free"),
                        None => "Memory parked on disk".into(),
                    },
                    series,
                    max,
                    format: gigabytes,
                    // A limit far above the graph would only flatten it.
                    limits: (max >= s.warn_swap_gb as f32)
                        .then_some((s.warn_swap_gb, s.emergency_swap_gb)),
                    ..base
                }
            }
            Stat::Tokens => {
                let none = Tokens::default();
                let tokens = self.tokens.as_ref().unwrap_or(&none);
                let series = model::token_history(tokens, range, platform::now());
                let max = model::ceiling(series.highest().unwrap_or(0.), 10_000.);
                let chart = Chart {
                    id: "g-tokens",
                    name: "Tokens",
                    series,
                    max,
                    format: model::token_label,
                    ..base
                };
                let (from, to) = chart.span().unwrap_or_default();
                let total = tokens.total(from, to);
                Chart {
                    note: match self.tokens {
                        None => "Counting".into(),
                        Some(_) => format!(
                            "Read and written by your agents in {}. {} more were reused",
                            range.phrase(),
                            model::token_label(total.cached as f32)
                        ),
                    },
                    sum: Some(match self.tokens {
                        None => "—".into(),
                        Some(_) => model::token_label(total.new_tokens() as f32),
                    }),
                    ..chart
                }
            }
            Stat::Network => {
                let (down, up) = (beat(|p| p.down), beat(|p| p.up));
                let busiest = [down.highest(), up.highest()]
                    .into_iter()
                    .flatten()
                    .fold(0., f32::max);
                Chart {
                    id: "g-net",
                    name: "Download",
                    note: format!(
                        "Up {}, below the line",
                        up.latest().map_or("—".into(), model::rate_label)
                    ),
                    series: down,
                    below: Some(up),
                    max: model::ceiling(busiest, 100_000.),
                    format: model::rate_label,
                    ..base
                }
            }
        }
    }

    pub(super) fn load_chart(&self) -> Chart {
        let s = &self.settings;
        let range = self.range_of(Stat::Cpu);
        let series = model::history(&self.samples, range, platform::now(), f32::max, |s| {
            Some(s.load_per_core)
        });
        let max = model::ceiling(series.highest().unwrap_or(0.), 4.);
        Chart {
            id: "g-load",
            name: "Load per core",
            note: "Work waiting for a turn. Above 1 means waiting.".into(),
            series,
            below: None,
            max,
            format: plain,
            limits: (max >= s.warn_load as f32).then_some((s.warn_load, s.emergency_load)),
            low_is_bad: false,
            live: false,
            width: range.width(false),
            sum: None,
        }
    }

    /// Draw a graph. A click on a column looks at that moment. With `opens`, the whole panel leads
    /// to that reading.
    pub(super) fn chart(
        &self,
        c: Chart,
        height: f32,
        opens: Option<Stat>,
        f: Fold,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let now = c.series.latest();
        let span = c
            .series
            .lowest()
            .zip(c.series.highest())
            .filter(|_| c.sum.is_none())
            .map(|(lo, hi)| format!("Low {}, high {}", (c.format)(lo), (c.format)(hi)));
        let (times, width) = (c.series.times.clone(), c.width);
        let marked = self
            .moment
            .filter(|_| opens.is_none())
            .and_then(|(from, to)| {
                let inside = |at: &i64| at + width > from && *at < to;
                let first = times.iter().position(inside)?;
                Some(first..times.iter().rposition(inside)? + 1)
            });
        let view = cx.weak_entity();
        let pick = move |values: std::ops::Range<usize>, window: &mut Window, cx: &mut App| {
            let moment = (times[values.start], times[values.end - 1] + width);
            let _ = view.update(cx, |this, cx| {
                if let Some(stat) = opens {
                    this.open_stat(stat, window, cx);
                }
                this.look_at(Some(moment), cx);
            });
        };
        let clock = |at: &i64| -> SharedString {
            if c.live {
                platform::clock_seconds(*at).into()
            } else {
                platform::clock(*at).into()
            }
        };
        let label = |v: f64, word: &str| {
            // The graph writes the value itself.
            Some((v as f32, SharedString::from(word.to_string())))
        };
        let mut graph = DotGraph::new(c.id, f, c.series.values)
            .max(c.max)
            .live(c.live)
            .times(c.series.times.iter().map(clock).collect())
            .format(c.format)
            .marked(marked)
            .height(height);
        // On the page of a reading the lists follow its own graph, not the one beside it.
        if opens.is_some() || c.id != "g-load" {
            graph = graph.on_pick(pick);
        }
        if let Some((warn, critical)) = c.limits {
            graph = graph.limits(label(warn, "Warns at"), label(critical, "Critical at"));
        }
        if c.low_is_bad {
            graph = graph.low_is_bad();
        }
        if let Some(below) = c.below {
            graph = graph.below(below.values);
        }
        panel(f)
            .id(SharedString::from(format!("panel-{}", c.id)))
            .when_some(opens, |el, stat| {
                el.cursor_pointer()
                    .hover(|st| st.border_color(f.control_border))
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.open_stat(stat, window, cx)),
                    )
            })
            .child(
                v_flex()
                    .p(px(16.))
                    .gap(px(12.))
                    .child(
                        v_flex()
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .child(
                                        div()
                                            .text_size(px(14.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(c.name),
                                    )
                                    .when(opens.is_some(), |el| {
                                        el.child(icon(IconName::ChevronRight, 14., f.muted))
                                    })
                                    .child(div().flex_1())
                                    .child(
                                        figure(
                                            0.,
                                            c.sum.unwrap_or(now.map_or("—".into(), c.format)),
                                        )
                                        .w_auto()
                                        .text_size(px(18.))
                                        .font_weight(FontWeight::SEMIBOLD),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .gap(px(12.))
                                    .justify_between()
                                    .child(small(f, c.note).min_w_0().truncate())
                                    .children(span.map(|text| small(f, text).flex_none())),
                            ),
                    )
                    .child(graph),
            )
    }

    /// The meters of every core, under the CPU graph.
    pub(super) fn cores(&self, f: Fold) -> Option<Div> {
        let cores = &self.beats.back()?.pulse.cores;
        (self.range_of(Stat::Cpu) == Range::Live && !cores.is_empty()).then(|| {
            v_flex()
                .px(px(16.))
                .pb(px(16.))
                .gap(px(8.))
                .child(core_grid(f, cores))
                .child(small(f, format!("{} cores", cores.len())))
        })
    }

    pub(super) fn only_here(&self, f: Fold) -> Div {
        empty(
            f,
            "Only shown for this Mac",
            "supadog on the other machine does not share its history.",
        )
    }

    pub(super) fn no_history(&self, f: Fold) -> Div {
        empty(
            f,
            "No history yet",
            "The watchdog writes it. Doctor shows whether it is running.",
        )
    }

    pub(super) fn activity_page(&self, f: Fold, cx: &mut Context<Self>) -> impl IntoElement {
        let col = page("activity").gap(px(16.));
        if self.is_remote() {
            return col.child(self.only_here(f));
        }
        let draw = |stat: Stat, height: f32, cx: &mut Context<Self>| {
            self.chart(self.stat_chart(stat), height, Some(stat), f, cx)
        };
        if self.range_of(Stat::Cpu) == Range::Live {
            let half = |el: Stateful<Div>| div().flex_1().min_w_0().child(el);
            return col
                .child(draw(Stat::Cpu, 150., cx).children(self.cores(f)))
                .child(draw(Stat::Memory, 150., cx))
                .child(
                    h_flex()
                        .items_stretch()
                        .gap(px(16.))
                        .child(half(draw(Stat::Network, 130., cx)))
                        .child(half(draw(Stat::Swap, 130., cx))),
                )
                .child(draw(Stat::Tokens, 120., cx))
                .child(self.busiest_programs(f, cx));
        }
        if self.stat_chart(Stat::Memory).is_empty() {
            return col.child(self.no_history(f));
        }
        col.child(draw(Stat::Memory, 150., cx))
            .child(draw(Stat::Cpu, 130., cx))
            .child(draw(Stat::Swap, 130., cx))
            .child(self.chart(self.load_chart(), 110., Some(Stat::Cpu), f, cx))
            .child(draw(Stat::Tokens, 120., cx))
            .child(small(
                f,
                format!("{HISTORY_NOTE} Token columns add up everything in their time."),
            ))
    }

    fn busiest_programs(&self, f: Fold, cx: &mut Context<Self>) -> Div {
        let all = self.sessions_doc["workloads"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let top: Vec<_> = model::programs(&all, "", Sort::Cpu)
            .into_iter()
            .filter(|w| w["cpu"].as_f64().unwrap_or(0.) >= 1.)
            .take(6)
            .collect();
        section(f, "Busiest programs", "100% is one core working flat out.").child(
            panel(f)
                .when(top.is_empty(), |el| {
                    el.child(small(f, "Nothing is working hard.").p(px(16.)))
                })
                .children(top.iter().enumerate().map(|(i, w)| {
                    let item = SelectedItem::program(w);
                    row(f, i)
                        .id(("busy", i))
                        .cursor_pointer()
                        .hover(|st| st.bg(f.hover))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_program(item.clone(), window, cx)
                        }))
                        .child(program_mark(f, w))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(w["title"].as_str().unwrap_or("—").to_string()),
                        )
                        .child(figure(
                            64.,
                            format!("{:.0}%", w["cpu"].as_f64().unwrap_or(0.)),
                        ))
                        .child(figure(
                            72.,
                            model::size_label(w["rss_mb"].as_f64().unwrap_or(0.)),
                        ))
                })),
        )
    }
}

impl Chart {
    /// The time it covers. `None` before the first reading.
    pub(super) fn span(&self) -> Option<(i64, i64)> {
        let first = self.series.times.iter().find(|at| **at > 0)?;
        Some((*first, self.series.times.last()? + self.width))
    }

    pub(super) fn is_empty(&self) -> bool {
        self.series.latest().is_none()
    }
}
