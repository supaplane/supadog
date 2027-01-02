//! Graphs in the manner of btop: columns of small cells, newest on the right.

use std::ops::Range;

use gpui_kit::accesskit::Role;
use gpui_kit::component::h_flex;
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::controls::tabular;
use crate::{Fold, motion, tokens};

/// Space between cells, both ways.
pub(crate) const GAP: f32 = 1.;
/// Between the edge of the well and its cells.
pub(crate) const WELL: f32 = 6.;
const LABEL: f32 = 10.;
const LABEL_LINE: f32 = 14.;
/// The strip under the well that holds the time axis.
pub(crate) const AXIS: f32 = 20.;

/// A measured value over time. Ink for history, amber for now, red past the critical limit.
///
/// Give it as many values as you have. When more come than there is room for, each column shows
/// the worst value of its stretch of time. When fewer come, the cells grow wider.
#[derive(IntoElement)]
pub struct DotGraph {
    id: ElementId,
    f: Fold,
    /// Oldest first. `None` is a time nobody measured.
    values: Vec<Option<f32>>,
    below: Option<Vec<Option<f32>>>,
    names: Option<(SharedString, SharedString)>,
    max: f32,
    warn: Option<(f32, SharedString)>,
    critical: Option<(f32, SharedString)>,
    low_is_bad: bool,
    live: bool,
    times: Vec<SharedString>,
    format: fn(f32) -> String,
    height: f32,
    axis: bool,
    /// The space on the right when someone else writes the limits there.
    handles: Option<f32>,
    marked: Option<Range<usize>>,
    on_pick: Option<Pick>,
}

/// Gets the values of the column that was clicked.
type Pick = Box<dyn Fn(Range<usize>, &mut Window, &mut App)>;
/// The column under the pointer, and the values it stands for.
type Pointed = Option<(usize, Range<usize>)>;

impl DotGraph {
    pub fn new(id: impl Into<ElementId>, f: Fold, values: Vec<Option<f32>>) -> Self {
        Self {
            id: id.into(),
            f,
            values,
            below: None,
            names: None,
            max: 100.,
            warn: None,
            critical: None,
            low_is_bad: false,
            live: false,
            times: Vec::new(),
            format: |v| format!("{v:.0}"),
            height: 120.,
            axis: true,
            handles: None,
            marked: None,
            on_pick: None,
        }
    }

    /// The value at the top edge. The bottom is always zero.
    pub fn max(mut self, max: f32) -> Self {
        self.max = max;
        self
    }

    /// Dashed lines where supadog starts to warn and where it calls an emergency.
    pub fn limits(
        mut self,
        warn: Option<(f32, SharedString)>,
        critical: Option<(f32, SharedString)>,
    ) -> Self {
        self.warn = warn;
        self.critical = critical;
        self
    }

    /// Values under the limits are the bad ones, as with free memory.
    pub fn low_is_bad(mut self) -> Self {
        self.low_is_bad = true;
        self
    }

    /// The newest column is happening now, so it is drawn in amber.
    pub fn live(mut self, live: bool) -> Self {
        self.live = live;
        self
    }

    /// The time of each value, for the axis and the readout under the pointer.
    pub fn times(mut self, times: Vec<SharedString>) -> Self {
        self.times = times;
        self
    }

    /// How to write a value, unit included.
    pub fn format(mut self, format: fn(f32) -> String) -> Self {
        self.format = format;
        self
    }

    /// The whole height, with the time axis when there is one.
    pub fn height(mut self, height: f32) -> Self {
        self.height = height;
        self
    }

    /// A second measurement drawn downward from the middle, such as upload under download.
    /// Both halves share `max`.
    pub fn below(mut self, values: Vec<Option<f32>>) -> Self {
        self.below = Some(values);
        self
    }

    /// What the two halves are, when there is a second measurement.
    pub fn names(mut self, above: impl Into<SharedString>, below: impl Into<SharedString>) -> Self {
        self.names = Some((above.into(), below.into()));
        self
    }

    /// Clicking a column picks that moment. A click beside the columns goes on to what is behind
    /// the graph.
    pub fn on_pick(mut self, pick: impl Fn(Range<usize>, &mut Window, &mut App) + 'static) -> Self {
        self.on_pick = Some(Box::new(pick));
        self
    }

    /// Keep the column of these values marked, from the floor to the top.
    pub fn marked(mut self, values: Option<Range<usize>>) -> Self {
        self.marked = values;
        self
    }

