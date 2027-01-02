//! A graph whose two limits are dragged into place, over what was really measured.

use std::rc::Rc;

use gpui_kit::accesskit::Role;
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::h_flex;
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::controls::tabular;
use crate::graph::{GAP, WELL, fit, spread};
use crate::{DotGraph, Fold};

/// Room on the right for the handles, with a gap before them.
const HANDLES: f32 = 124.;
const HANDLE: f32 = 24.;
/// How far from a line the pointer may be and still take hold of it.
const REACH: f32 = 7.;

/// Which of the two limits.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Line {
    Warn,
    Critical,
}

/// A limit on the move: where it is now, and whether the user has let go of it.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Moved {
    pub line: Line,
    pub value: f32,
    pub done: bool,
}

type OnMove = Rc<dyn Fn(Moved, &mut Window, &mut App)>;

/// What the pointer holds: the line, and its value and place when it was taken.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Held {
    line: Line,
    value: f32,
    from: Pixels,
    /// The scale stays put during a drag, however far the line goes.
    max: f32,
}

impl Held {
    /// The value under the pointer, for a well whose full scale is `span` tall.
    fn value_at(&self, y: Pixels, span: f32) -> f32 {
        let moved = f32::from(self.from - y) / span * self.max;
        (self.value + moved).clamp(0., self.max)
    }
}

/// Measured values with a warning and a critical line to drag. Columns past a line take its color
/// at once, so the user sees when supadog would have spoken up.
#[derive(IntoElement)]
pub struct LimitGraph {
    id: ElementId,
    f: Fold,
    values: Vec<Option<f32>>,
    times: Vec<SharedString>,
    max: f32,
    low_is_bad: bool,
    format: fn(f32) -> String,
    /// How to write a limit, which is always a whole number.
    write: fn(f32) -> String,
    warn: f32,
    critical: f32,
    height: f32,
    on_move: OnMove,
}

impl LimitGraph {
    pub fn new(
        id: impl Into<ElementId>,
        f: Fold,
        values: Vec<Option<f32>>,
        (warn, critical): (f32, f32),
        on_move: impl Fn(Moved, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            f,
            values,
            times: Vec::new(),
            max: 100.,
            low_is_bad: false,
            format: |v| format!("{v:.0}"),
            write: |v| format!("{v:.0}"),
            warn,
            critical,
            height: 200.,
            on_move: Rc::new(on_move),
        }
    }

    /// The value at the top edge. Taller spikes are cut off there.
    pub fn max(mut self, max: f32) -> Self {
        self.max = max;
        self
    }

    pub fn low_is_bad(mut self, low: bool) -> Self {
        self.low_is_bad = low;
        self
    }

    pub fn times(mut self, times: Vec<SharedString>) -> Self {
        self.times = times;
        self
    }

    pub fn format(mut self, value: fn(f32) -> String, limit: fn(f32) -> String) -> Self {
        (self.format, self.write) = (value, limit);
        self
    }

    pub fn height(mut self, height: f32) -> Self {
        self.height = height;
        self
    }
}

/// How far down a value lies, and how tall the full scale is, in a well of this many rows.
fn place(value: f32, max: f32, cell: f32, rows: usize) -> (f32, f32) {
    let span = rows as f32 * (cell + GAP);
    let y = WELL + span - GAP / 2. - value / max.max(f32::EPSILON) * span;
    (y.clamp(WELL - 1., WELL + span - GAP), span)
}

