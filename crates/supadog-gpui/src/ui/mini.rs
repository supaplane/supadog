//! The compact view under the menu-bar item: the two graphs that matter, what holds memory, and
//! the same clean-up button as the window.

use gpui_kit::assets::IconName;
use gpui_kit::component::{Disableable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;
use supadog_core::pulse::Pulse;
use supadog_ui::{
    DotGraph, Fold, chip, core_grid, figure, icon_button, primary, row, small, wordmark,
};

use super::Main;
use super::home::program_mark;
use crate::model::{self, Page, Pending, SelectedItem, Sort, Stat};
use crate::shell::Command;
use crate::{CloseDetail, send};

pub const WIDTH: f32 = 340.;
pub const HEIGHT: f32 = 484.;

/// Columns in the popover's graphs: two minutes.
const RECENT: usize = 60;

pub struct Mini {
    main: Entity<Main>,
    focus: FocusHandle,
    _subscriptions: [Subscription; 3],
}

impl Mini {
    pub fn new(main: Entity<Main>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        main.update(cx, |main, _| main.mini_open = true);
        let closing = main.downgrade();
        Self {
            _subscriptions: [
                cx.observe(&main, |_, _, cx| cx.notify()),
                // A popover leaves as soon as the user turns to something else.
                cx.observe_window_activation(window, |_, window, _| {
                    if !window.is_window_active() {
                        window.remove_window();
                    }
                }),
                cx.on_release(move |_, cx| {
                    let _ = closing.update(cx, |main, _| {
                        main.mini_open = false;
                        main.mini_closed = Some(std::time::Instant::now());
                        if main.asked_in_mini {
                            main.pending = None;
                        }
                    });
                }),
            ],
            main,
            focus,
        }
    }
}

impl Render for Mini {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let f = self.main.read(cx).fold(window);
        let body = self.main.update(cx, |main, cx| main.mini_body(f, cx));
        v_flex()
            .relative()
            .size_full()
            .bg(f.panel)
            .border_1()
            .border_color(f.hairline)
            .rounded(px(12.))
            .overflow_hidden()
            .text_color(f.text)
            .text_size(px(13.))
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &CloseDetail, window, cx| {
                let asked = this.main.update(cx, |main, cx| {
                    let asked = main.pending.take().is_some();
                    cx.notify();
                    asked
                });
                if !asked {
                    window.remove_window();
                }
            }))
            .child(body)
    }
}