    /// Only the cells: no axis, labels or pointer readout.
    pub fn bare(mut self) -> Self {
        self.axis = false;
        self
    }

    /// The limits are being set by hand: their lines run at the exact value, every column past one
    /// takes its color, and `width` on the right is left free for the handles.
    pub(crate) fn handles(mut self, width: f32) -> Self {
        self.handles = Some(width);
        self
    }

    /// What a screen reader says in place of the picture.
    fn spoken(&self) -> String {
        let measured = || {
            self.values
                .iter()
                .flatten()
                .copied()
                .filter(|v| v.is_finite())
        };
        let Some(newest) = measured().next_back() else {
            return "Not measured yet".into();
        };
        let (word, worst) = if self.low_is_bad {
            ("lowest", measured().fold(f32::INFINITY, f32::min))
        } else {
            ("highest", measured().fold(f32::NEG_INFINITY, f32::max))
        };
        let write = self.format;
        format!("Newest {}, {word} {}", write(newest), write(worst))
    }

    fn time(&self, sample: usize) -> SharedString {
        self.times.get(sample).cloned().unwrap_or_default()
    }

    fn past(&self, limit: &Option<(f32, SharedString)>, value: f32) -> bool {
        limit.as_ref().is_some_and(|(limit, _)| {
            if self.low_is_bad {
                value <= *limit
            } else {
                value >= *limit
            }
        })
    }
}

/// One drawn column: the samples it stands for, and the worst of them with its place.
#[derive(Clone, Debug, PartialEq)]
struct Column {
    samples: Range<usize>,
    worst: Option<(usize, f32)>,
}

/// Fit `values` into at most `room` columns. A spike keeps its height, and a column with no
/// measurement at all stays empty.
fn resample(values: &[Option<f32>], room: usize, low_is_bad: bool) -> Vec<Column> {
    let count = values.len().min(room);
    (0..count)
        .map(|c| {
            let samples = c * values.len() / count..(c + 1) * values.len() / count;
            let worst = samples
                .clone()
                .filter_map(|i| Some((i, values[i].filter(|v| v.is_finite())?)))
                .reduce(|a, b| {
                    let b_is_worse = if low_is_bad { b.1 <= a.1 } else { b.1 >= a.1 };
                    if b_is_worse { b } else { a }
                });
            Column { samples, worst }
        })
        .collect()
}

/// How many of `rows` cells a value lights. Anything above zero lights one.
fn lit(value: f32, max: f32, rows: usize) -> usize {
    if value <= 0. || max <= 0. {
        return 0;
    }
    ((value / max * rows as f32).round() as usize).clamp(1, rows)
}

/// Cell height, and the least width a column may have, for a well this tall.
fn cell_size(height: f32) -> f32 {
    match height {
        h if h < 32. => 2.,
        h if h < 56. => 3.,
        _ => 4.,
    }
}

/// The cells of a well drawn from the floor up: their height, how many rows fit, and how tall the
/// well then is, padding included.
pub(crate) fn fit(height: f32) -> (f32, usize, f32) {
    let room = height - WELL * 2.;
    let cell = cell_size(room);
    let pitch = cell + GAP;
    let rows = ((room + GAP) / pitch).floor().max(1.);
    (cell, rows as usize, rows * pitch - GAP + WELL * 2.)
}

/// Where the columns and rows of a graph fall.
#[derive(Clone, Copy)]
struct Grid {
    bounds: Bounds<Pixels>,
    columns: usize,
    rows: usize,
    cell: f32,
    /// Device pixels per pixel, so that cells land on whole ones and stay crisp.
    scale: f32,
}

impl Grid {
    fn new(bounds: Bounds<Pixels>, columns: usize, cell: f32, scale: f32) -> Self {
        let rows = ((f32::from(bounds.size.height) + GAP) / (cell + GAP)).floor() as usize;
        Self {
            bounds,
            columns,
            rows: rows.max(1),
            cell,
            scale,
        }
    }

    /// Columns that fit `width` without their cells becoming narrower than they are tall.
    fn room(width: f32, cell: f32) -> usize {
        (((width + GAP) / (cell + GAP)).floor() as usize).max(1)
    }

    fn snap(&self, v: f32) -> f32 {
        (v * self.scale).round() / self.scale
    }

