//! The window around the pages: sidebar, header, and the question asked before anything ends.

use gpui_kit::assets::IconName;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;
use serde_json::Value;
use supadog_ui::{
    Fold, button, danger, dialog, field, icon, icon_button, notice, primary, reveal, segmented,
    small, unavailable, wordmark,
};

use super::Main;
use crate::model::{self, Page, Pending, Range, Sort};
use crate::{
    CleanUpNow, CloseDetail, CloseWindow, Minimize, OpenPage, Refresh, Tray, data, platform,
};

const SIDEBAR: f32 = 232.;
const HEADER: f32 = 52.;
/// Room for the close, minimize and zoom buttons.
const LIGHTS: f32 = 92.;

fn page_icon(page: Page) -> IconName {
    match page {
        Page::CleanUp => IconName::BrushCleaning,
        Page::Chats => IconName::MessagesSquare,
        Page::Programs => IconName::AppWindow,
        Page::Services => IconName::Container,
        Page::Disk => IconName::HardDrive,
        Page::Activity => IconName::Activity,
        Page::Machines => IconName::Laptop,
        Page::Ai => IconName::Bot,
        Page::Doctor => IconName::Stethoscope,
        Page::Settings => IconName::Settings,
    }
}

impl Main {
    /// Let the user move the window by its empty top areas.
    pub(super) fn draggable(&self, el: Stateful<Div>, cx: &mut Context<Self>) -> Stateful<Div> {
        el.on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _, window, _| this.dragging = !window.default_prevented()),
        )
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(|this, _, _, _| this.dragging = false),
        )
        .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, _| {
            if std::mem::take(&mut this.dragging) && event.pressed_button == Some(MouseButton::Left)
            {
                window.start_window_move();
            }
        }))
        .on_click(|event, window, _| {
            if event.click_count() == 2 {
                window.titlebar_double_click();
            }
        })
    }

    /// How many things each page has to show. Zero shows nothing.
    fn count_for(&self, page: Page) -> usize {
        let len = |v: &Value| v.as_array().map_or(0, Vec::len);
        match page {
            Page::CleanUp => {
                model::split_candidates(self.candidates.as_deref().unwrap_or_default())
                    .0
                    .len()
            }
            Page::Chats => len(&self.sessions_doc["sessions"]),
            Page::Services if !self.is_remote() => self.runtime.as_ref().map_or(0, |r| {
                let running = r.containers.iter().filter(|c| c.state == "running");
                running.count() + r.services.len()
            }),
            _ => 0,
        }
    }

    fn nav_item(&self, page: Page, f: Fold, cx: &mut Context<Self>) -> impl IntoElement {
        let active = self.page == page;
        let count = self.count_for(page);
        h_flex()
            .id(("nav", page.digit()))
            .relative()
            .w_full()
            .h(px(34.))
            .pl(px(12.))
            .pr(px(8.))
            .gap(px(10.))
            .items_center()
            .rounded(px(8.))
            .cursor_default()
            .text_color(if active { f.text } else { f.secondary })
            .map(|el| {
                if active {
                    el.bg(f.selected).font_weight(FontWeight::MEDIUM)
                } else {
                    el.hover(|s| s.bg(f.hover))
                }
            })
            .on_click(cx.listener(move |this, _, window, cx| this.open_page(page, window, cx)))
            .when(active, |el| {
                el.child(
                    div()
                        .absolute()
                        .left_0()
                        .top(px(9.))
                        .bottom(px(9.))
                        .w(px(2.))
                        .rounded_full()
                        .bg(f.accent),
                )
            })
            .child(icon(
                page_icon(page),
                16.,
                if active { f.text } else { f.muted },
            ))
            .child(div().flex_1().min_w_0().truncate().child(page.label()))
            .when(count > 0, |el| {
                let ready = page == Page::CleanUp;
                el.child(
                    div()
                        .flex_none()
                        .text_size(px(11.))
                        .text_color(if ready { f.accent } else { f.muted })
                        .when(ready, |el| el.font_weight(FontWeight::SEMIBOLD))
                        .child(count.to_string()),
                )
            })
    }

    fn sidebar(&self, f: Fold, cx: &mut Context<Self>) -> impl IntoElement {
        let level = self.status["level"].as_str().unwrap_or("").to_string();
        let host = self
            .selected_remote
            .clone()
            .unwrap_or_else(|| "This Mac".into());
        let health = match self.stale() {
            Some(age) if !level.is_empty() => format!("{}, {age}", model::level_word(&level)),
            _ => model::level_word(&level).to_string(),
        };
        let mut nav = v_flex().px(px(8.)).pt(px(8.)).gap(px(2.));
        for page in Page::ALL {
            // What is running, then where to look closer, then supadog itself.
            if matches!(page, Page::Activity | Page::Doctor) {
                nav = nav.child(div().h(px(14.)));
            }
            nav = nav.child(self.nav_item(page, f, cx));
        }
        v_flex()
            .flex_none()
            .w(px(SIDEBAR))
            .h_full()
            .bg(f.panel)
            .border_r_1()
            .border_color(f.subtle_border)
            .child(
                self.draggable(
                    h_flex()
                        .id("sidebar-top")
                        .flex_none()
                        .h(px(HEADER))
                        .w_full()
                        .pl(px(LIGHTS))
                        .items_center(),
                    cx,
                )
                .child(wordmark("sidebar-dog", f, self.mood())),
            )
            .child(nav)
            .child(div().flex_1())
            .child(
                h_flex()
                    .px(px(16.))
                    .py(px(12.))
                    .gap(px(10.))
                    .items_center()
                    .border_t_1()
                    .border_color(f.subtle_border)
                    .child(
                        div()
                            .flex_none()
                            .size(px(8.))
                            .rounded_full()
                            .bg(f.level(&level)),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().font_weight(FontWeight::MEDIUM).child(host))
                            .child(small(f, health).truncate()),
                    ),
            )
    }

    fn header(&self, f: Fold, cx: &mut Context<Self>) -> impl IntoElement {
        let title = match (self.page, &self.selected_remote) {
            _ if self.stat.is_some() => self.stat.map_or("", |(stat, _)| stat.label()).into(),
            (Page::CleanUp, Some(name)) => name.clone(),
            (Page::CleanUp, None) => "This Mac".into(),
            (page, _) => page.label().into(),
        };
        let view = cx.entity();
        self.draggable(
            h_flex()
                .id("header")
                .flex_none()
                .h(px(HEADER))
                .w_full()
                .px(px(24.))
                .gap(px(12.))
                .items_center(),
            cx,
        )
        .when_some(self.stat, |el, (_, from)| {
            el.child(
                icon_button(
                    "stat-back",
                    IconName::ArrowLeft,
                    format!("Back to {} (Esc)", from.label()),
                )
                .ml(px(-8.))
                .on_click(cx.listener(|this, _, _, cx| {
                    // Straight back, whatever row is open.
                    this.selected = None;
                    this.step_back(cx);
                })),
            )
        })
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(15.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(title),
        )
        .when_some(self.selected_remote.as_ref(), |el, name| {
            el.child(small(f, format!("Viewing {name}. Read only.")))
                .child(
                    button("back-to-mac", "Back to this Mac")
                        .on_click(cx.listener(|this, _, _, cx| this.select_remote(None, cx))),
                )
        })
        .when(self.page == Page::Programs, |el| {
            let sorts = [Sort::Memory, Sort::Cpu];
            let active = sorts.iter().position(|s| *s == self.sort).unwrap_or(0);
            let view = view.clone();
            el.child(
                div()
                    .w(px(200.))
                    .child(field(f, &self.search).cleanable(true)),
            )
            .child(segmented(
                "sort",
                f,
                ["Memory", "CPU"],
                active,
                move |i, _, cx| {
                    view.update(cx, |this, cx| {
                        this.sort = sorts[i];
                        cx.notify();
                    })
                },
            ))
        })
        .when(self.shows_range(), |el| {
            let choices = Range::choices(self.counts_tokens());
            let range = self.range.offered(self.counts_tokens());
            let active = choices.iter().position(|r| *r == range).unwrap_or(0);
            el.child(segmented(
                "range",
                f,
                choices.map(Range::label),
                active,
                move |i, _, cx| {
                    view.update(cx, |this, cx| {
                        this.range = choices[i];
                        this.look_at(None, cx);
                    })
                },
            ))
        })
        .child(
            icon_button("refresh", IconName::RefreshCw, "Check again (⌘R)")
                .loading(self.refreshing || self.page == Page::Disk && self.disk.scanning)
                .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
        )
    }

    /// What is about to happen, item by item, with the safe choice first.
    pub(super) fn question(
        &self,
        pending: &Pending,
        f: Fold,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let saved_only =
            matches!(pending, Pending::Clean(_)) && !self.can_act() || data::snapshot_only();
        let starts = matches!(
            pending,
            Pending::Docker {
                action: "start",
                ..
            }
        );
        let body = v_flex()
            .gap(px(12.))
            .child(
                v_flex()
                    .id("dialog-lines")
                    .max_h(px(200.))
                    .overflow_y_scroll()
                    .gap(px(4.))
                    .text_color(f.secondary)
                    .children(pending.lines().into_iter().map(|line| div().child(line))),
            )
            .when_some(pending.safety_note(), |el, note| el.child(small(f, note)))
            .when(saved_only, |el| {
                el.child(
                    small(f, "This is a saved snapshot, so nothing can be changed.")
                        .text_color(f.secondary),
                )
            });
        let go = if starts {
            primary("dialog-go", pending.verb())
        } else {
            danger("dialog-go", pending.verb())
        };
        dialog(
            f,
            pending.title(),
            body,
            [
                button("dialog-cancel", "Cancel")
                    .on_click(cx.listener(|this, _, _, cx| this.step_back(cx)))
                    .into_any_element(),
                if saved_only {
                    unavailable(f, go)
                } else {
                    go.on_click(cx.listener(|this, _, _, cx| this.run_pending(cx)))
                }
                .into_any_element(),
            ],
        )
    }

    pub(super) fn message(&self, f: Fold, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let shown = self.notice.as_ref()?;
        let close = icon_button("notice-close", IconName::X, "Dismiss").on_click(cx.listener(
            |this, _, _, cx| {
                this.notice = None;
                cx.notify();
            },
        ));
        Some(notice(f, shown.text.clone(), shown.error, close))
    }
}

