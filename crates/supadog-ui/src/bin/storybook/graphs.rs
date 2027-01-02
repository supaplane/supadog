//! Dot graphs and meters, with made-up measurements.

use std::f32::consts::TAU;

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;
use supadog_ui::*;

use crate::book::{Book, Pose, group, named};
use crate::shots;

pub const HISTORY_POSES: &[(&str, Pose)] = &[
    ("pointer", |window, cx| {
        shots::point_at(0.42, 90., window, cx)
    }),
    ("pointer-gap", |window, cx| {
        shots::point_at(0.29, 90., window, cx)
    }),
];
pub const NETWORK_POSES: &[(&str, Pose)] = &[("pointer", |window, cx| {
    shots::point_at(0.7, 70., window, cx)
})];

pub const LIMIT_POSES: &[(&str, Pose)] = &[("dragging", |window, cx| {
    shots::lift("warn", 44., window, cx)
})];

/// A repeatable wander between 0 and 1.
fn wave(i: usize, count: usize, seed: f32) -> f32 {
    let t = i as f32 / count as f32;
    let v = 0.5
        + 0.22 * (t * TAU * 2.3 + seed).sin()
        + 0.13 * (t * TAU * 7.1 + seed * 2.).sin()
        + 0.08 * (t * TAU * 23. + seed * 5.).sin()
        + 0.05 * (t * TAU * 61. + seed * 9.).sin();
    v.clamp(0., 1.)
}

/// Memory in percent, with a gap while the Mac slept and one bad quarter of an hour.
fn memory(count: usize) -> Vec<Option<f32>> {
    (0..count)
        .map(|i| {
            let t = i as f32 / count as f32;
            if (0.27..0.34).contains(&t) {
                return None;
            }
            let bad = 42. * (-((t - 0.71) / 0.02).powi(2)).exp();
            Some((38. + 42. * wave(i, count, 1.) + bad).min(99.))
        })
        .collect()
}

/// Clock times ending at 14:05.
fn clock(count: usize, minutes: f32) -> Vec<SharedString> {
    (0..count)
        .map(|i| {
            let back = minutes * (1. - i as f32 / (count.max(2) - 1) as f32);
            // Halves go down, so the middle of an hour reads 13:35 and not 13:36.
            let at = (14. * 60. + 5. - back - 0.51).ceil().rem_euclid(24. * 60.) as u32;
            format!("{:02}:{:02}", at / 60, at % 60).into()
        })
        .collect()
}

fn percent(v: f32) -> String {
    format!("{v:.0}%")
}

fn gigabytes(v: f32) -> String {
    format!("{v:.1} GB")
}

fn speed(v: f32) -> String {
    format!("{v:.1} MB/s")
}

fn limits(warn: f32, critical: f32) -> [Option<(f32, SharedString)>; 2] {
    [
        Some((warn, "Warning".into())),
        Some((critical, "Emergency".into())),
    ]
}

fn card(f: Fold, graph: DotGraph) -> Div {
    panel(f).p(px(14.)).child(graph)
}

pub fn history(_: &mut Book, f: Fold, _: &mut Window, _: &mut Context<Book>) -> AnyElement {
    let [warn, critical] = limits(75., 90.);
    let free =
        |i| Some(3. + 13. * wave(i, 360, 4.) - if (230..236).contains(&i) { 8. } else { 0. });
    let [low_warn, low_critical] = limits(4., 2.);
    v_flex()
        .gap(px(20.))
        .child(
            section(
                f,
                "Memory in use",
                "A full day, one value a minute. Nobody measured while the Mac slept.",
            )
            .child(card(
                f,
                DotGraph::new("memory", f, memory(1440))
                    .limits(warn.clone(), critical.clone())
                    .times(clock(1440, 1440.))
                    .format(percent)
                    .live(true)
                    .height(150.),
            )),
        )
        .child(
            section(
                f,
                "Free memory",
                "Low is bad here, so the limits work the other way round.",
            )
            .child(card(
                f,
                DotGraph::new(
                    "free",
                    f,
                    (0..360)
                        .map(free)
                        .map(|v| v.map(|v: f32| v.max(0.4)))
                        .collect(),
                )
                .max(16.)
                .low_is_bad()
                .limits(low_warn, low_critical)
                .times(clock(360, 360.))
                .format(gigabytes)
                .live(true)
                .height(130.),
            )),
        )
        .child(
            section(
                f,
                "A moment picked",
                "Click a column. It stays marked up to the top, so a low one can be found again.",
            )
            .child(card(
                f,
                DotGraph::new("picked", f, memory(360))
                    .times(clock(360, 360.))
                    .format(percent)
                    .marked(Some(214..217))
                    .on_pick(|_, _, _| {})
                    .height(130.),
            )),
        )
        .child(
            section(
                f,
                "Just started",
                "Sixty values, most of them not measured yet.",
            )
            .child(card(
                f,
                DotGraph::new(
                    "young",
                    f,
                    (0..60)
                        .map(|i| (i > 47).then(|| 100. * wave(i, 60, 2.)))
                        .collect(),
                )
                .limits(warn, critical)
                .times(clock(60, 60.))
                .format(percent)
                .live(true)
                .height(110.),
            )),
        )
        .into_any_element()
}