    /// Left edge of a column. `columns` gives the right edge of the last one, plus a gap.
    fn left(&self, column: usize) -> f32 {
        let step = (f32::from(self.bounds.size.width) + GAP) / self.columns as f32;
        self.snap(f32::from(self.bounds.left()) + step * column as f32)
    }

    fn column_at(&self, x: Pixels) -> usize {
        let part = (x - self.bounds.left()) / self.bounds.size.width;
        ((part * self.columns as f32) as usize).min(self.columns.saturating_sub(1))
    }

    /// A cell counted from `floor`, going up or down.
    fn cell(&self, column: usize, row: usize, floor: f32, up: bool) -> Bounds<Pixels> {
        let (left, pitch) = (self.left(column), self.cell + GAP);
        let top = if up {
            floor - row as f32 * pitch - self.cell
        } else {
            floor + row as f32 * pitch
        };
        Bounds {
            origin: point(px(left), px(top)),
            size: size(px(self.left(column + 1) - GAP - left), px(self.cell)),
        }
    }

    fn paint(&self, window: &mut Window, bounds: Bounds<Pixels>, color: Hsla) {
        let radius = px(if self.cell > 2. { 1. } else { 0.5 });
        window.paint_quad(fill(bounds, color).corner_radii(radius));
    }
}

fn line(window: &Window, text: SharedString, color: Hsla, weight: FontWeight) -> ShapedLine {
    let run = TextRun {
        len: text.len(),
        font: Font {
            weight,
            features: tabular(),
            ..font(tokens::FONT)
        },
        color,
        ..Default::default()
    };
    window
        .text_system()
        .shape_line(text, px(LABEL), &[run], None)
}

fn write(line: &ShapedLine, at: Point<Pixels>, window: &mut Window, cx: &mut App) {
    // A glyph that fails to draw is not worth taking the window down for.
    let _ = line.paint(at, px(LABEL_LINE), TextAlign::Left, None, window, cx);
}

/// Text beside the well: where on it the text belongs, and what it says.
struct Label {
    y: f32,
    line: ShapedLine,
}

/// Keep labels in reading distance of their place without letting them touch. Expects them top
/// to bottom, and gives the top edge of each.
pub(crate) fn spread(places: &[f32], top: f32, bottom: f32, tall: f32) -> Vec<f32> {
    let mut tops: Vec<f32> = places.iter().map(|y| y - tall / 2.).collect();
    let mut floor = top;
    for y in &mut tops {
        *y = y.max(floor);
        floor = *y + tall;
    }
    let mut ceiling = bottom;
    for y in tops.iter_mut().rev() {
        *y = y.min(ceiling - tall);
        ceiling = *y;
    }
    tops
}

impl RenderOnce for DotGraph {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let pointed = window.use_keyed_state(
            ElementId::NamedChild(std::sync::Arc::new(self.id.clone()), "pointed".into()),
            cx,
            |_, _| Pointed::None,
        );
        let height = self.height;
        let pick = self.on_pick.take();
        let over = pointed.clone();
        div()
            .id(self.id.clone())
            .test_support()
            .role(Role::Image)
            .aria_label(self.spoken())
            .w_full()
            .h(px(height))
            .when_some(pick, |el, pick| {
                el.cursor_pointer().on_click(move |_, window, cx| {
                    if let Some((_, values)) = over.read(cx).clone() {
                        cx.stop_propagation();
                        pick(values, window, cx);
                    }
                })
            })
            .child(
                canvas(
                    |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
                    move |bounds, hitbox, window, cx| {
                        self.paint(bounds, hitbox, pointed, window, cx);
                    },
                )
                .size_full(),
            )
    }
}

