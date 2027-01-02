//! Settings: when to warn, what may be closed, and how the menu bar and sounds behave.

use gpui_kit::component::h_flex;
use gpui_kit::component::switch::Switch;
use gpui_kit::prelude::*;
use gpui_kit::*;
use supadog_ui::{Fold, button, page, panel, row, section, segmented, stepper, two_lines};

use super::Main;
use crate::model::{BarText, Limit, Look, Settings};

impl Main {
    pub(super) fn settings_page(&self, f: Fold, cx: &mut Context<Self>) -> impl IntoElement {
        let s = &self.settings;
        let view = cx.entity();
        let look = Look::ALL.iter().position(|l| *l == s.look).unwrap_or(0);
        let bar = BarText::ALL.iter().position(|b| *b == s.bar).unwrap_or(0);
        page("settings")
            .child(
                section(
                    f,
                    "Limits",
                    "Drag a line to move it. supadog warns at the first and cleans up safe items by itself at the second.",
                )
                .child(self.limit_picker(f, cx)),
            )
            .child(
                section(f, "Cleanup", "").child(
                    panel(f)
                        .child(self.toggle(
                            0,
                            "close-apps",
                            "Close idle apps when critical",
                            "Asks apps you have not used in a while to quit. They can still ask you to save.",
                            s.emergency_close_idle_apps,
                            |s, on| s.emergency_close_idle_apps = on,
                            f,
                            cx,
                        ))
                        .child(
                            row(f, 1)
                                .child(two_lines(
                                    f,
                                    "Frozen simulator",
                                    "Counts as frozen with this many stuck processes",
                                ))
                                .child(self.limit_stepper(
                                    "simulator",
                                    Limit::SimulatorStuck,
                                    "",
                                    f,
                                    cx,
                                )),
                        ),
                ),
            )
            .child(
                section(f, "Appearance and sound", "").child(
                    panel(f)
                        .child(
                            row(f, 0)
                                .child(two_lines(f, "Appearance", ""))
                                .child(segmented(
                                    "look",
                                    f,
                                    Look::ALL.map(Look::label),
                                    look,
                                    {
                                        let view = view.clone();
                                        move |i, window: &mut Window, cx: &mut App| {
                                            view.update(cx, |this, cx| {
                                                this.change_settings(
                                                    |s| s.look = Look::ALL[i],
                                                    cx,
                                                );
                                                let f = this.fold(window);
                                                supadog_ui::apply_fold(f, window, cx);
                                            })
                                        }
                                    },
                                )),
                        )
                        .child(
                            row(f, 1)
                                .child(two_lines(
                                    f,
                                    "Beside the menu-bar icon",
                                    "Trouble always shows, whatever you pick",
                                ))
                                .child(segmented(
                                    "bar",
                                    f,
                                    BarText::ALL.map(BarText::label),
                                    bar,
                                    move |i, _, cx| {
                                        view.update(cx, |this, cx| {
                                            this.change_settings(
                                                |s| s.bar = BarText::ALL[i],
                                                cx,
                                            )
                                        })
                                    },
                                )),
                        )
                        .child(self.toggle(
                            2,
                            "sounds",
                            "Sounds",
                            "A short tap after a cleanup, and two low ones when memory turns critical",
                            s.sounds,
                            |s, on| s.sounds = on,
                            f,
                            cx,
                        )),
                ),
            )
            .child(
                section(
                    f,
                    "Privacy",
                    "What goes into the snapshot that other machines can read.",
                )
                .child(
                    panel(f)
                        .child(self.toggle(
                            0,
                            "pids",
                            "Process IDs",
                            "Also shown under an open program here",
                            s.include_pids,
                            |s, on| s.include_pids = on,
                            f,
                            cx,
                        ))
                        .child(self.toggle(
                            1,
                            "commands",
                            "Command lines",
                            "Can contain file names and secrets passed as arguments",
                            s.include_command_lines,
                            |s, on| s.include_command_lines = on,
                            f,
                            cx,
                        )),
                ),
            )
            .child(
                section(f, "Setup", "").child(
                    panel(f).child(
                        row(f, 0)
                            .child(two_lines(
                                f,
                                "Go through setup again",
                                "Keeps your settings, keys and connections",
                            ))
                            .child(button("setup-again", "Start setup").on_click(cx.listener(
                                |this, _, _, cx| {
                                    this.change_settings(|s| s.onboarding_completed = false, cx);
                                    this.onboarding = Some(0);
                                    cx.notify();
                                },
                            ))),
                    ),
                ),
            )
            .child(
                h_flex().child(supadog_ui::small(
                    f,
                    concat!("supadog ", env!("CARGO_PKG_VERSION")),
                )),
            )
    }

    fn limit_stepper(
        &self,
        id: &'static str,
        limit: Limit,
        unit: &str,
        f: Fold,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let view = cx.entity();
        h_flex()
            .flex_none()
            .w(px(STEPPER))
            .justify_center()
            .child(stepper(
                id,
                f,
                format!("{:.0}{unit}", self.settings.value(limit)),
                move |by, _, cx| {
                    view.update(cx, |this, cx| {
                        this.change_settings(|s| s.step(limit, by > 0), cx)
                    })
                },
            ))
    }

    #[allow(clippy::too_many_arguments)]
    fn toggle(
        &self,
        index: usize,
        id: &'static str,
        name: &'static str,
        detail: &'static str,
        on: bool,
        set: fn(&mut Settings, bool),
        f: Fold,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        row(f, index).child(two_lines(f, name, detail)).child(
            Switch::new(id)
                .checked(on)
                .accessibility_label(name)
                .on_click(cx.listener(move |this, on: &bool, _, cx| {
                    let on = *on;
                    this.change_settings(|s| set(s, on), cx)
                })),
        )
    }
}

/// Width of a stepper column.
const STEPPER: f32 = 136.;
