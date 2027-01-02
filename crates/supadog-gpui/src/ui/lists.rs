//! Chats and programs.

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;
use serde_json::Value;
use supadog_core::tokens::Count;
use supadog_ui::{
    Fold, brand_icon, chip, empty, facts, figure, meter, page, panel, row, section, segmented,
    small, two_lines,
};

use super::Main;
use super::home::program_mark;
use crate::model::{self, HARNESS_FILTERS, SelectedItem, Sort, Stat};

fn text(value: &Value) -> String {
    value.as_str().unwrap_or("—").to_string()
}

impl Main {
    pub(super) fn chats_page(&self, f: Fold, cx: &mut Context<Self>) -> impl IntoElement {
        let none = Vec::new();
        let all = self.sessions_doc["sessions"].as_array().unwrap_or(&none);
        let labels = model::harness_counts(all)
            .into_iter()
            .map(|(_, label, count)| format!("{label} {count}"));
        let active = HARNESS_FILTERS
            .iter()
            .position(|(_, key)| *key == self.harness_filter.as_deref())
            .unwrap_or(0);
        let view = cx.entity();
        let filters = segmented("harness", f, labels, active, move |i, _, cx| {
            view.update(cx, |this, cx| {
                this.harness_filter = HARNESS_FILTERS[i].1.map(ToOwned::to_owned);
                this.selected = None;
                cx.notify();
            })
        });
        let shown = model::filter_sessions(all, self.harness_filter.as_deref());
        let col = page("chats").gap(px(16.)).child(h_flex().child(filters));
        if shown.is_empty() {
            return col.child(if self.refreshing && all.is_empty() {
                empty(f, "Looking for chats", "")
            } else {
                empty(
                    f,
                    "No chats here right now",
                    match self.harness_filter.as_deref() {
                        Some("claude" | "codex" | "opencode") => {
                            "Chats that T3 Code or Agent Orchestrator opened with this tool are listed under those."
                        }
                        _ => "Chats from Claude, Codex, OpenCode, T3 Code and Agent Orchestrator show up here.",
                    },
                )
            });
        }
        let candidates = self.candidates.as_deref().unwrap_or_default();
        let mut list = panel(f);
        for (i, s) in shown.iter().take(80).enumerate() {
            let harness = text(&s["harness"]);
            let item = SelectedItem::Session {
                harness: harness.clone(),
                id: text(&s["id"]),
            };
            let open = self.selected.as_ref() == Some(&item);
            let pooled = model::session_is_pooled(s);
            let folder = model::worktree_basename(&s["worktree"]);
            let mut detail = [harness_name(&harness), folder.as_str()]
                .into_iter()
                .filter(|v| *v != "—")
                .collect::<Vec<_>>()
                .join(" in ");
            let used = self.tokens_of(&text(&s["id"]));
            let count = |c: &Count| model::token_label(c.new_tokens() as f32);
            if let Some([day, _]) = used.as_ref().filter(|[day, _]| day.answers > 0) {
                detail += &format!(", {} tokens in 24 hours", count(day));
            }
            let state = text(&s["state"]);
            list = list.child(
                row(f, i)
                    .id(("chat", i))
                    .cursor_pointer()
                    .when(open, |el| el.bg(f.selected))
                    .hover(|st| st.bg(f.hover))
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.toggle_selected(item.clone(), cx)),
                    )
                    .child(brand_icon(f, &harness, 20.))
                    .child(two_lines(f, text(&s["title"]), detail))
                    .when(state != "—", |el| {
                        el.child(chip(
                            f,
                            model::capital(&state),
                            Some(state_color(f, &state)),
                        ))
                    })
                    .child(
                        figure(72., model::session_memory_label(s))
                            .when(pooled, |el| el.text_color(f.muted)),
                    )
                    .when_some(
                        model::candidate_for_session(candidates, s),
                        |el, candidate| el.child(self.candidate_button(candidate, cx)),
                    ),
            );
            if open {
                list = list.child(
                    facts(
                        f,
                        model::attribution_explanation(s, false),
                        &[
                            ("Memory", model::session_rss_label(s)),
                            (
                                "Tokens",
                                used.map_or(String::new(), |[_, week]| {
                                    format!(
                                        "{} in 7 days, and {} reused",
                                        count(&week),
                                        model::token_label(week.cached as f32)
                                    )
                                }),
                            ),
                            ("Folder", text(&s["worktree"])),
                            ("Updated", text(&s["updated_at"])),
                            ("Chat ID", text(&s["id"])),
                            ("Note", text(&s["note"])),
                        ],
                    )
                    .bg(f.selected),
                );
            }
        }
        col.child(list).child(small(
            f,
            if shown.len() > 80 {
                format!("Showing 80 of {} chats.", shown.len())
            } else {
                "The most recent chats of each tool. “Shared” means the chat runs on a server that is listed under Programs.".into()
            },
        ))
    }

    pub(super) fn programs_page(&self, f: Fold, cx: &mut Context<Self>) -> impl IntoElement {
        let none = Vec::new();
        let all = self.sessions_doc["workloads"].as_array().unwrap_or(&none);
        let query = self.search.read(cx).value().to_string();
        let shown = model::programs(all, &query, self.sort);
        let col = page("programs").child(self.stuck_groups(f));
        if shown.is_empty() {
            return col.child(if all.is_empty() {
                empty(f, "Reading processes", "")
            } else {
                empty(f, format!("Nothing called “{}”", query.trim()), "")
            });
        }
        let largest = all
            .iter()
            .filter_map(|w| w["rss_mb"].as_f64())
            .fold(1.0, f64::max);
        let candidates = self.candidates.as_deref().unwrap_or_default();
        let head =
            |label: &'static str, width: f32| small(f, label).flex_none().w(px(width)).text_right();
        let mut list = panel(f).child(
            h_flex()
                .px(px(16.))
                .py(px(8.))
                .gap(px(12.))
                .border_b_1()
                .border_color(f.subtle_border)
                .child(small(f, "Program").flex_1())
                .child(head("CPU", 64.))
                .child(head("Memory", 72.)),
        );
        for (i, w) in shown.iter().take(60).enumerate() {
            let item = SelectedItem::program(w);
            let open = self.selected.as_ref() == Some(&item);
            let mb = w["rss_mb"].as_f64().unwrap_or(0.0);
            let cpu = w["cpu"].as_f64();
            list = list.child(
                row(f, i)
                    .id(("program", i))
                    .cursor_pointer()
                    .when(open, |el| el.bg(f.selected))
                    .hover(|st| st.bg(f.hover))
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.toggle_selected(item.clone(), cx)),
                    )
                    .child(program_mark(f, w))
                    .child(two_lines(
                        f,
                        text(&w["title"]),
                        model::process_count(w["process_count"].as_u64().unwrap_or(0) as usize),
                    ))
                    .when(model::is_chat_server(w), |el| {
                        el.child(chip(f, "Shared by chats", None))
                    })
                    .when_some(
                        model::candidate_for_workload(candidates, w),
                        |el, candidate| el.child(self.candidate_button(candidate, cx)),
                    )
                    .child(
                        div()
                            .flex_none()
                            .w(px(110.))
                            .child(meter(f, mb / largest, f.ink)),
                    )
                    .child(figure(64., cpu.map_or("—".into(), |v| format!("{v:.0}%"))))
                    .child(figure(72., model::size_label(mb))),
            );
            if open {
                let harness = w["harness"]
                    .as_str()
                    .map_or(String::new(), |h| harness_name(h).to_string());
                let by = match self.sort {
                    Sort::Memory => Stat::Memory,
                    Sort::Cpu => Stat::Cpu,
                };
                let processes = self.process_list(w, by, f);
                list = list.child(
                    facts(
                        f,
                        model::attribution_explanation(w, true),
                        &[
                            ("Tool", harness),
                            ("Folder", text(&w["worktree"])),
                            ("State", model::capital(&text(&w["state"]))),
                            (
                                "Process IDs",
                                // The list below says more.
                                model::detail_pid_preview(w, self.is_remote())
                                    .filter(|_| processes.is_none())
                                    .unwrap_or_default(),
                            ),
                        ],
                    )
                    .bg(f.selected),
                );
                list = list.children(processes);
            }
        }
        let total = self.status["accounted"]["total_process_rss_mb"].as_f64();
        col.child(
            v_flex()
                .gap(px(12.))
                .child(list)
                .when_some(total, |el, total| {
                    el.child(small(
                        f,
                        format!(
                            "Programs hold {} in all. A server shared by several chats is counted once.",
                            model::size_label(total)
                        ),
                    ))
                })
                .when(shown.len() > 60, |el| {
                    el.child(small(f, format!("Showing the first 60 of {}.", shown.len())))
                }),
        )
    }

    /// Processes that no longer respond. Shown only when there are some.
    fn stuck_groups(&self, f: Fold) -> impl IntoElement {
        let groups = self.status["stuck_groups"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let list = (!groups.is_empty()).then(|| {
            section(
                f,
                "Stuck",
                "Frozen processes wait on the system. Zombies have ended, but their parent has not noticed. The ones that are safe to end are on Clean up.",
            )
            .child(panel(f).children(groups.iter().enumerate().map(|(i, g)| {
                let n = |key: &str| g[key].as_i64().unwrap_or(0);
                let sample = g["sample"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(", ");
                row(f, i)
                    .child(two_lines(f, text(&g["root_label"]), sample))
                    .when(n("stuck") > 0, |el| {
                        el.child(chip(f, format!("{} frozen", n("stuck")), Some(f.crashed)))
                    })
                    .when(n("zombie") > 0, |el| {
                        el.child(chip(
                            f,
                            format!("{} zombies", n("zombie")),
                            Some(f.muted),
                        ))
                    })
                    .child(figure(
                        72.,
                        model::size_label(n("rss_bytes") as f64 / 1_048_576.0),
                    ))
            })))
        });
        div().when(list.is_none(), |el| el.hidden()).children(list)
    }
}

fn state_color(f: Fold, state: &str) -> Hsla {
    match state.to_lowercase().as_str() {
        "busy" | "running" | "working" | "active" | "waiting" => f.live,
        "done" | "ready" => f.landed,
        "error" | "failed" | "crashed" => f.crashed,
        _ => f.muted,
    }
}

pub(super) fn harness_name(id: &str) -> &str {
    match id {
        "ao" => "Agent Orchestrator",
        "t3" => "T3 Code",
        "opencode" => "OpenCode",
        "claude" => "Claude Code",
        "codex" => "Codex",
        "muse" => "Muse",
        "pi" => "Pi",
        "gemini" => "Gemini",
        "amp" => "Amp",
        "grok" => "Grok",
        "copilot" => "Copilot",
        "cursor-agent" | "cursor" => "Cursor",
        other => other,
    }
}
