//! Color, type, spacing, and the marks.

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;
use supadog_ui::*;

use crate::book::{Book, group, named};

fn swatch(f: Fold, name: &'static str, color: Hsla) -> Div {
    let hex = Rgba::from(color);
    let byte = |v: f32| (v * 255.).round() as u8;
    let mut value = format!("#{:02x}{:02x}{:02x}", byte(hex.r), byte(hex.g), byte(hex.b));
    if hex.a < 1. {
        value = format!("{value} at {:.0}%", hex.a * 100.);
    }
    h_flex()
        .w(px(208.))
        .gap(px(10.))
        .child(
            div()
                .flex_none()
                .size(px(36.))
                .rounded(px(8.))
                .border_1()
                .border_color(f.control_border.opacity(0.35))
                .bg(color),
        )
        .child(two_lines(f, name, value))
}

pub fn color(_: &mut Book, f: Fold, _: &mut Window, _: &mut Context<Book>) -> AnyElement {
    let set = |title, colors: &[(&'static str, Hsla)]| {
        group(f, title).child(
            h_flex()
                .flex_wrap()
                .gap(px(14.))
                .children(colors.iter().map(|(name, color)| swatch(f, name, *color))),
        )
    };
    v_flex()
        .gap(px(26.))
        .child(set(
            "Surfaces",
            &[
                ("app", f.app),
                ("panel", f.panel),
                ("elevated", f.elevated),
                ("inset", f.inset),
                ("hover", f.hover),
                ("selected", f.selected),
                ("error_bg", f.error_bg),
                ("disabled_bg", f.disabled_bg),
                ("overlay", f.overlay),
            ],
        ))
        .child(set(
            "Text",
            &[
                ("text", f.text),
                ("secondary", f.secondary),
                ("muted", f.muted),
                ("subtle", f.subtle),
                ("on_accent", f.on_accent),
                ("success_text", f.success_text),
                ("error_text", f.error_text),
                ("disabled_text", f.disabled_text),
            ],
        ))
        .child(set(
            "Lines",
            &[
                ("hairline", f.hairline),
                ("subtle_border", f.subtle_border),
                ("control_border", f.control_border),
                ("focus", f.focus),
            ],
        ))
        .child(set(
            "Action and state",
            &[
                ("accent", f.accent),
                ("accent_hover", f.accent_hover),
                ("live", f.live),
                ("landed", f.landed),
                ("crashed", f.crashed),
            ],
        ))
        .child(set(
            "Graphs",
            &[("ink", f.ink), ("cell", f.cell), ("track", f.track)],
        ))
        .into_any_element()
}

pub fn typography(_: &mut Book, f: Fold, _: &mut Window, _: &mut Context<Book>) -> AnyElement {
    let line = |use_: &'static str, size: f32, weight, family: &'static str, text: &'static str| {
        h_flex()
            .items_center()
            .gap(px(20.))
            .child(small(f, use_).flex_none().w(px(200.)))
            .child(
                div()
                    .font_family(family)
                    .text_size(px(size))
                    .line_height(px(size * 1.4))
                    .font_weight(weight)
                    .child(text),
            )
    };
    use FontWeight as W;
    v_flex()
        .gap(px(24.))
        .child(
            v_flex()
                .gap(px(14.))
                .child(line(
                    "Page title, 20 semibold",
                    20.,
                    W::SEMIBOLD,
                    FONT,
                    "42 GB in use",
                ))
                .child(line(
                    "Dialog title, 16 semibold",
                    16.,
                    W::SEMIBOLD,
                    FONT,
                    "End 3 idle sessions?",
                ))
                .child(line(
                    "Section, 14 semibold",
                    14.,
                    W::SEMIBOLD,
                    FONT,
                    "What is using memory",
                ))
                .child(line(
                    "Row title, 13 medium",
                    13.,
                    W::MEDIUM,
                    FONT,
                    "Fix the flaky worktree test",
                ))
                .child(line(
                    "Body, 13 regular",
                    13.,
                    W::NORMAL,
                    FONT,
                    "supadog leaves anything with unsaved work alone.",
                ))
                .child(line(
                    "Detail, 12 regular",
                    12.,
                    W::NORMAL,
                    FONT,
                    "Idle for 3 hours, started from T3 Code",
                ))
                .child(line(
                    "Chip and key, 11 medium",
                    11.,
                    W::MEDIUM,
                    FONT,
                    "Idle",
                ))
                .child(line(
                    "Code, 12 mono",
                    12.,
                    W::NORMAL,
                    MONO,
                    "~/projects/supadog  node server.js --port 4173",
                ))
                .child(line(
                    "Code, 12 mono medium",
                    12.,
                    W::MEDIUM,
                    MONO,
                    "kill 48211",
                )),
        )
        .child(
            group(f, "Digits of equal width").child(
                v_flex().items_start().children(
                    ["1,111 MB", "2,048 MB", "10.7 GB", "9,384 MB"].map(|t| figure(80., t)),
                ),
            ),
        )
        .into_any_element()
}