impl RenderOnce for LimitGraph {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let f = self.f;
        let id = self.id.clone();
        let named = |name: &'static str| {
            ElementId::NamedChild(std::sync::Arc::new(id.clone()), name.into())
        };
        let held = window.use_keyed_state(named("held"), cx, |_, _| None::<Held>);
        let max = held.read(cx).map_or(self.max, |h| h.max);
        let axis = if self.times.is_empty() {
            0.
        } else {
            crate::graph::AXIS
        };
        let (cell, rows, tall) = fit(self.height - axis);
        let lines = [
            (Line::Warn, self.warn, "Warn", f.live),
            (Line::Critical, self.critical, "Critical", f.crashed),
        ];
        let places = lines.map(|(_, value, ..)| place(value, max, cell, rows).0);
        let span = place(0., max, cell, rows).1;
        // `spread` wants them top to bottom.
        let upside_down = places[0] > places[1];
        let sorted = if upside_down {
            [places[1], places[0]]
        } else {
            places
        };
        let mut tops = spread(&sorted, 0., tall, HANDLE + 2.);
        if upside_down {
            tops.reverse();
        }

        let mut graph = DotGraph::new(named("graph"), f, self.values)
            .max(max)
            .times(self.times)
            .format(self.format)
            .height(self.height)
            .limits(
                Some((self.warn, "Warn".into())),
                Some((self.critical, "Critical".into())),
            )
            .handles(HANDLES);
        if self.low_is_bad {
            graph = graph.low_is_bad();
        }

        let mut out = div()
            .id(id.clone())
            .relative()
            .w_full()
            .h(px(self.height))
            .child(graph);
        for (i, (line, value, name, color)) in lines.into_iter().enumerate() {
            let take = {
                let held = held.clone();
                move |event: &MouseDownEvent, _: &mut Window, cx: &mut App| {
                    held.update(cx, |held, cx| {
                        *held = Some(Held {
                            line,
                            value,
                            from: event.position.y,
                            max,
                        });
                        cx.notify();
                    });
                }
            };
            let focus = window
                .use_keyed_state(named(name), cx, |_, cx| cx.focus_handle().tab_stop(true))
                .read(cx)
                .clone();
            let on_move = self.on_move.clone();
            let text = (self.write)(value);
            let taken = held.read(cx).is_some_and(|h| h.line == line);
            // The line itself can be taken anywhere along the graph.
            out = out
                .child(
                    div()
                        .id(named(if i == 0 { "warn-line" } else { "critical-line" }))
                        .absolute()
                        .left_0()
                        .right(px(HANDLES))
                        .top(px(places[i] - REACH))
                        .h(px(REACH * 2.))
                        .cursor_ns_resize()
                        .on_mouse_down(MouseButton::Left, take.clone()),
                )
                .child(
                    h_flex()
                        .id(if i == 0 { "warn" } else { "critical" })
                        .test_support()
                        .role(Role::Slider)
                        .aria_label(SharedString::from(format!("{name} {text}")))
                        .aria_numeric_value(value as f64)
                        .aria_min_numeric_value(0.)
                        .aria_max_numeric_value(max as f64)
                        .aria_numeric_value_step(1.)
                        .track_focus(&focus)
                        .absolute()
                        .right_0()
                        .w(px(HANDLES - 8.))
                        .h(px(HANDLE))
                        .top(px(tops[i]))
                        .px(px(8.))
                        .gap(px(6.))
                        .items_center()
                        .rounded(px(8.))
                        .bg(if taken { f.selected } else { f.elevated })
                        .border_1()
                        .border_color(if taken { color } else { f.control_border })
                        .hover(|st| st.border_color(color))
                        .focus_visible(|st| st.border_color(f.focus))
                        .cursor_ns_resize()
                        .on_mouse_down(MouseButton::Left, take)
                        .on_key_down(move |event, window, cx| {
                            let by = match event.keystroke.key.as_str() {
                                "up" | "right" => 1.,
                                "down" | "left" => -1.,
                                "pageup" => 5.,
                                "pagedown" => -5.,
                                _ => return,
                            };
                            cx.stop_propagation();
                            let moved = Moved {
                                line,
                                value: value + by,
                                done: true,
                            };
                            on_move(moved, window, cx);
                        })
                        .child(div().flex_none().size(px(6.)).rounded_full().bg(color))
                        .child(
                            div()
                                .flex_1()
                                .text_size(px(12.))
                                .text_color(f.secondary)
                                .child(name),
                        )
                        .child(
                            div()
                                .text_size(px(12.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .font_features(tabular())
                                .whitespace_nowrap()
                                .child(text),
                        ),
                );
        }

        // Follows the pointer wherever it goes while it holds a line.
        let on_move = self.on_move;
        out.child(
            canvas(
                |_, _, _| {},
                move |_, _, window, cx| {
                    let Some(now) = *held.read(cx) else {
                        return;
                    };
                    window.set_window_cursor_style(CursorStyle::ResizeUpDown);
                    let tell = move |y: Pixels, done: bool, window: &mut Window, cx: &mut App| {
                        let moved = Moved {
                            line: now.line,
                            value: now.value_at(y, span),
                            done,
                        };
                        on_move(moved, window, cx);
                    };
                    let release = {
                        let (held, tell) = (held.clone(), tell.clone());
                        move |y: Pixels, window: &mut Window, cx: &mut App| {
                            if held.read(cx).is_none() {
                                return;
                            }
                            held.update(cx, |held, cx| {
                                *held = None;
                                cx.notify();
                            });
                            tell(y, true, window, cx);
                        }
                    };
                    window.on_mouse_event({
                        let release = release.clone();
                        move |event: &MouseMoveEvent, phase, window, cx| {
                            if phase != DispatchPhase::Capture {
                                return;
                            }
                            // The button may have come up outside the window.
                            if event.pressed_button == Some(MouseButton::Left) {
                                tell(event.position.y, false, window, cx);
                            } else {
                                release(event.position.y, window, cx);
                            }
                        }
                    });
                    window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                        if phase == DispatchPhase::Capture {
                            release(event.position.y, window, cx);
                        }
                    });
                },
            )
            .absolute()
            .size_full(),
        )
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::px;

    use super::{HANDLE, Held, Line, fit, place, spread};

    #[test]
    fn a_dragged_line_lands_where_the_pointer_is() {
        let (cell, rows, _) = fit(180.);
        let (from, span) = place(18., 100., cell, rows);
        let held = Held {
            line: Line::Warn,
            value: 18.,
            from: px(from),
            max: 100.,
        };
        assert_eq!(held.value_at(px(from), span), 18.);
        let (to, _) = place(42., 100., cell, rows);
        assert!((held.value_at(px(to), span) - 42.).abs() < 0.01);
        // Past the ends it stops, and never gives a value off the scale.
        assert_eq!(held.value_at(px(-900.), span), 100.);
        assert_eq!(held.value_at(px(900.), span), 0.);
    }

    #[test]
    fn handles_never_cover_each_other() {
        let (cell, rows, tall) = fit(180.);
        for pair in [(18., 17.), (2., 1.), (99., 100.), (50., 50.)] {
            let mut places = [pair.0, pair.1].map(|v| place(v, 100., cell, rows).0);
            places.sort_by(f32::total_cmp);
            let tops = spread(&places, 0., tall, HANDLE + 2.);
            assert!(tops[1] - tops[0] >= HANDLE, "{pair:?} {tops:?}");
            assert!(tops[0] >= 0. && tops[1] + HANDLE <= tall);
        }
    }
}