pub fn network(_: &mut Book, f: Fold, _: &mut Window, _: &mut Context<Book>) -> AnyElement {
    let down = (0..360)
        .map(|i| Some(9.5 * wave(i, 360, 3.).powi(3)))
        .collect();
    let up = (0..360)
        .map(|i| Some(6. * wave(i, 360, 8.).powi(4)))
        .collect();
    let quiet = |seed| {
        (0..60)
            .map(|i| Some(if i % 17 < 3 { wave(i, 60, seed) } else { 0. }))
            .collect()
    };
    v_flex()
        .gap(px(20.))
        .child(
            section(f, "Network", "").child(card(
                f,
                DotGraph::new("network", f, down)
                    .below(up)
                    .names("Down", "Up")
                    .max(10.)
                    .times(clock(360, 60.))
                    .format(speed)
                    .live(true)
                    .height(150.),
            )),
        )
        .child(
            section(f, "Mostly quiet", "").child(card(
                f,
                DotGraph::new("quiet", f, quiet(1.))
                    .below(quiet(6.))
                    .names("Down", "Up")
                    .max(1.)
                    .times(clock(60, 60.))
                    .format(speed)
                    .height(120.),
            )),
        )
        .into_any_element()
}

pub fn widths(_: &mut Book, f: Fold, _: &mut Window, _: &mut Context<Book>) -> AnyElement {
    let [warn, critical] = limits(75., 90.);
    let graph = |width: f32, count: usize| {
        let graph = DotGraph::new(("width", width as usize * 1000 + count), f, memory(count))
            .limits(warn.clone(), critical.clone())
            .times(clock(count, count as f32))
            .format(percent)
            .live(true)
            .height(96.);
        named(
            f,
            format!("{width} px, {count} values"),
            div().w(px(width)).child(graph),
        )
    };
    v_flex()
        .gap(px(20.))
        .items_start()
        .child(graph(880., 360))
        .child(graph(880., 60))
        .child(
            h_flex()
                .gap(px(20.))
                .child(graph(430., 360))
                .child(graph(430., 60)),
        )
        .child(
            h_flex()
                .gap(px(20.))
                .child(graph(260., 360))
                .child(graph(180., 60))
                .child(graph(120., 60))
                .child(graph(60., 60)),
        )
        .into_any_element()
}

pub fn small_graphs(_: &mut Book, f: Fold, _: &mut Window, _: &mut Context<Book>) -> AnyElement {
    let bare = |id: &'static str, width: f32, height: f32, count: usize| {
        let [warn, critical] = limits(75., 90.);
        div().w(px(width)).child(
            DotGraph::new(id, f, memory(count))
                .limits(warn, critical)
                .bare()
                .live(true)
                .height(height),
        )
    };
    let plain = |id: &'static str, seed: f32, peak: f32| {
        let values = (0..60)
            .map(|i| Some(100. * wave(i, 60, seed).powf(peak)))
            .collect();
        div()
            .w(px(72.))
            .child(DotGraph::new(id, f, values).bare().live(true).height(20.))
    };
    v_flex()
        .gap(px(26.))
        .child(
            group(f, "Without labels").child(
                h_flex()
                    .items_end()
                    .gap(px(24.))
                    .child(named(f, "60 × 20", bare("a", 60., 20., 60)))
                    .child(named(f, "96 × 24", bare("b", 96., 24., 60)))
                    .child(named(f, "160 × 40", bare("c", 160., 40., 360)))
                    .child(named(f, "300 × 64", bare("d", 300., 64., 360))),
            ),
        )
        .child(
            section(f, "In a list", "").child(
                panel(f).children(
                    [
                        ("claude", "Claude Code", "4 sessions", 1., 2., "6.2 GB"),
                        ("codex", "Codex", "2 sessions", 5., 3., "2.9 GB"),
                        ("ollama", "Ollama", "qwen3 loaded", 9., 0.6, "11.4 GB"),
                    ]
                    .into_iter()
                    .enumerate()
                    .map(|(i, (id, name, detail, seed, peak, size))| {
                        row(f, i)
                            .child(brand_icon(f, id, 18.))
                            .child(two_lines(f, name, detail))
                            .child(plain(id, seed, peak))
                            .child(figure(64., size))
                    }),
                ),
            ),
        )
        .into_any_element()
}