impl DotGraph {
    fn paint(
        self,
        bounds: Bounds<Pixels>,
        hitbox: Hitbox,
        pointed: Entity<Pointed>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let f = self.f;
        let scale = window.scale_factor();
        let width = f32::from(bounds.size.width);

        // Text on the right: limits, the scale, and the names of the two halves.
        let muted =
            |window: &Window, text: String| line(window, text.into(), f.muted, FontWeight::NORMAL);
        let limits: Vec<(f32, Hsla, SharedString)> =
            [(&self.warn, f.live), (&self.critical, f.crashed)]
                .into_iter()
                .filter_map(|(limit, color)| {
                    let (value, name) = limit.as_ref()?;
                    let text = format!("{name} {}", (self.format)(*value));
                    Some((*value, color, text.into()))
                })
                .collect();
        let gutter = if let Some(width) = self.handles {
            width
        } else if self.axis {
            let mut texts: Vec<SharedString> = limits.iter().map(|l| l.2.clone()).collect();
            texts.push((self.format)(self.max).into());
            if let Some((above, below)) = &self.names {
                texts.extend([above.clone(), below.clone()]);
            }
            texts
                .into_iter()
                .map(|t| f32::from(line(window, t, f.muted, FontWeight::NORMAL).width()))
                .fold(0., f32::max)
                .ceil()
                + 10.
        } else {
            0.
        };
        // Inside a narrow well labels would hide the bars, so there only the lines are drawn.
        let beside = self.axis && (self.handles.is_some() || width - gutter >= 140.);
        let axis = if self.axis && !self.times.is_empty() {
            AXIS
        } else {
            0.
        };
        let mut well = Bounds {
            origin: bounds.origin,
            size: size(
                px(if beside { width - gutter } else { width }),
                bounds.size.height - px(axis),
            ),
        };
        // With a second measurement the floor is in the middle and both halves have equal rows.
        let halves = if self.below.is_some() { 2. } else { 1. };
        let middle = GAP * 2. * (halves - 1.);
        let padding = if self.axis { WELL } else { 0. };
        let half =
            |well: Bounds<Pixels>| (f32::from(well.size.height) - padding * 2. - middle) / halves;
        let cell = cell_size(half(well));
        if self.axis {
            // Whole rows only, so the cells sit evenly inside the well.
            let pitch = cell + GAP;
            let rows = ((half(well) + GAP) / pitch).floor().max(1.);
            well.size.height = px((rows * pitch - GAP) * halves + middle + padding * 2.);
            window.paint_quad(fill(well, f.inset).corner_radii(px(8.)));
        }
        let half = px(half(well));
        let inner = well.inset(px(padding));
        let room = Grid::room(f32::from(inner.size.width), cell);
        let columns = resample(&self.values, room, self.low_is_bad);
        let below = self
            .below
            .as_ref()
            .map(|values| resample(values, room, self.low_is_bad));
        let count = columns.len().max(below.as_ref().map_or(0, Vec::len));
        if count == 0 {
            return;
        }
        let grid = Grid::new(
            Bounds {
                origin: inner.origin,
                size: size(inner.size.width, half),
            },
            count,
            cell,
            scale,
        );
        let floor = grid.snap(f32::from(inner.top() + half));
        let lower = floor + GAP * 2.;

        let row_of = |value: f32| {
            let row = value / self.max.max(f32::EPSILON) * grid.rows as f32;
            row.round().clamp(0., grid.rows as f32) as usize
        };
        // A column past a high limit always crosses its line, if only by a cell.
        let crossing = match &self.critical {
            Some((limit, _)) if !self.low_is_bad && self.handles.is_none() => row_of(*limit) + 1,
            _ => 0,
        };

        let pointed_at = self
            .axis
            .then(|| pointed.read(cx).as_ref().map(|(column, _)| *column))
            .flatten()
            .filter(|column| *column < count);

        let newest = self.values.len().saturating_sub(1);
        let draw = |columns: &[Column], floor: f32, up: bool, window: &mut Window| {
            // A shorter series still ends at the newest column.
            let skip = count - columns.len();
            for (i, column) in columns.iter().enumerate() {
                let at = i + skip;
                let marked = self
                    .marked
                    .as_ref()
                    .is_some_and(|m| column.samples.start < m.end && m.start < column.samples.end);
                // Nobody measured here: leave the well bare, unless it is the one picked.
                let Some((_, value)) = column.worst else {
                    for row in (0..grid.rows).filter(|_| marked) {
                        grid.paint(window, grid.cell(at, row, floor, up), f.control_border);
                    }
                    continue;
                };
                let past = up && self.past(&self.critical, value);
                let warned = self.handles.is_some() && self.past(&self.warn, value);
                let color = if past {
                    f.crashed
                } else if warned || self.live && column.samples.contains(&newest) {
                    f.live
                } else if marked || pointed_at == Some(at) {
                    f.text
                } else {
                    f.ink
                };
                let mut on = lit(value, self.max, grid.rows);
                if past {
                    on = on.max(crossing).min(grid.rows);
                }
                for row in 0..grid.rows {
                    let bounds = grid.cell(at, row, floor, up);
                    if row < on {
                        grid.paint(window, bounds, color);
                    } else if marked {
                        grid.paint(window, bounds, f.control_border);
                    } else if self.axis {
                        grid.paint(window, bounds, f.cell);
                    } else if row == 0 {
                        // Zero is a measurement too, and needs a mark of its own.
                        grid.paint(window, bounds, f.track);
                    }
                }
            }
        };
        draw(&columns, floor, true, window);
        if let Some(below) = &below {
            draw(below, lower, false, window);
        }

        let mut labels: Vec<Label> = Vec::new();
        for (value, color, text) in &limits {
            // The line runs in the gap under the first row that counts as past it.
            let row = if self.handles.is_some() {
                value / self.max.max(f32::EPSILON) * grid.rows as f32
            } else {
                row_of(*value) as f32
            };
            let y = floor - row * (cell + GAP) + GAP / 2.;
            let y = y.clamp(f32::from(inner.top()) - 1., floor);
            if self.handles.is_some() {
                // Has to stand out from the cells it crosses, whatever their color.
                let bar = |y: f32, height: f32| Bounds {
                    origin: point(well.left(), px(grid.snap(y - height / 2.))),
                    size: size(well.size.width, px(height)),
                };
                window.paint_quad(fill(bar(y, 4.), f.inset));
                window.paint_quad(fill(bar(y, 2.), *color));
            } else {
                dashes(window, well, grid.snap(y - 0.5), *color);
            }
            labels.push(Label {
                y,
                line: line(window, text.clone(), f.secondary, FontWeight::NORMAL),
            });
        }
        if !self.axis {
            return;
        }

        if self.handles.is_some() {
            labels.clear();
        }
        labels.sort_by(|a, b| a.y.total_cmp(&b.y));
        if beside && self.handles.is_none() {
            let top = f32::from(inner.top()) + 1.;
            let scale_fits = labels.first().is_none_or(|l| l.y - top > LABEL_LINE);
            if scale_fits {
                let text = (self.format)(self.max);
                labels.insert(
                    0,
                    Label {
                        y: top,
                        line: muted(window, text),
                    },
                );
            }
            if let Some((above, below)) = &self.names {
                let middle = f32::from(half) / 2.;
                for (y, name) in [(floor - middle, above), (lower + middle, below)] {
                    labels.push(Label {
                        y,
                        line: line(window, name.clone(), f.secondary, FontWeight::MEDIUM),
                    });
                }
                labels.sort_by(|a, b| a.y.total_cmp(&b.y));
            }
            let places: Vec<f32> = labels.iter().map(|l| l.y).collect();
            let (top, bottom) = (f32::from(well.top()), f32::from(well.bottom()));
            let tops = spread(&places, top, bottom, LABEL_LINE);
            for (label, top) in labels.iter().zip(tops) {
                let at = point(well.right() + px(8.), px(top));
                write(&label.line, at, window, cx);
            }
        }

        if axis > 0. {
            self.paint_times(well, window, cx);
        }

        if let Some(at) = pointed_at {
            self.paint_readout(
                at,
                count,
                &columns,
                below.as_deref(),
                &grid,
                well,
                window,
                cx,
            );
        }

        // What each column stands for, for a click on it.
        let skip = count - columns.len();
        let values: Vec<Range<usize>> = columns.into_iter().map(|c| c.samples).collect();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble {
                return;
            }
            let over = hitbox.is_hovered(window) && well.contains(&event.position);
            let next = over
                .then(|| grid.column_at(event.position.x))
                .and_then(|at| Some((at, values.get(at.checked_sub(skip)?)?.clone())));
            // Redraw only when the pointer reaches another column.
            if *pointed.read(cx) != next {
                pointed.update(cx, |pointed, cx| {
                    *pointed = next;
                    cx.notify();
                });
            }
        });
    }

    /// Times at even steps, the first and last flush with the ends of the well.
    fn paint_times(&self, well: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let samples = self.values.len();
        let inner = well.inset(px(WELL));
        let widest = [0, samples / 2, samples.saturating_sub(1)]
            .map(|i| {
                f32::from(line(window, self.time(i), self.f.muted, FontWeight::NORMAL).width())
            })
            .into_iter()
            .fold(0., f32::max);
        for part in time_places(f32::from(inner.size.width), widest, samples) {
            let sample = (part * samples.saturating_sub(1) as f32).round() as usize;
            let text = line(window, self.time(sample), self.f.muted, FontWeight::NORMAL);
            let shift = text.width() * part;
            let x = inner.left() + inner.size.width * part - shift;
            let y = well.bottom() + px(AXIS - LABEL_LINE);
            write(&text, point(x, y), window, cx);
        }
    }

    /// The value and time of the column under the pointer, on the side away from it.
    #[allow(clippy::too_many_arguments)]
    fn paint_readout(
        &self,
        at: usize,
        count: usize,
        columns: &[Column],
        below: Option<&[Column]>,
        grid: &Grid,
        well: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let f = self.f;
        let find = |columns: &[Column]| -> Option<Column> {
            columns.get(at.checked_sub(count - columns.len())?).cloned()
        };
        let value = |column: &Option<Column>| match column.as_ref().and_then(|c| c.worst) {
            Some((_, value)) => (self.format)(value),
            None => "Not measured".into(),
        };
        let above = find(columns);
        let mut parts: Vec<(SharedString, bool)> = Vec::new();
        if let Some(below) = below {
            let (up, down) = self.names.clone().unwrap_or_default();
            for (name, column) in [(up, above.clone()), (down, find(below))] {
                if !name.is_empty() {
                    parts.push((name, false));
                }
                parts.push((value(&column).into(), true));
            }
        } else {
            parts.push((value(&above).into(), true));
        }
        // The time of the value shown, or the middle of the stretch when there is none.
        let sample = above.map(|c| match c.worst {
            Some((sample, _)) => sample,
            None => (c.samples.start + c.samples.end.saturating_sub(1)) / 2,
        });
        let time = sample.map(|s| self.time(s)).unwrap_or_default();
        if !time.is_empty() {
            parts.push((time, false));
        }

        let lines: Vec<ShapedLine> = parts
            .into_iter()
            .map(|(text, strong)| {
                let (color, weight) = if strong {
                    (f.text, FontWeight::MEDIUM)
                } else {
                    (f.muted, FontWeight::NORMAL)
                };
                line(window, text, color, weight)
            })
            .collect();
        let gap = px(6.);
        let width = lines
            .iter()
            .fold(px(12.), |sum, line| sum + line.width() + gap);
        let (left, right) = (px(grid.left(at)), px(grid.left(at + 1) - GAP));
        let x = if (left + right) / 2. < well.center().x {
            right + px(8.)
        } else {
            left - px(8.) - width
        };
        let inside = well.right() - width - px(4.);
        let x = x.min(inside).max(well.left() + px(4.));
        let bubble = Bounds {
            origin: point(x, well.top() + px(5.)),
            size: size(width - gap + px(4.), px(LABEL_LINE + 8.)),
        };
        window.paint_quad(quad(
            bubble,
            px(6.),
            f.elevated,
            px(1.),
            f.hairline,
            BorderStyle::Solid,
        ));
        let mut pen = bubble.origin + point(px(8.), px(4.));
        for line in &lines {
            write(line, pen, window, cx);
            pen.x += line.width() + gap;
        }
    }
}