impl Main {
    fn mini_body(&self, f: Fold, cx: &mut Context<Self>) -> AnyElement {
        let level = self.status["level"].as_str().unwrap_or("");
        let latest = self
            .beats
            .back()
            .map(|b| b.pulse.clone())
            .unwrap_or_default();
        // A click opens the window on what was clicked, and the popover makes room.
        let look = |stat: Stat| {
            cx.listener(move |_, _: &ClickEvent, window, cx| {
                window.remove_window();
                send(Command::Look(stat), cx);
            })
        };
        let graph = |id: &'static str,
                     name: &'static str,
                     stat: Stat,
                     value: Option<f32>,
                     read: fn(&Pulse) -> Option<f32>| {
            v_flex()
                .id(name)
                .gap(px(4.))
                .mx(px(-8.))
                .px(px(8.))
                .py(px(6.))
                .rounded(px(8.))
                .cursor_pointer()
                .hover(|st| st.bg(f.hover))
                .on_click(look(stat))
                .child(
                    h_flex()
                        .items_center()
                        .justify_between()
                        .child(small(f, name))
                        .child(
                            figure(0., value.map_or("—".into(), |v| format!("{v:.0}%")))
                                .w_auto()
                                .text_size(px(15.))
                                .font_weight(FontWeight::SEMIBOLD),
                        ),
                )
                .child(
                    DotGraph::new(id, f, model::live(&self.beats, RECENT, read).values)
                        .bare()
                        .live(true)
                        .height(38.),
                )
        };
        let workloads = self.sessions_doc["workloads"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let top = model::programs(&workloads, "", Sort::Memory);
        let open = |page: Page| {
            cx.listener(move |_, _: &ClickEvent, window, cx| {
                window.remove_window();
                send(Command::Show(page), cx);
            })
        };
        let network = match (latest.down, latest.up) {
            (Some(down), Some(up)) => format!(
                "Down {}, up {}",
                model::rate_label(down),
                model::rate_label(up)
            ),
            _ => String::new(),
        };
        let (open_home, open_settings) = (open(Page::CleanUp), open(Page::Settings));
        let open_network = look(Stat::Network);
        v_flex()
            .size_full()
            .child(
                h_flex()
                    .flex_none()
                    .px(px(16.))
                    .h(px(48.))
                    .items_center()
                    .gap(px(8.))
                    .child(wordmark("mini-dog", f, self.mood()))
                    .child(div().flex_1())
                    .child(chip(f, model::level_word(level), Some(f.level(level)))),
            )
            .child(
                v_flex()
                    .flex_none()
                    .px(px(16.))
                    .pb(px(12.))
                    .gap(px(6.))
                    .child(graph(
                        "m-free",
                        "Free memory",
                        Stat::Memory,
                        latest.free_pct,
                        |p| p.free_pct,
                    ))
                    .child(graph("m-cpu", "CPU", Stat::Cpu, latest.cpu_pct, |p| {
                        p.cpu_pct
                    }))
                    .when(!latest.cores.is_empty(), |el| {
                        el.child(core_grid(f, &latest.cores))
                    })
                    .child(
                        small(f, network)
                            .id("mini-network")
                            .truncate()
                            .cursor_pointer()
                            .hover(|st| st.text_color(f.text))
                            .on_click(open_network),
                    ),
            )
            .child(
                v_flex()
                    .id("mini-programs")
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .py(px(4.))
                    .border_t_1()
                    .border_color(f.subtle_border)
                    .children(top.iter().take(4).enumerate().map(|(i, w)| {
                        let item = SelectedItem::program(w);
                        row(f, i)
                            .id(("mini-program", i))
                            .cursor_pointer()
                            .hover(|st| st.bg(f.hover))
                            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                window.remove_window();
                                this.wanted = Some(item.clone());
                                send(Command::Show(Page::Programs), cx);
                            }))
                            .min_h(px(36.))
                            .py(px(4.))
                            .border_t_0()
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
                                model::size_label(w["rss_mb"].as_f64().unwrap_or(0.)),
                            ))
                    }))
                    // Over the list, so it never covers the button.
                    .children(self.message(f, cx)),
            )
            .child(
                h_flex()
                    .flex_none()
                    .px(px(16.))
                    .py(px(12.))
                    .gap(px(4.))
                    .items_center()
                    .border_t_1()
                    .border_color(f.subtle_border)
                    .child(self.mini_clean(f, cx))
                    .child(
                        icon_button("mini-open", IconName::Maximize2, "Open supadog")
                            .on_click(open_home),
                    )
                    .child(
                        icon_button("mini-settings", IconName::Settings, "Settings")
                            .on_click(open_settings),
                    ),
            )
            .when_some(
                self.pending.clone().filter(|_| self.asked_in_mini),
                |el, pending| el.child(self.question(&pending, f, cx)),
            )
            .into_any_element()
    }

    fn mini_clean(&self, f: Fold, cx: &mut Context<Self>) -> impl IntoElement {
        let (ready, _) = model::split_candidates(self.candidates.as_deref().unwrap_or_default());
        let working = !self.working.is_empty();
        let freed = model::size_label(ready.iter().map(|c| c.rss_mb).sum());
        let count = ready.len();
        h_flex()
            .flex_1()
            .min_w_0()
            .when(count == 0, |el| {
                el.child(small(
                    f,
                    if self.candidates.is_some() {
                        "Nothing to clean up"
                    } else {
                        "Looking for things to clean"
                    },
                ))
            })
            .when(count > 0, |el| {
                el.child(
                    primary(
                        "mini-clean",
                        format!(
                            "Clean up {count} {}, {freed}",
                            if count == 1 { "item" } else { "items" }
                        ),
                    )
                    .loading(working)
                    .disabled(working)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.confirm(Pending::Clean(ready.clone()), cx);
                        this.asked_in_mini = true;
                    })),
                )
            })
    }
}