pub fn meters(_: &mut Book, f: Fold, _: &mut Window, _: &mut Context<Book>) -> AnyElement {
    let cores = |count: usize| -> Vec<f32> {
        (0..count)
            .map(|i| 100. * wave(i * 3, count * 3, 2.).powi(2))
            .collect()
    };
    let level = |name: &'static str, fraction: f64, color: Hsla| {
        h_flex()
            .gap(px(12.))
            .child(small(f, name).w(px(150.)))
            .child(div().flex_1().child(meter(f, fraction, color)))
            .child(figure(44., format!("{:.0}%", fraction * 100.)))
    };
    v_flex()
        .gap(px(26.))
        .child(
            group(f, "Meters").child(
                panel(f)
                    .p(px(16.))
                    .gap(px(12.))
                    .child(level("History", 0.62, f.ink))
                    .child(level("Healthy", 0.38, f.landed))
                    .child(level("Needs a look", 0.81, f.live))
                    .child(level("Emergency", 0.96, f.crashed))
                    .child(level("Almost nothing", 0.004, f.ink))
                    .child(level("Nothing", 0., f.ink))
                    .child(level("Full", 1., f.ink)),
            ),
        )
        .child(
            group(f, "Parts of a whole").child(
                panel(f)
                    .p(px(16.))
                    .gap(px(12.))
                    .child(shares(
                        f,
                        &[0.44, 0.17, 0.12, 0.2].map(|share| {
                            (
                                share,
                                f.tone(
                                    [0.44, 0.17, 0.12, 0.2]
                                        .iter()
                                        .position(|s| *s == share)
                                        .unwrap_or(0),
                                ),
                            )
                        }),
                    ))
                    .child(shares(f, &[(0.002, f.tone(0)), (0.4, f.tone(1))])),
            ),
        )
        .child(
            group(f, "Processor cores").child(
                panel(f)
                    .p(px(16.))
                    .gap(px(16.))
                    .child(core_grid(f, &cores(10)))
                    .child(core_grid(f, &cores(24)))
                    .child(div().w(px(200.)).child(core_grid(f, &cores(14)))),
            ),
        )
        .into_any_element()
}

pub fn moving(book: &mut Book, f: Fold, _: &mut Window, cx: &mut Context<Book>) -> AnyElement {
    let level = book.level;
    let set = |id: &'static str, name: &'static str, to: f64| {
        button(id, name).on_click(cx.listener(move |book, _, _, cx| {
            book.level = to;
            cx.notify();
        }))
    };
    v_flex()
        .gap(px(20.))
        .child(
            h_flex()
                .gap(px(10.))
                .child(set("low", "12%", 0.12))
                .child(set("mid", "42%", 0.42))
                .child(set("high", "93%", 0.93)),
        )
        .child(
            panel(f).p(px(16.)).child(
                h_flex()
                    .gap(px(12.))
                    .child(div().flex_1().child(smooth_meter(
                        "level",
                        f,
                        level,
                        if level > 0.9 { f.crashed } else { f.ink },
                    )))
                    .child(figure(44., format!("{:.0}%", level * 100.))),
            ),
        )
        .child(small(f, "The cells light up one after another over 160 ms. With reduced motion the meter jumps."))
        .into_any_element()
}

pub fn limits_to_drag(
    book: &mut Book,
    f: Fold,
    _: &mut Window,
    cx: &mut Context<Book>,
) -> AnyElement {
    let view = cx.entity();
    let free = memory(1440).into_iter().map(|v| v.map(|v| 100. - v));
    section(
        f,
        "Where should it warn?",
        "Columns take the color of the line they cross. Arrow keys move a handle too.",
    )
    .child(
        panel(f).p(px(14.)).child(
            LimitGraph::new(
                "limits",
                f,
                free.collect(),
                book.limits,
                move |moved, _, cx| {
                    view.update(cx, |book, cx| {
                        let value = moved.value.round();
                        match moved.line {
                            Line::Warn => book.limits.0 = value.max(book.limits.1 + 1.),
                            Line::Critical => book.limits.1 = value.min(book.limits.0 - 1.),
                        }
                        cx.notify();
                    })
                },
            )
            .low_is_bad(true)
            .times(clock(1440, 1440.))
            .format(percent, percent)
            .height(200.),
        ),
    )
    .into_any_element()
}
