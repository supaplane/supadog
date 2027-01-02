//! Panels, rows, chips, dialogs and the other things pages are made of.

use gpui_kit::accesskit::Role;
use gpui_kit::assets::IconNamed;
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::controls::tabular;
use crate::{Fold, brand, motion};

pub fn icon(name: impl IconNamed, size: f32, color: Hsla) -> Icon {
    Icon::new(name).size(px(size)).text_color(color)
}

/// Fold's status chip: the label always says what the dot means.
pub fn chip(f: Fold, label: impl Into<SharedString>, dot: Option<Hsla>) -> Div {
    h_flex()
        .flex_none()
        .items_center()
        .gap(px(6.))
        .h(px(20.))
        .px(px(8.))
        .rounded_full()
        .bg(f.elevated)
        .border_1()
        .border_color(f.hairline)
        .text_size(px(11.))
        .line_height(px(18.))
        .whitespace_nowrap()
        .text_color(f.secondary)
        .when_some(dot, |el, color| {
            el.child(div().flex_none().size(px(6.)).rounded_full().bg(color))
        })
        .child(label.into())
}

/// A card. It keeps its height in a scrolling page. Beside another one, give both `.flex_1()`.
pub fn panel(f: Fold) -> Div {
    v_flex()
        .flex_none()
        .w_full()
        .bg(f.panel)
        .border_1()
        .border_color(f.subtle_border)
        .rounded(px(12.))
        .overflow_hidden()
}

