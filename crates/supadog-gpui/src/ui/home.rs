//! Clean up: what can go, one button to get rid of it, and what else is using memory.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::{Disableable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;
use supadog_core::cleanup::{Candidate, Outcome};
use supadog_core::pulse::Pulse;
use supadog_ui::{
    DotGraph, Fold, brand_icon, button, chip, figure, ghost, icon, meter, page, panel, primary,
    row, section, small, two_lines,
};

use super::Main;
use crate::model::{self, Page, Pending, SelectedItem, Stat};

/// Columns in the small graphs: two minutes.
const RECENT: usize = 60;

impl Main {
    pub(super) fn clean_up_page(&self, f: Fold, cx: &mut Context<Self>) -> impl IntoElement {
        let (ready, optional) =
            model::split_candidates(self.candidates.as_deref().unwrap_or_default());
        page("clean-up")
            .child(self.verdict(&ready, &optional, f, cx))
            .child(self.vitals(f, cx))
            .when(!self.results.is_empty(), |el| {
                el.child(self.last_results(f))
            })
            .when(!ready.is_empty(), |el| {
                el.child(self.candidate_list(
                    "Ready to clean",
                    "Frozen, left over, or idle for a long time.",
                    &ready,
                    f,
                    cx,
                ))
            })
            .when(!optional.is_empty(), |el| {
                el.child(self.candidate_list(
                    "You could also close",
                    "Still working, but quiet for a while.",
                    &optional,
                    f,
                    cx,
                ))
            })
            .child(self.top_memory(f, cx))
            .when(!self.is_remote(), |el| el.child(self.advice(f, cx)))
    }

