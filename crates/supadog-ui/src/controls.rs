//! Buttons, segmented choices, steppers, text fields and keycaps.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{Selectable, Sizable, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::{Fold, motion};

/// Height of buttons, choices and steppers, so they line up in a row.
const HEIGHT: f32 = 28.;

/// The size and press feedback every button shares. Colors come from the theme `apply` sets.
fn base(id: impl Into<ElementId>) -> Button {
    Button::new(id)
        // The icon is three quarters of this.
        .with_size(px(20.))
        .h(px(HEIGHT))
        .rounded(px(8.))
        .font_weight(FontWeight::MEDIUM)
        // A one pixel dip, since GPUI cannot scale an element.
        .active(|style| {
            if motion::reduce_motion() {
                style
            } else {
                style.top(px(1.))
            }
        })
}

/// The everyday button.
pub fn button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    base(id).px(px(12.)).label(label)
}

/// The one thing a screen wants done.
pub fn primary(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    button(id, label).primary()
}

/// A quiet action beside something else.
pub fn ghost(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    button(id, label).ghost().px(px(10.))
}

/// Ends or removes something.
pub fn danger(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    // The theme gives the danger fill a neutral color, so the border has to be asked for.
    button(id, label).danger().border_1()
}

/// Fold's disabled look, gray whatever the button was. Plain `.disabled(true)` keeps the
/// button's own colors at half strength.
pub fn unavailable(f: Fold, button: Button) -> Button {
    use gpui_kit::component::Disableable;
    button
        .disabled(true)
        .bg(f.disabled_bg)
        .border_color(f.disabled_bg)
        .text_color(f.disabled_text)
}

/// An icon on its own. `label` is its tooltip and its name for assistive technology.
pub fn icon_button(
    id: impl Into<ElementId>,
    name: IconName,
    label: impl Into<SharedString>,
) -> Button {
    let label = label.into();
    base(id)
        .ghost()
        .size(px(HEIGHT))
        .icon(name)
        .accessibility_label(label.clone())
        .tooltip(label)
}

/// Pick one of a few. `on_pick` gets the index.
pub fn segmented(
    id: &'static str,
    f: Fold,
    labels: impl IntoIterator<Item = impl Into<SharedString>>,
    active: usize,
    on_pick: impl Fn(usize, &mut Window, &mut App) + Clone + 'static,
) -> Div {
    h_flex()
        .flex_none()
        .h(px(HEIGHT))
        .p(px(2.))
        .gap(px(2.))
        .rounded(px(8.))
        .bg(f.inset)
        .children(labels.into_iter().enumerate().map(|(i, label)| {
            let on_pick = on_pick.clone();
            let chosen = i == active;
            ghost((id, i), label)
                .h(px(HEIGHT - 4.))
                .rounded(px(6.))
                .toggled(chosen)
                .selected(chosen)
                .map(|b| {
                    if chosen {
                        b.bg(if f.dark { f.hairline } else { f.elevated })
                    } else {
                        b.text_color(f.muted)
                    }
                })
                .on_click(move |_, window, cx| on_pick(i, window, cx))
        }))
}

/// A number with minus and plus. `on_step` gets -1 or 1.
pub fn stepper(
    id: &'static str,
    f: Fold,
    value: impl Into<SharedString>,
    on_step: impl Fn(i32, &mut Window, &mut App) + Clone + 'static,
) -> Div {
    let down = on_step.clone();
    let step = |i: usize, name, label: &'static str| {
        icon_button((id, i), name, label)
            .size(px(HEIGHT - 2.))
            .rounded(px(7.))
    };
    h_flex()
        .flex_none()
        .h(px(HEIGHT))
        .items_center()
        .rounded(px(8.))
        .bg(f.elevated)
        .border_1()
        .border_color(f.control_border)
        .child(step(0, IconName::Minus, "Less").on_click(move |_, window, cx| down(-1, window, cx)))
        .child(
            div()
                .min_w(px(64.))
                .px(px(4.))
                .text_center()
                .whitespace_nowrap()
                .font_features(tabular())
                .font_weight(FontWeight::MEDIUM)
                .child(value.into()),
        )
        .child(
            step(1, IconName::Plus, "More").on_click(move |_, window, cx| on_step(1, window, cx)),
        )
}

/// A text field on Fold's inset fill, as tall as a button.
pub fn field(f: Fold, state: &Entity<InputState>) -> Input {
    let input = Input::new(state)
        .with_size(px(HEIGHT))
        .text_size(px(13.))
        .rounded(px(8.))
        .bg(f.inset);
    // Input's own `h` is for text of several lines and does nothing here.
    Styled::h(input, px(HEIGHT))
}

/// A keyboard shortcut, such as "⌘R".
pub fn keycap(f: Fold, keys: impl Into<SharedString>) -> Div {
    h_flex()
        .flex_none()
        .h(px(18.))
        .min_w(px(18.))
        .px(px(5.))
        .justify_center()
        .rounded(px(5.))
        .bg(f.elevated)
        .border_1()
        .border_color(f.hairline)
        .text_size(px(11.))
        .line_height(px(16.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(f.muted)
        .child(keys.into())
}

/// Digits of equal width, so numbers line up and do not shake as they change.
pub(crate) fn tabular() -> FontFeatures {
    static TABULAR: std::sync::LazyLock<FontFeatures> =
        std::sync::LazyLock::new(|| FontFeatures(std::sync::Arc::new(vec![("tnum".into(), 1)])));
    TABULAR.clone()
}