/// Where times go along the axis, from 0 to 1. Without room for two there is only the newest.
fn time_places(width: f32, widest: f32, samples: usize) -> Vec<f32> {
    let steps = ((width / (widest + 56.)) as usize).min(samples.saturating_sub(1));
    match steps {
        _ if width < widest => Vec::new(),
        0 if width < widest * 2. + 12. || samples < 2 => vec![1.],
        0 => vec![0., 1.],
        _ => {
            let steps = steps.min(4);
            (0..=steps).map(|i| i as f32 / steps as f32).collect()
        }
    }
}

/// A dashed line across the well.
fn dashes(window: &mut Window, well: Bounds<Pixels>, y: f32, color: Hsla) {
    let (mut x, right) = (well.left(), well.right());
    while x < right {
        let dash = Bounds {
            origin: point(x, px(y)),
            size: size(px(4.).min(right - x), px(1.)),
        };
        window.paint_quad(fill(dash, color));
        x += px(7.);
    }
}

/// One small upright meter per processor core. Values are 0 to 100.
pub fn core_grid(f: Fold, cores: &[f32]) -> Div {
    const CELL: f32 = 3.;
    h_flex()
        .w_full()
        .gap(px(4.))
        .children(cores.iter().map(|used| {
            let used = *used;
            div().flex_1().min_w(px(3.)).h(px(27.)).child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        let grid = Grid::new(bounds, 1, CELL, window.scale_factor());
                        let on = lit(used, 100., grid.rows);
                        for row in 0..grid.rows {
                            let cell = grid.cell(0, row, f32::from(bounds.bottom()), true);
                            grid.paint(window, cell, if row < on { f.ink } else { f.track });
                        }
                    },
                )
                .size_full(),
            )
        }))
}