impl Render for Main {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Being drawn in an active window means the user can see it again.
        if self.hidden && window.is_window_active() {
            self.hidden = false;
        }
        let f = self.fold(window);
        let body = match self.onboarding {
            Some(step) => self.setup(step, f, cx).into_any_element(),
            None => {
                let page = match self.page {
                    Page::CleanUp => self.clean_up_page(f, cx).into_any_element(),
                    Page::Chats => self.chats_page(f, cx).into_any_element(),
                    Page::Programs => self.programs_page(f, cx).into_any_element(),
                    Page::Services => self.services_page(f, cx).into_any_element(),
                    Page::Disk => self.disk_page(f, cx).into_any_element(),
                    Page::Activity => match self.stat {
                        Some((stat, _)) => self.stat_page(stat, f, cx).into_any_element(),
                        None => self.activity_page(f, cx).into_any_element(),
                    },
                    Page::Machines => self.machines_page(f, cx).into_any_element(),
                    Page::Ai => self.ai_page(f, cx).into_any_element(),
                    Page::Doctor => self.doctor_page(f, cx).into_any_element(),
                    Page::Settings => self.settings_page(f, cx).into_any_element(),
                };
                h_flex()
                    .size_full()
                    .items_start()
                    .child(self.sidebar(f, cx))
                    .child(
                        v_flex()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .child(self.header(f, cx))
                            .child(div().flex_1().min_h_0().child(reveal(
                                (
                                    "page",
                                    self.page.digit()
                                        + self.stat.map_or(0, |(s, _)| 100 + s as usize),
                                ),
                                div().size_full().child(page),
                            )))
                            .children(self.message(f, cx)),
                    )
                    .into_any_element()
            }
        };
        div()
            .relative()
            .size_full()
            .bg(f.app)
            .text_color(f.text)
            .text_size(px(13.))
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &Refresh, _, cx| this.refresh(cx)))
            .on_action(cx.listener(|this, open: &OpenPage, window, cx| {
                if let Some(page) = Page::ALL.get(open.0) {
                    this.open_page(*page, window, cx);
                }
            }))
            .on_action(
                cx.listener(|this, _: &CleanUpNow, window, cx| {
                    this.confirm_clean_ready(window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &CloseDetail, _, cx| this.step_back(cx)))
            .on_action(cx.listener(|this, _: &CloseWindow, window, cx| {
                if cx.global::<Tray>().0.is_visible() {
                    this.hidden = true;
                    platform::hide_window(window);
                } else {
                    window.remove_window();
                }
            }))
            .on_action(|_: &Minimize, window, _| window.minimize_window())
            .child(body)
            .when_some(
                self.pending.clone().filter(|_| !self.asked_in_mini),
                |el, pending| el.child(self.question(&pending, f, cx)),
            )
    }
}