    /// One sentence about this machine and the one button that helps.
    fn verdict(
        &self,
        ready: &[Candidate],
        optional: &[Candidate],
        f: Fold,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let level = self.status["level"].as_str().unwrap_or("");
        let pressured = matches!(level, "WARN" | "EMERGENCY");
        let checking = self.candidates.is_none() && !self.is_remote();
        let freed: f64 = ready.iter().map(|c| c.rss_mb).sum();
        let free = model::fmt_num(&self.status["metrics"]["memory"]["free_pct"], 0);
        let (title, detail) = if self.is_remote() {
            (
                model::level_word(level).to_string(),
                "Look around from here. Clean it up on the machine itself.".to_string(),
            )
        } else if checking {
            (
                "Checking this Mac".into(),
                "Looking for frozen, left over, and idle processes.".into(),
            )
        } else if !ready.is_empty() {
            (
                match ready.len() {
                    1 => "1 thing to clean up".into(),
                    n => format!("{n} things to clean up"),
                },
                format!(
                    "Frees about {}. Nothing ends until you confirm.",
                    model::size_label(freed)
                ),
            )
        } else if pressured {
            (
                "Nothing broken, but this Mac is busy".into(),
                if optional.is_empty() {
                    "The biggest memory users are below.".into()
                } else {
                    "Close something below to free memory.".into()
                },
            )
        } else {
            (
                "All clean".into(),
                format!("Nothing is frozen or left over. {free}% of memory is free."),
            )
        };
        let working = !self.working.is_empty();
        let ready = ready.to_vec();
        let reasons = model::explain_reasons(&self.status);
        v_flex()
            .gap(px(12.))
            .pt(px(8.))
            .child(
                h_flex()
                    .gap(px(24.))
                    .items_center()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(4.))
                            .child(
                                div()
                                    .text_size(px(28.))
                                    .line_height(relative(1.15))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(title),
                            )
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .text_color(f.secondary)
                                    .child(detail),
                            ),
                    )
                    .when(!ready.is_empty(), |el| {
                        el.child(
                            primary("clean-all", "Clean up")
                                .loading(working)
                                .disabled(working)
                                .tooltip("⇧⌘K")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.confirm(Pending::Clean(ready.clone()), cx)
                                })),
                        )
                    }),
            )
            .when(!reasons.is_empty(), |el| {
                el.child(
                    h_flex().gap(px(8.)).flex_wrap().children(
                        reasons
                            .into_iter()
                            .map(|reason| chip(f, reason, Some(f.level(level)))),
                    ),
                )
            })
    }

    /// Four live readings that say whether the machine is fine. Each opens for a closer look.
    fn vitals(&self, f: Fold, cx: &mut Context<Self>) -> impl IntoElement {
        let m = &self.status["metrics"];
        let s = &self.settings;
        let latest = self
            .beats
            .back()
            .filter(|_| !self.is_remote())
            .map(|b| b.pulse.clone())
            .unwrap_or_default();
        // The live reading is newer; the snapshot covers other machines and the first seconds.
        let pick = |live: Option<f32>, saved: Option<f64>| live.map(f64::from).or(saved);
        let free = pick(latest.free_pct, m["memory"]["free_pct"].as_f64());
        let cpu = pick(latest.cpu_pct, m["cpu"]["used_pct"].as_f64());
        let swap = pick(latest.swap_gb, m["memory"]["swap_used_gb"].as_f64());
        let text = |v: Option<f64>, unit: &str, digits: usize| {
            v.map_or("—".to_string(), |v| format!("{v:.digits$}{unit}"))
        };
        let recent =
            |value: fn(&Pulse) -> Option<f32>| model::live(&self.beats, RECENT, value).values;
        let graph = |id: &'static str, values: Vec<Option<f32>>| {
            DotGraph::new(id, f, values).bare().live(true).height(36.)
        };
        let swap_top = s.emergency_swap_gb.max(1.0) as f32;
        let down = recent(|p| p.down);
        let busiest = down.iter().flatten().copied().fold(0.0, f32::max);
        let cells = [
            (
                Stat::Memory,
                "Free memory",
                text(free, "%", 0),
                format!("Warns below {:.0}%", s.warn_free_pct),
                graph("v-free", recent(|p| p.free_pct))
                    .limits(Some((s.warn_free_pct as f32, "".into())), None)
                    .low_is_bad(),
            ),
            (
                Stat::Cpu,
                "CPU",
                text(cpu, "%", 0),
                format!(
                    "Load {} per core",
                    model::fmt_num(&m["load"]["per_core"], 1)
                ),
                graph("v-cpu", recent(|p| p.cpu_pct)),
            ),
            (
                Stat::Swap,
                "Swap",
                text(swap, " GB", 1),
                format!("Warns at {:.0} GB", s.warn_swap_gb),
                graph("v-swap", recent(|p| p.swap_gb))
                    .max(swap_top)
                    .limits(Some((s.warn_swap_gb as f32, "".into())), None),
            ),
            (
                Stat::Network,
                "Download",
                latest.down.map_or("—".into(), model::rate_label),
                format!("Upload {}", latest.up.map_or("—".into(), model::rate_label)),
                graph("v-net", down).max(model::ceiling(busiest, 100_000.)),
            ),
        ];
        let show_graphs = !self.is_remote();
        panel(f).child(
            h_flex()
                .items_stretch()
                .children(cells.into_iter().enumerate().map(
                    |(i, (stat, label, value, note, graph))| {
                        v_flex()
                            .id(label)
                            .flex_1()
                            .min_w_0()
                            .p(px(16.))
                            .gap(px(8.))
                            .cursor_pointer()
                            .when(i > 0, |el| el.border_l_1().border_color(f.subtle_border))
                            .hover(|st| st.bg(f.hover))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_stat(stat, window, cx)
                            }))
                            .child(
                                h_flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(8.))
                                    .child(small(f, label).flex_none())
                                    .child(
                                        figure(0., value)
                                            .w_auto()
                                            .text_size(px(16.))
                                            .font_weight(FontWeight::SEMIBOLD),
                                    ),
                            )
                            .when(show_graphs, |el| el.child(graph))
                            .child(small(f, note).text_size(px(11.)).truncate())
                    },
                )),
        )
    }

    fn candidate_list(
        &self,
        title: &'static str,
        note: &'static str,
        items: &[Candidate],
        f: Fold,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        section(f, title, note).child(
            panel(f).children(
                items
                    .iter()
                    .enumerate()
                    .map(|(i, c)| {
                        row(f, i)
                            .child(icon(action_icon(&c.action), 16., f.muted))
                            .child(two_lines(f, c.title.clone(), c.detail.clone()))
                            .child(figure(72., model::size_label(c.rss_mb)))
                            .child(
                                h_flex()
                                    .flex_none()
                                    .w(px(84.))
                                    .justify_end()
                                    .child(self.candidate_button(c, cx)),
                            )
                    })
                    .collect::<Vec<_>>(),
            ),
        )
    }

    /// The button that gets rid of one thing, wherever that thing is listed.
    pub(super) fn candidate_button(&self, candidate: &Candidate, cx: &mut Context<Self>) -> Button {
        let item = candidate.clone();
        button(
            SharedString::from(format!("act-{}", candidate.key)),
            candidate.verb.clone(),
        )
        .loading(self.working.contains(&candidate.key))
        .disabled(!self.working.is_empty())
        .on_click(
            cx.listener(move |this, _, _, cx| this.confirm(Pending::Clean(vec![item.clone()]), cx)),
        )
    }

    fn last_results(&self, f: Fold) -> impl IntoElement {
        section(f, "Last cleanup", "").child(panel(f).children(
            self.results.iter().enumerate().map(|(i, r)| {
                let (label, color, detail) = match r.outcome {
                    Outcome::Done => (
                        "Gone",
                        f.landed,
                        format!("Freed about {}", model::size_label(r.freed_mb)),
                    ),
                    Outcome::Skipped => ("Left alone", f.muted, r.detail.clone()),
                    Outcome::Failed => ("Failed", f.crashed, r.detail.clone()),
                };
                row(f, i)
                    .child(two_lines(f, r.title.clone(), detail))
                    .child(chip(f, label, Some(color)))
            }),
        ))
    }

    fn top_memory(&self, f: Fold, cx: &mut Context<Self>) -> impl IntoElement {
        let workloads = self.sessions_doc["workloads"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let largest = workloads
            .first()
            .and_then(|w| w["rss_mb"].as_f64())
            .unwrap_or(1.0);
        let list = panel(f)
            .children(workloads.iter().take(5).enumerate().map(|(i, w)| {
                let mb = w["rss_mb"].as_f64().unwrap_or(0.0);
                let item = SelectedItem::program(w);
                row(f, i)
                    .id(("top", i))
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
                    .when(model::is_chat_server(w), |el| {
                        el.child(chip(f, "Shared by chats", None))
                    })
                    .child(
                        div()
                            .flex_none()
                            .w(px(140.))
                            .child(meter(f, mb / largest, f.ink)),
                    )
                    .child(figure(72., model::size_label(mb)))
            }))
            .when(workloads.is_empty(), |el| {
                el.child(small(f, "Reading processes").p(px(16.)))
            });
        section(f, "Using the most memory", "").child(list).child(
            h_flex().child(
                // Lines its label up with the text above.
                ghost("all-programs", "Show all programs")
                    .ml(px(-10.))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_page(Page::Programs, window, cx)
                    })),
            ),
        )
    }
}

/// The mark of the tool a program belongs to, or a plain app icon.
pub(super) fn program_mark(f: Fold, workload: &serde_json::Value) -> AnyElement {
    let title = workload["title"].as_str().unwrap_or("");
    let brand = match workload["harness"].as_str() {
        // Collected as a program, but supadog has its mark.
        Some("" | "app") | None => match title {
            "Docker" | "OrbStack" => Some("docker"),
            "Cursor" => Some("cursor"),
            "Ollama" => Some("ollama"),
            "LM Studio" => Some("lmstudio"),
            _ => None,
        },
        harness => harness,
    };
    match brand {
        Some(brand) => brand_icon(f, brand, 18.),
        None => h_flex()
            .flex_none()
            .size(px(18.))
            .justify_center()
            .items_center()
            .child(icon(IconName::AppWindow, 16., f.muted))
            .into_any_element(),
    }
}

fn action_icon(action: &str) -> IconName {
    match action {
        "exit_idle_ao_session" => IconName::MessagesSquare,
        "close_idle_app" => IconName::AppWindow,
        "stop_dev_server" => IconName::Terminal,
        "kill_detached_ao_host" => IconName::Ghost,
        _ => IconName::Snowflake,
    }
}