/// A titled group. The heading sits outside the panel.
pub fn section(f: Fold, title: impl Into<SharedString>, note: impl Into<SharedString>) -> Div {
    let note: SharedString = note.into();
    v_flex().w_full().gap(px(10.)).child(
        v_flex()
            .gap(px(2.))
            .child(
                div()
                    .text_size(px(14.))
                    .line_height(px(20.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(f.text)
                    .child(title.into()),
            )
            .when(!note.is_empty(), |el| el.child(small(f, note))),
    )
}

/// Secondary text that may wrap.
pub fn small(f: Fold, text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(12.))
        .line_height(px(17.))
        .text_color(f.muted)
        .child(text.into())
}

/// A row in a panel, with a hairline above every row but the first.
pub fn row(f: Fold, index: usize) -> Div {
    h_flex()
        .w_full()
        .min_h(px(44.))
        .items_center()
        .gap(px(12.))
        .px(px(16.))
        .py(px(8.))
        .when(index > 0, |el| {
            el.border_t_1().border_color(f.subtle_border)
        })
}

/// Title over a one-line detail, taking whatever width is left.
pub fn two_lines(f: Fold, title: impl Into<SharedString>, detail: impl Into<SharedString>) -> Div {
    let detail: SharedString = detail.into();
    v_flex()
        .flex_1()
        .min_w_0()
        .child(
            div()
                .truncate()
                .line_height(px(19.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(f.text)
                .child(title.into()),
        )
        .when(!detail.is_empty(), |el| {
            el.child(small(f, detail).truncate())
        })
}

/// Right-aligned number column with digits of equal width.
pub fn figure(width: f32, text: impl Into<SharedString>) -> Div {
    div()
        .flex_none()
        .w(px(width))
        .text_right()
        .whitespace_nowrap()
        .font_features(tabular())
        .font_weight(FontWeight::MEDIUM)
        .child(text.into())
}

/// Label and value pairs under an open row. Empty values are left out.
pub fn facts(f: Fold, note: impl Into<SharedString>, rows: &[(&str, String)]) -> Div {
    let note: SharedString = note.into();
    v_flex()
        .px(px(16.))
        .pb(px(12.))
        .gap(px(4.))
        .when(!note.is_empty(), |el| el.child(small(f, note).pb(px(4.))))
        .children(
            rows.iter()
                .filter(|(_, v)| !v.is_empty() && v != "—")
                .map(|(k, v)| {
                    h_flex()
                        .items_start()
                        .gap(px(8.))
                        .text_size(px(12.))
                        .line_height(px(17.))
                        .child(
                            div()
                                .flex_none()
                                .w(px(96.))
                                .text_color(f.muted)
                                .child(k.to_string()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_color(f.text)
                                .font_features(tabular())
                                .child(v.clone()),
                        )
                }),
        )
}

/// What a page says when it has nothing to list.
pub fn empty(f: Fold, title: impl Into<SharedString>, detail: impl Into<SharedString>) -> Div {
    let detail: SharedString = detail.into();
    panel(f).child(
        v_flex()
            .px(px(24.))
            .py(px(32.))
            .gap(px(4.))
            .items_center()
            .text_center()
            .child(div().pb(px(8.)).child(brand::logo(f, 28.)))
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(f.text)
                    .child(title.into()),
            )
            .when(!detail.is_empty(), |el| {
                el.child(small(f, detail).max_w(px(420.)))
            }),
    )
}

/// Scrolling page body.
pub fn page(id: &'static str) -> Stateful<Div> {
    v_flex()
        .id(id)
        .size_full()
        .overflow_y_scroll()
        .px(px(24.))
        .pb(px(32.))
        .gap(px(24.))
}

/// `--fold-shadow-floating`, for things that float over the page.
fn floating() -> Vec<BoxShadow> {
    vec![BoxShadow {
        color: hsla(0., 0., 0., 0.2),
        offset: point(px(0.), px(8.)),
        blur_radius: px(24.),
        spread_radius: px(0.),
        inset: false,
    }]
}

/// A question over the window. Put the choices in `actions`, the safe one first.
pub fn dialog(
    f: Fold,
    title: impl Into<SharedString>,
    body: impl IntoElement,
    actions: impl IntoIterator<Item = AnyElement>,
) -> Stateful<Div> {
    let title: SharedString = title.into();
    let card = v_flex()
        .w(px(460.))
        .max_w_full()
        .max_h_full()
        .p(px(20.))
        .gap(px(12.))
        .rounded(px(12.))
        .bg(f.panel)
        .border_1()
        .border_color(f.hairline)
        .text_color(f.text)
        .child(
            div()
                .flex_none()
                .text_size(px(16.))
                .line_height(px(22.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(title.clone()),
        )
        .child(
            div()
                .id("dialog-body")
                .min_h_0()
                .overflow_y_scroll()
                .child(body),
        )
        .child(
            h_flex()
                .flex_none()
                .pt(px(8.))
                .gap(px(8.))
                .justify_end()
                .children(actions),
        );
    h_flex()
        .id("dialog")
        .role(Role::Dialog)
        .aria_label(title)
        .absolute()
        .inset_0()
        .occlude()
        .items_center()
        .justify_center()
        .p(px(24.))
        .child(motion::enter(
            "dialog-dim",
            0.,
            div().absolute().inset_0().bg(f.overlay),
        ))
        .child(motion::enter("dialog-card", 10., card))
}

/// A short message at the bottom of the window. `close` dismisses it.
pub fn notice(f: Fold, text: impl Into<SharedString>, error: bool, close: impl IntoElement) -> Div {
    let text: SharedString = text.into();
    let card = h_flex()
        .id("notice")
        .role(if error { Role::Alert } else { Role::Status })
        .max_w(px(640.))
        .min_h(px(40.))
        .pl(px(14.))
        .pr(px(6.))
        .py(px(6.))
        .gap(px(10.))
        .items_center()
        .rounded(px(12.))
        .bg(f.elevated)
        .border_1()
        .border_color(f.hairline)
        .shadow(floating())
        .text_color(f.text)
        .child(div().flex_none().size(px(8.)).rounded_full().bg(if error {
            f.crashed
        } else {
            f.landed
        }))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .line_height(px(18.))
                .child(text.clone()),
        )
        .child(div().flex_none().child(close));
    h_flex()
        .absolute()
        .bottom(px(16.))
        .left_0()
        .right_0()
        .px(px(24.))
        .justify_center()
        // A new message plays the entrance again.
        .child(motion::enter(ElementId::Name(text), 8., card))
}

#[cfg(all(test, feature = "storybook"))]
mod tests {
    use super::*;
    // The one the attribute below turns into; gpui_kit has a `test` of its own.
    use core::prelude::v1::test;
    use gpui_kit::test::{TestSupportExt, TestWindowExt};

    struct Pages;

    impl Render for Pages {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let f = Fold::dark();
            let tall = |id: &'static str| {
                panel(f)
                    .id(id)
                    .test_support()
                    .child(div().h(px(200.)).flex_none())
            };
            v_flex().w(px(648.)).h(px(300.)).child(
                page("page")
                    .child(tall("first"))
                    .child(tall("second"))
                    .child(
                        h_flex()
                            .flex_none()
                            .gap(px(20.))
                            .child(
                                panel(f)
                                    .flex_1()
                                    .id("left")
                                    .test_support()
                                    .child(small(f, "Short")),
                            )
                            .child(
                                panel(f)
                                    .flex_1()
                                    .id("right")
                                    .test_support()
                                    .child(small(f, "Quite a bit longer than the other one")),
                            ),
                    ),
            )
        }
    }

    #[gpui_kit::test]
    fn panels_keep_their_height_in_a_page_and_share_a_row(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (_, cx) = cx.add_window_view(|_, _| Pages);
        cx.update(|window, cx| {
            window.render_frame(cx);
            for id in ["first", "second"] {
                // The content and a border on both sides.
                assert_eq!(window.find(id).bounds().size, size(px(600.), px(202.)));
            }
            for id in ["left", "right"] {
                assert_eq!(window.find(id).bounds().size.width, px(290.));
            }
        });
    }
}