/// A thin horizontal meter. `fraction` is 0 to 1.
pub fn meter(f: Fold, fraction: f64, color: Hsla) -> Div {
    div()
        .h(px(6.))
        .w_full()
        .child(meter_cells(f, fraction as f32, color))
}

/// How a whole splits up: one bar, in the colors given. What the shares leave over stays empty.
pub fn shares(f: Fold, parts: &[(f64, Hsla)]) -> Div {
    let parts = parts.to_vec();
    div().w_full().h(px(19.)).child(
        canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                const CELL: f32 = 4.;
                let columns = Grid::room(f32::from(bounds.size.width), CELL);
                let grid = Grid::new(bounds, columns, CELL, window.scale_factor());
                for (column, part) in split(&parts, columns).into_iter().enumerate() {
                    let color = part.map_or(f.track, |i| parts[i].1);
                    for row in 0..grid.rows {
                        let cell = grid.cell(column, row, f32::from(bounds.bottom()), true);
                        grid.paint(window, cell, color);
                    }
                }
            },
        )
        .size_full(),
    )
}

/// The share each column belongs to. One that is not empty gets a column, however small.
fn split(parts: &[(f64, Hsla)], columns: usize) -> Vec<Option<usize>> {
    let mut out = Vec::with_capacity(columns);
    let mut sum = 0.;
    for (i, (share, _)) in parts.iter().enumerate() {
        sum += share.max(0.);
        let least = out.len() + usize::from(*share > 0.);
        let end = ((sum * columns as f64).round() as usize).max(least);
        out.resize(end.min(columns), Some(i));
    }
    out.resize(columns, None);
    out
}