pub fn spacing(_: &mut Book, f: Fold, _: &mut Window, _: &mut Context<Book>) -> AnyElement {
    v_flex()
        .gap(px(26.))
        .child(group(f, "Steps").child(v_flex().gap(px(6.)).children(
            [2., 4., 6., 8., 10., 12., 16., 20., 24., 32., 40.].map(|step| {
                h_flex()
                    .gap(px(12.))
                    .child(figure(28., format!("{step}")))
                    .child(div().w(px(step * 6.)).h(px(12.)).rounded(px(2.)).bg(f.ink))
            }),
        )))
        .child(
            group(f, "Corners").child(
                h_flex().gap(px(20.)).children(
                    [
                        (6., "6, badge"),
                        (8., "8, control"),
                        (12., "12, panel"),
                        (999., "Pill, chip"),
                    ]
                    .map(|(radius, name)| {
                        named(
                            f,
                            name,
                            div()
                                .w(px(120.))
                                .h(px(56.))
                                .rounded(px(radius))
                                .bg(f.elevated)
                                .border_1()
                                .border_color(f.control_border),
                        )
                    }),
                ),
            ),
        )
        .into_any_element()
}

/// The menu bar pixels, drawn as an image the way the tray gets them.
fn menu_bar(f: Fold, points: u32, alert: bool) -> Div {
    let color = if f.dark {
        [0xfa, 0xfa, 0xf8]
    } else {
        [0x0a; 3]
    };
    let edge = points * 2;
    let pixels = logo_rgba(edge, color, alert);
    let cell = 0.5;
    div().relative().size(px(points as f32)).child(
        canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                for (i, pixel) in pixels.as_chunks::<4>().0.iter().enumerate() {
                    if pixel[3] == 0 {
                        continue;
                    }
                    let (x, y) = (i as u32 % edge, i as u32 / edge);
                    let at = Bounds {
                        origin: bounds.origin + point(px(x as f32 * cell), px(y as f32 * cell)),
                        size: size(px(cell), px(cell)),
                    };
                    let shade = rgb(u32::from_be_bytes([0, pixel[0], pixel[1], pixel[2]]));
                    let shade = Hsla::from(shade).opacity(f32::from(pixel[3]) / 255.);
                    window.paint_quad(fill(at, shade));
                }
            },
        )
        .size_full(),
    )
}

