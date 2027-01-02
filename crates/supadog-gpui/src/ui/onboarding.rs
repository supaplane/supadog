//! First run: what supadog is, when it should speak up, and which AI tools it works with. Every
//! step can be skipped, and Settings can start it again.

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;
use supadog_ui::{Fold, Mood, button, dog, ghost, page, panel, primary, reveal, row};

use super::Main;
use crate::model;

const STEPS: [(&str, &str); 4] = [
    (
        "Meet supadog",
        "It watches memory on this Mac, tells you which chat or program holds it, and cleans up what is frozen or forgotten.",
    ),
    (
        "When should it speak up?",
        "Drag a line to where this Mac gets uncomfortable. It warns at the first, and cleans up safe items by itself at the second.",
    ),
    (
        "Want a second opinion?",
        "A model you already have can suggest what to close. Nothing is sent until you ask.",
    ),
    (
        "Let your AI tools ask too",
        "With supadog connected, an agent can check memory before it starts something heavy. It can look, never close.",
    ),
];

impl Main {
    pub(super) fn setup(&self, step: usize, f: Fold, cx: &mut Context<Self>) -> impl IntoElement {
        let step = step.min(STEPS.len() - 1);
        let (title, detail) = STEPS[step];
        let last = step + 1 == STEPS.len();
        let body = match step {
            0 => self.first_look(f).into_any_element(),
            1 => self.limit_picker(f, cx).into_any_element(),
            2 => self.provider_list(&["API keys"], f, cx).into_any_element(),
            _ => self.mcp_list(f, cx).into_any_element(),
        };
        let progress = h_flex().gap(px(6.)).children((0..STEPS.len()).map(|i| {
            div()
                .h(px(4.))
                .w(px(if i == step { 24. } else { 12. }))
                .rounded_full()
                .bg(if i <= step { f.accent } else { f.hairline })
        }));
        v_flex()
            .relative()
            .size_full()
            .items_center()
            .child(self.draggable(div().id("setup-top").flex_none().h(px(52.)).w_full(), cx))
            .child(
                div().flex_1().min_h_0().w_full().child(reveal(
                    ("setup", step),
                    div().size_full().child(
                        page("setup-page").items_center().child(
                            v_flex()
                                .w_full()
                                .max_w(px(620.))
                                .gap(px(24.))
                                .when(step == 0, |el| {
                                    el.child(dog("setup-dog", f, 72., Mood::Arrive))
                                })
                                .child(
                                    v_flex()
                                        .gap(px(8.))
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
                                                .line_height(relative(1.5))
                                                .text_color(f.secondary)
                                                .child(detail),
                                        ),
                                )
                                .child(body),
                        ),
                    ),
                )),
            )
            .child(
                h_flex()
                    .flex_none()
                    .w_full()
                    // As wide as the text above it.
                    .max_w(px(620.))
                    .py(px(20.))
                    .gap(px(8.))
                    .items_center()
                    .child(progress)
                    .child(div().flex_1())
                    .when(!last, |el| {
                        el.child(
                            ghost("setup-skip", "Skip setup")
                                .on_click(cx.listener(|this, _, _, cx| this.finish_setup(cx))),
                        )
                    })
                    .when(step > 0, |el| {
                        el.child(button("setup-back", "Back").on_click(
                            cx.listener(move |this, _, _, cx| this.open_step(step - 1, cx)),
                        ))
                    })
                    .child(
                        primary("setup-next", if last { "Open supadog" } else { "Continue" })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if last {
                                    return this.finish_setup(cx);
                                }
                                this.open_step(step + 1, cx);
                            })),
                    ),
            )
            .children(self.message(f, cx))
    }

    pub(super) fn open_step(&mut self, step: usize, cx: &mut Context<Self>) {
        self.onboarding = Some(step);
        if step == 1 {
            self.suggest_limits(cx);
        }
        cx.notify();
    }

    fn finish_setup(&mut self, cx: &mut Context<Self>) {
        self.onboarding = None;
        self.change_settings(|s| s.onboarding_completed = true, cx);
    }

    /// What supadog already sees, while the first scan runs behind the welcome.
    fn first_look(&self, f: Fold) -> impl IntoElement {
        let count = |key: &str| self.sessions_doc[key].as_array().map_or(0, Vec::len);
        let free = self.status["metrics"]["memory"]["free_pct"].as_f64();
        let ready = self
            .candidates
            .as_ref()
            .map(|all| model::split_candidates(all).0);
        let lines = [
            (
                "Memory",
                free.map_or("Reading".into(), |v| format!("{v:.0}% free right now")),
            ),
            (
                "Chats",
                match count("sessions") {
                    0 => "Looking for Claude, Codex, OpenCode, T3 Code and others".into(),
                    1 => "1 found".into(),
                    n => format!("{n} found"),
                },
            ),
            (
                "Ready to clean",
                match ready.as_deref() {
                    None => "Checking".into(),
                    Some([]) => "Nothing. This Mac is tidy.".into(),
                    Some(items) => format!(
                        "{}, about {}",
                        items.len(),
                        model::size_label(items.iter().map(|c| c.rss_mb).sum())
                    ),
                },
            ),
        ];
        panel(f).children(lines.into_iter().enumerate().map(|(i, (name, detail))| {
            row(f, i)
                .child(div().flex_1().font_weight(FontWeight::MEDIUM).child(name))
                .child(div().text_color(f.secondary).child(detail))
        }))
    }
}
