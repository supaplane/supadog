//! Doctor: is supadog itself working, and what has it done.

use gpui_kit::component::clipboard::Clipboard;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;
use supadog_ui::{Fold, button, chip, empty, page, panel, row, section, small, two_lines};

use super::Main;
use crate::model::{self, DoctorSnapshot, Page};

/// One line of the checkup.
struct Check {
    name: String,
    detail: String,
    state: State,
    fix: Option<Fix>,
}

#[derive(Clone, Copy, PartialEq)]
enum State {
    Good,
    /// supadog works without it.
    Optional,
    Bad,
}

enum Fix {
    /// A command to run in Terminal.
    Command(&'static str),
    Open(&'static str, Page),
}

impl Main {
    fn checks(&self, doctor: &DoctorSnapshot) -> Vec<Check> {
        let mut checks = Vec::new();
        for service in &doctor.services {
            let server = service.label.ends_with("server");
            checks.push(Check {
                name: if server {
                    "Sharing with other machines".into()
                } else {
                    "Watchdog in the background".into()
                },
                detail: match (service.loaded, server) {
                    (true, false) => "Checks this Mac every 30 seconds".into(),
                    (true, true) => format!("Read only, {} access tokens", doctor.token_count),
                    (false, true) => "Off. Only needed to look at this Mac from another one.".into(),
                    (false, false) => {
                        "Not running, so there is no history and nothing is cleaned while the window is closed.".into()
                    }
                },
                state: match (service.loaded, server) {
                    (true, _) => State::Good,
                    (false, true) => State::Optional,
                    (false, false) => State::Bad,
                },
                fix: (!service.loaded).then_some(Fix::Command(if server {
                    "supadog install --with-server"
                } else {
                    "supadog install"
                })),
            });
        }
        let stale = self.stale();
        checks.push(Check {
            name: "Readings".into(),
            detail: match &stale {
                Some(age) => format!("The last one is {age}"),
                None => "Up to date".into(),
            },
            state: if stale.is_some() {
                State::Bad
            } else {
                State::Good
            },
            fix: None,
        });
        if let Some(rt) = &self.runtime {
            checks.push(Check {
                name: "Docker".into(),
                detail: rt.docker_status.clone(),
                state: if rt.docker_available {
                    State::Good
                } else {
                    State::Optional
                },
                fix: None,
            });
        }
        checks.push(Check {
            name: "Advice".into(),
            detail: if self.ai.is_set_up() {
                format!(
                    "From {}",
                    supadog_core::ai::provider(&self.ai.provider).label
                )
            } else {
                "No model chosen".into()
            },
            state: if self.ai.is_set_up() {
                State::Good
            } else {
                State::Optional
            },
            fix: (!self.ai.is_set_up()).then_some(Fix::Open("Choose", Page::Ai)),
        });
        let tools: Vec<_> = self
            .mcp_targets
            .iter()
            .filter(|t| t.detected && t.automatic)
            .collect();
        if !tools.is_empty() {
            let connected = tools.iter().filter(|t| t.installed).count();
            checks.push(Check {
                name: "MCP in your AI tools".into(),
                detail: format!("{connected} of {} connected", tools.len()),
                state: if connected > 0 {
                    State::Good
                } else {
                    State::Optional
                },
                fix: (connected < tools.len()).then_some(Fix::Open("Connect", Page::Ai)),
            });
        }
        checks
    }

    pub(super) fn doctor_page(&self, f: Fold, cx: &mut Context<Self>) -> impl IntoElement {
        let col = page("doctor");
        let Some(doctor) = &self.doctor else {
            return col.child(empty(f, "Running the checkup", ""));
        };
        let checks = self.checks(doctor);
        let bad = checks.iter().filter(|c| c.state == State::Bad).count();
        let good = checks.iter().filter(|c| c.state == State::Good).count();
        let (title, detail) = match bad {
            0 => (
                "supadog is healthy".to_string(),
                format!("{good} checks passed."),
            ),
            1 => (
                "1 thing needs you".into(),
                format!("{good} other checks passed."),
            ),
            n => (
                format!("{n} things need you"),
                format!("{good} other checks passed."),
            ),
        };
        let home = supadog_core::util::home_dir();
        let home = home.to_string_lossy();
        col.child(
            v_flex()
                .pt(px(8.))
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
        .child(
            panel(f).children(
                checks
                    .into_iter()
                    .enumerate()
                    .map(|(i, c)| check_row(i, c, f, cx))
                    .collect::<Vec<_>>(),
            ),
        )
        .child(
            section(
                f,
                "Where chats come from",
                "supadog reads these files to match chats to their processes. It never changes them.",
            )
            .child(panel(f).children(doctor.paths.iter().enumerate().map(|(i, p)| {
                row(f, i)
                    .child(two_lines(
                        f,
                        p.name.clone(),
                        model::tidy_path(&p.path, &home),
                    ))
                    .child(if p.present {
                        chip(f, "Found", Some(f.landed))
                    } else {
                        chip(f, "Not here", Some(f.muted))
                    })
            }))),
        )
        .child(
            section(f, "What supadog did", "").child(if doctor.audit_tail.is_empty() {
                empty(f, "Nothing yet", "Every cleanup is recorded here.")
            } else {
                panel(f).children(doctor.audit_tail.iter().rev().enumerate().map(|(i, record)| {
                    let when = ["observed_at", "at", "ts", "time"]
                        .iter()
                        .find_map(|key| record[*key].as_str())
                        .and_then(supadog_core::util::parse_iso_age_seconds)
                        .map(|age| format!("{} ago", model::age_label(age)));
                    let (what, why, by) = model::describe_audit(record);
                    row(f, i)
                        .child(two_lines(f, what, why))
                        .child(chip(f, by, None))
                        .child(
                            small(f, when.unwrap_or_default())
                                .flex_none()
                                .w(px(72.))
                                .text_right(),
                        )
                }))
            }),
        )
        .when(!doctor.log_tail.is_empty(), |el| {
            el.child(
                section(f, "Log", "Newest first.").child(
                    v_flex()
                        .p(px(16.))
                        .gap(px(4.))
                        .rounded(px(12.))
                        .bg(f.inset)
                        .font_family(cx.theme().mono_font_family.clone())
                        .text_size(px(11.))
                        .text_color(f.secondary)
                        .children(
                            doctor
                                .log_tail
                                .iter()
                                .take(12)
                                .map(|line| div().truncate().child(line.clone())),
                        ),
                ),
            )
        })
    }
}

fn check_row(index: usize, check: Check, f: Fold, cx: &mut Context<Main>) -> AnyElement {
    let (label, color) = match check.state {
        State::Good => ("Working", f.landed),
        State::Optional => ("Optional", f.muted),
        State::Bad => ("Needs you", f.crashed),
    };
    let fix = check.fix.map(|fix| match fix {
        Fix::Command(command) => h_flex()
            .flex_none()
            .gap(px(4.))
            .items_center()
            .child(
                div()
                    .px(px(8.))
                    .py(px(3.))
                    .rounded(px(6.))
                    .bg(f.inset)
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_size(px(11.))
                    .child(command),
            )
            .child(Clipboard::new(("copy", index)).value(command))
            .into_any_element(),
        Fix::Open(label, page) => button(("fix", index), label)
            .on_click(cx.listener(move |this, _, window, cx| this.open_page(page, window, cx)))
            .into_any_element(),
    });
    row(f, index)
        .child(two_lines(f, check.name, check.detail))
        .children(fix)
        .child(
            h_flex()
                .flex_none()
                .w(px(92.))
                .justify_end()
                .child(chip(f, label, Some(color))),
        )
        .into_any_element()
}
