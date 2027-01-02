//! The browser window: stories on the left, one of them on the right.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::InputState;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;
use supadog_ui::*;

use crate::{foundations, graphs, parts};

/// Width of a story's content.
pub const MEASURE: f32 = 880.;

pub type Draw = fn(&mut Book, Fold, &mut Window, &mut Context<Book>) -> AnyElement;

/// Something to do to a story before its picture is taken.
pub type Pose = fn(&mut Window, &mut App);

pub struct Story {
    pub group: &'static str,
    pub name: &'static str,
    pub draw: Draw,
    pub poses: &'static [(&'static str, Pose)],
}

const fn story(group: &'static str, name: &'static str, draw: Draw) -> Story {
    Story {
        group,
        name,
        draw,
        poses: &[],
    }
}

pub const STORIES: &[Story] = &[
    story("Foundations", "Color", foundations::color),
    story("Foundations", "Type", foundations::typography),
    story("Foundations", "Spacing", foundations::spacing),
    story("Foundations", "Logo", foundations::logos),
    story("Foundations", "Logo in motion", foundations::logo_motion),
    story("Foundations", "Marks", foundations::marks),
    Story {
        poses: parts::BUTTON_POSES,
        ..story("Controls", "Buttons", parts::buttons)
    },
    story("Controls", "Choices", parts::choices),
    Story {
        poses: parts::FIELD_POSES,
        ..story("Controls", "Fields", parts::fields)
    },
    story("Surfaces", "Chips", parts::chips),
    story("Surfaces", "Rows", parts::rows),
    story("Surfaces", "Empty state", parts::empty_state),
    story("Surfaces", "Dialog", parts::dialogs),
    story("Surfaces", "Notice", parts::notices),
    Story {
        poses: graphs::HISTORY_POSES,
        ..story("Graphs", "History", graphs::history)
    },
    Story {
        poses: graphs::NETWORK_POSES,
        ..story("Graphs", "Two directions", graphs::network)
    },
    Story {
        poses: graphs::LIMIT_POSES,
        ..story("Graphs", "Limits to drag", graphs::limits_to_drag)
    },
    story("Graphs", "Widths", graphs::widths),
    story("Graphs", "Small", graphs::small_graphs),
    story("Graphs", "Meters", graphs::meters),
    story("Motion", "Entrance", parts::entrance),
    story("Motion", "Meters in motion", graphs::moving),
];

pub struct Book {
    pub dark: bool,
    pub story: usize,
    /// Only the story, without the browser around it, for pictures.
    pub alone: Option<Rc<Cell<Bounds<Pixels>>>>,
    pub choice: usize,
    pub count: i32,
    pub limits: (f32, f32),
    pub on: bool,
    pub level: f64,
    pub played: usize,
    pub empty_field: Entity<InputState>,
    pub disabled_field: Entity<InputState>,
    pub filled_field: Entity<InputState>,
}

impl Book {
    pub fn new(dark: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // One each, since a field keeps its disabled state in here.
        let [empty_field, disabled_field] = [(); 2].map(|_| {
            cx.new(|cx| InputState::new(window, cx).placeholder("Search sessions and services"))
        });
        let filled_field = cx.new(|cx| {
            let mut state = InputState::new(window, cx);
            state.set_value("claude --resume", window, cx);
            state
        });
        let book = Self {
            dark,
            story: 0,
            alone: None,
            choice: 1,
            count: 8,
            limits: (30., 15.),
            on: true,
            level: 0.42,
            played: 0,
            empty_field,
            disabled_field,
            filled_field,
        };
        apply_fold(book.fold(), window, cx);
        book
    }

    pub fn fold(&self) -> Fold {
        if self.dark {
            Fold::dark()
        } else {
            Fold::light()
        }
    }