pub fn logos(_: &mut Book, f: Fold, _: &mut Window, _: &mut Context<Book>) -> AnyElement {
    v_flex()
        .gap(px(28.))
        .child(h_flex().items_end().gap(px(28.)).children(
            [256., 96., 48., 32., 24., 16.].map(|s| named(f, format!("{s}"), logo(f, s))),
        ))
        .child(
            h_flex()
                .gap(px(48.))
                .child(
                    group(f, "Wordmark").child(h_flex().h(px(24.)).child(wordmark(
                        "story-mark",
                        f,
                        Mood::Still,
                    ))),
                )
                .child(
                    group(f, "Menu bar, 18 points").child(
                        h_flex()
                            .h(px(24.))
                            .px(px(12.))
                            .gap(px(14.))
                            .rounded(px(6.))
                            .bg(f.elevated)
                            .child(menu_bar(f, 18, false))
                            .child(menu_bar(f, 18, true))
                            .child(small(f, "Thu 14:05").text_color(f.text)),
                    ),
                )
                .child(
                    group(f, "Sidebar row").child(
                        h_flex()
                            .h(px(24.))
                            .gap(px(8.))
                            .child(logo(f, 16.))
                            .child("Home")
                            .child(brand_icon(f, "claude", 16.))
                            .child(brand_icon(f, "codex", 16.))
                            .child(brand_icon(f, "ollama", 16.)),
                    ),
                ),
        )
        .into_any_element()
}

/// Every gesture, moving, and as a strip of moments that a picture can show.
pub fn logo_motion(
    _: &mut Book,
    f: Fold,
    window: &mut Window,
    cx: &mut Context<Book>,
) -> AnyElement {
    let nods = window.use_keyed_state("nods", cx, |_, _| 0usize);
    let count = *nods.read(cx);
    let gestures = [
        ("Pointer comes near", Mood::Still),
        ("Arrives", Mood::Arrive),
        ("Works", Mood::Busy),
        ("Done. Click the dog", Mood::Nod(count)),
    ];
    v_flex()
        .gap(px(24.))
        .children(gestures.map(|(name, mood)| {
            group(f, name).child(
                h_flex()
                    .items_center()
                    .gap(px(24.))
                    .child(div().id(name).child(dog("dog", f, 72., mood)).on_click({
                        let nods = nods.clone();
                        move |_, _, cx| {
                            nods.update(cx, |count, cx| {
                                *count += 1;
                                cx.notify();
                            })
                        }
                    }))
                    .child(div().w(px(1.)).h(px(56.)).bg(f.hairline))
                    .children(
                        [0., 0.1, 0.22, 0.34, 0.46, 0.6, 0.75, 1.].map(|t| dog_at(f, 56., mood, t)),
                    ),
            )
        }))
        .into_any_element()
}

pub fn marks(_: &mut Book, f: Fold, _: &mut Window, _: &mut Context<Book>) -> AnyElement {
    let set =
        |title, ids: &[&'static str]| {
            group(f, title).child(h_flex().flex_wrap().gap(px(12.)).children(ids.iter().map(
                |id| {
                    v_flex()
                        .w(px(98.))
                        .items_center()
                        .gap(px(10.))
                        .py(px(12.))
                        .rounded(px(8.))
                        .bg(f.panel)
                        .child(
                            h_flex()
                                .gap(px(12.))
                                .child(brand_icon(f, id, 28.))
                                .child(brand_icon(f, id, 16.)),
                        )
                        .child(small(f, *id).text_size(px(11.)))
                },
            )))
        };
    v_flex()
        .gap(px(26.))
        .child(set(
            "Chat tools",
            &[
                "ao",
                "t3",
                "opencode",
                "claude",
                "codex",
                "cursor",
                "gemini",
                "antigravity",
                "muse",
                "copilot",
                "amp",
                "pi",
                "grok",
            ],
        ))
        .child(set("Plans", &["claude-plan", "chatgpt-plan", "muse-plan"]))
        .child(set(
            "Providers",
            &[
                "anthropic",
                "openai",
                "meta",
                "xai",
                "minimax",
                "openrouter",
                "ollama",
                "lmstudio",
                "custom",
            ],
        ))
        .child(set(
            "Services",
            &["docker", "postgres", "redis", "mysql", "mongodb", "sqlite"],
        ))
        .child(set("Unknown", &["windsurf", "zed"]))
        .into_any_element()
}