/// A meter that moves to its new value. Give each one an `id` that stays with what it measures.
pub fn smooth_meter(
    id: impl Into<ElementId>,
    f: Fold,
    fraction: f64,
    color: Hsla,
) -> Stateful<Div> {
    div().id(id).h(px(6.)).w_full().child(Gliding {
        f,
        fraction: fraction as f32,
        color,
    })
}

#[derive(IntoElement)]
struct Gliding {
    f: Fold,
    fraction: f32,
    color: Hsla,
}

impl RenderOnce for Gliding {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let now = motion::glide(window, cx, self.fraction);
        meter_cells(self.f, now, self.color)
    }
}

fn meter_cells(f: Fold, fraction: f32, color: Hsla) -> impl IntoElement {
    const CELL: f32 = 4.;
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let count = Grid::room(f32::from(bounds.size.width), CELL);
            let grid = Grid {
                bounds,
                columns: count,
                rows: 1,
                cell: f32::from(bounds.size.height),
                scale: window.scale_factor(),
            };
            let on = lit(fraction, 1., count);
            for column in 0..count {
                let cell = grid.cell(column, 0, f32::from(bounds.bottom()), true);
                grid.paint(window, cell, if column < on { color } else { f.track });
            }
        },
    )
    .size_full()
}

#[cfg(test)]
mod tests {
    use super::*;
    // gpui_kit has a `test` of its own.
    use core::prelude::v1::test;

    fn worst(columns: &[Column]) -> Vec<Option<f32>> {
        columns.iter().map(|c| c.worst.map(|w| w.1)).collect()
    }

    #[test]
    fn shares_fill_the_bar_in_order() {
        let ink = Fold::dark().ink;
        let of = |parts: &[f64]| {
            let parts: Vec<_> = parts.iter().map(|share| (*share, ink)).collect();
            split(&parts, 10)
        };
        let run = |lengths: &[(Option<usize>, usize)]| -> Vec<Option<usize>> {
            lengths.iter().flat_map(|(i, n)| vec![*i; *n]).collect()
        };
        assert_eq!(
            of(&[0.5, 0.3]),
            run(&[(Some(0), 5), (Some(1), 3), (None, 2)])
        );
        assert_eq!(of(&[0.5, 0., 0.5]), run(&[(Some(0), 5), (Some(2), 5)]));
        assert_eq!(
            of(&[0.01, 0.2]),
            run(&[(Some(0), 1), (Some(1), 1), (None, 8)])
        );
        assert_eq!(of(&[0.9, 0.9]).len(), 10);
    }