    fn sidebar(&self, f: Fold, cx: &mut Context<Self>) -> impl IntoElement {
        let mut list = v_flex().gap(px(1.));
        let mut group = "";
        for (i, story) in STORIES.iter().enumerate() {
            if story.group != group {
                group = story.group;
                list = list.child(small(f, group).px(px(10.)).pt(px(16.)).pb(px(4.)));
            }
            let chosen = i == self.story;
            list = list.child(
                Button::new(("story", i))
                    .ghost()
                    .w_full()
                    .h(px(28.))
                    .px(px(10.))
                    .rounded(px(8.))
                    // A button centers its label, so the name goes in as a full-width child.
                    .child(
                        div()
                            .flex_1()
                            .text_left()
                            .text_size(px(13.))
                            .child(story.name),
                    )
                    .font_weight(if chosen {
                        FontWeight::MEDIUM
                    } else {
                        FontWeight::NORMAL
                    })
                    .when(chosen, |b| b.bg(f.selected))
                    .on_click(cx.listener(move |book, _, _, cx| {
                        book.story = i;
                        cx.notify();
                    })),
            );
        }
        v_flex()
            .id("sidebar")
            .flex_none()
            .w(px(208.))
            .h_full()
            .overflow_y_scroll()
            .p(px(12.))
            .bg(f.panel)
            .border_r_1()
            .border_color(f.hairline)
            .child(
                div()
                    .px(px(10.))
                    .pt(px(4.))
                    .child(wordmark("book-mark", f, Mood::Still)),
            )
            .child(list)
    }

    fn switches(&self, f: Fold, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        h_flex()
            .flex_none()
            .h(px(52.))
            .px(px(24.))
            .gap(px(16.))
            .justify_end()
            .border_b_1()
            .border_color(f.subtle_border)
            .child(segmented(
                "theme",
                f,
                ["Light", "Dark"],
                usize::from(self.dark),
                move |i, window, cx| {
                    view.update(cx, |book, cx| {
                        book.dark = i == 1;
                        apply_fold(book.fold(), window, cx);
                        cx.notify();
                    });
                },
            ))
            .child(
                Switch::new("reduced")
                    .small()
                    .label("Reduce motion")
                    .checked(reduce_motion())
                    .on_change(cx.listener(|_, on: &bool, _, cx| {
                        set_reduce_motion(*on);
                        cx.set_reduce_motion(*on);
                        cx.notify();
                    })),
            )
    }
}

impl Render for Book {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let f = self.fold();
        let story = &STORIES[self.story];
        let content = (story.draw)(self, f, window, cx);
        let content =
            v_flex()
                .w(px(MEASURE))
                .gap(px(20.))
                .child(
                    div()
                        .text_size(px(20.))
                        .line_height(px(28.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(story.name),
                )
                .child(div().relative().child(content).when_some(
                    self.alone.clone(),
                    |el, seen| {
                        el.child(
                            canvas(move |bounds, _, _| seen.set(bounds), |_, _, _, _| {})
                                .absolute()
                                .inset_0(),
                        )
                    },
                ));
        let root = h_flex()
            .size_full()
            .items_start()
            .bg(f.app)
            .text_color(f.text)
            .font_family(FONT)
            .text_size(px(13.))
            .line_height(px(19.));
        if self.alone.is_some() {
            return root.child(content.p(px(24.)).w(px(MEASURE + 48.)));
        }
        root.child(self.sidebar(f, cx)).child(
            v_flex()
                .flex_1()
                .min_w_0()
                .h_full()
                .child(self.switches(f, cx))
                .child(
                    div()
                        .id(("scroll", self.story))
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .p(px(24.))
                        .child(content),
                ),
        )
    }
}

/// A heading over a group of examples.
pub fn group(f: Fold, title: &'static str) -> Div {
    v_flex()
        .gap(px(10.))
        .child(small(f, title).font_weight(FontWeight::MEDIUM))
}

/// Examples side by side, each with its name under it.
pub fn named(f: Fold, name: impl Into<SharedString>, example: impl IntoElement) -> Div {
    v_flex()
        .flex_none()
        .items_center()
        .gap(px(6.))
        .child(example)
        .child(small(f, name).text_size(px(11.)))
}