    #[test]
    fn a_spike_survives_any_width() {
        let mut values = vec![Some(10.); 1440];
        values[777] = Some(97.);
        for room in [1, 7, 60, 144, 333, 1440, 5000] {
            let columns = resample(&values, room, false);
            assert_eq!(columns.len(), room.min(1440));
            let top = columns.iter().filter_map(|c| c.worst).find(|w| w.1 == 97.);
            assert_eq!(top, Some((777, 97.)), "{room} columns");
        }
    }

    #[test]
    fn a_dip_survives_when_low_is_bad() {
        let mut values = vec![Some(60.); 360];
        values[100] = Some(2.);
        let columns = resample(&values, 48, true);
        assert!(worst(&columns).contains(&Some(2.)));
        assert!(!worst(&resample(&values, 48, false)).contains(&Some(2.)));
    }

    #[test]
    fn a_gap_stays_a_gap_and_is_not_zero() {
        let mut values = vec![Some(0.); 360];
        values[120..180].fill(None);
        let columns = resample(&values, 60, false);
        for (i, column) in columns.iter().enumerate() {
            let expected = (!(20..30).contains(&i)).then_some(0.);
            assert_eq!(column.worst.map(|w| w.1), expected, "column {i}");
        }
    }

    #[test]
    fn broken_numbers_count_as_gaps() {
        let values = [Some(f32::NAN), Some(f32::INFINITY), Some(3.), None];
        assert_eq!(
            worst(&resample(&values, 4, false)),
            [None, None, Some(3.), None]
        );
        assert!(resample(&[], 40, false).is_empty());
    }

    #[test]
    fn columns_cover_every_sample_once_and_end_with_the_newest() {
        for (len, room) in [(60, 180), (360, 179), (61, 60), (1440, 100)] {
            let columns = resample(&vec![Some(1.); len], room, false);
            let mut next = 0;
            for column in &columns {
                assert_eq!(column.samples.start, next);
                assert!(!column.samples.is_empty());
                next = column.samples.end;
            }
            assert_eq!(next, len);
        }
    }

    #[test]
    fn small_values_light_a_cell_and_zero_does_not() {
        assert_eq!(lit(0., 100., 20), 0);
        assert_eq!(lit(0.2, 100., 20), 1);
        assert_eq!(lit(50., 100., 20), 10);
        assert_eq!(lit(400., 100., 20), 20);
        assert_eq!(lit(5., 0., 20), 0);
    }

    #[test]
    fn columns_fill_the_width_and_can_be_found_again() {
        for (width, count) in [(60., 20), (333., 60), (900., 60), (900., 180)] {
            let bounds = Bounds {
                origin: point(px(17.), px(0.)),
                size: size(px(width), px(80.)),
            };
            let grid = Grid::new(bounds, count, 4., 2.);
            assert_eq!(grid.left(0), 17.);
            assert_eq!(grid.left(count) - GAP, 17. + width);
            for column in 0..count {
                let cell = grid.cell(column, 0, 80., true);
                assert!(cell.size.width > px(0.));
                assert_eq!(grid.column_at(cell.center().x), column);
            }
        }
    }

    #[test]
    fn labels_never_touch() {
        for places in [vec![10., 11., 12.], vec![0., 99.], vec![97., 98., 99.]] {
            let tops = spread(&places, 0., 100., LABEL_LINE);
            assert!(tops[0] >= 0. && tops[tops.len() - 1] + LABEL_LINE <= 100.);
            assert!(tops.windows(2).all(|w| w[1] - w[0] >= LABEL_LINE));
        }
    }
    #[test]
    fn times_never_touch() {
        for width in 0..900 {
            let (width, widest) = (width as f32, 30.);
            let places = time_places(width, widest, 360);
            let lefts: Vec<f32> = places.iter().map(|p| (width - widest) * p).collect();
            assert!(lefts.iter().all(|x| *x >= 0.), "{width}");
            assert!(
                lefts.windows(2).all(|x| x[1] - x[0] >= widest + 12.),
                "{width}"
            );
        }
        assert_eq!(time_places(48., 30., 60), [1.]);
        assert_eq!(time_places(800., 30., 1), [1.]);
        assert_eq!(time_places(800., 30., 60).len(), 5);
    }
}
