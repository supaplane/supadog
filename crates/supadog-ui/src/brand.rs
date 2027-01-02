//! supadog's own mark, and the marks of the tools it knows.

use std::time::Duration;

use gpui_kit::component::h_flex;
use gpui_kit::prelude::*;
use gpui_kit::*;
use resvg::{tiny_skia, usvg};

use crate::{Fold, motion};

const LOGO: &str = "supadog/logo/supadog.svg";
const HEAD: &str = "supadog/logo/supadog-head.svg";
const EAR: &str = "supadog/logo/supadog-ear.svg";

/// Where the ear hangs from the head, as a share of the mark. `scripts/make-logo.py` prints it.
const HINGE: (f32, f32) = (0.3137, 0.1563);
/// The foot of the neck, which stays put when the head moves.
const FOOT: (f32, f32) = (0.45, 0.92);

/// The supadog mark in ink or paper white. It does not move: for that, see [`dog`].
pub fn logo(f: Fold, size: f32) -> AnyElement {
    svg()
        .path(LOGO)
        .size(px(size))
        .flex_none()
        .text_color(f.text)
        .into_any_element()
}

/// What the dog is doing. Its ear also flops when the pointer comes near.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mood {
    #[default]
    Still,
    /// Just came in: the ear drops into place, once.
    Arrive,
    /// Pricks its ear now and then, for as long as supadog works on something.
    Busy,
    /// Nods once each time the number goes up.
    Nod(usize),
}

/// How far each part is turned, in degrees, clockwise.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Pose {
    head: f32,
    ear: f32,
}

impl Mood {
    fn lasts(self) -> Duration {
        Duration::from_millis(match self {
            Self::Still => 620,
            Self::Arrive => 760,
            Self::Busy => 1618,
            Self::Nod(_) => 760,
        })
    }

    /// The pose at `t`, from 0 to 1. Every gesture ends at rest.
    fn pose(self, t: f32) -> Pose {
        let ear = |t: f32| motion::flop(t);
        match self {
            // Under the pointer.
            Self::Still => Pose {
                head: 0.,
                ear: 24. * ear(t),
            },
            // From the top of the first flop.
            Self::Arrive => {
                let top = 0.5 / (1. + 0.618 + 0.382 + 0.236);
                Pose {
                    head: 0.,
                    ear: 48. * ear(top + t * (1. - top)),
                }
            }
            // Up, listen, and let go.
            Self::Busy => {
                let smooth = |x: f32| x * x * (3. - 2. * x);
                let lift = match t {
                    t if t < 0.146 => smooth(t / 0.146),
                    t if t < 0.382 => 1.,
                    t if t < 0.528 => 1. - ((t - 0.382) / 0.146).powi(2),
                    t if t < 0.618 => {
                        let u = (t - 0.528) / 0.09;
                        4. * u * (1. - u) * 0.236
                    }
                    _ => 0.,
                };
                Pose {
                    head: 0.,
                    ear: 21. * lift,
                }
            }
            // The ear follows a moment after the head.
            Self::Nod(_) => {
                let down = (t / 0.618).min(1.);
                Pose {
                    head: 8. * (std::f32::consts::PI * down).sin(),
                    ear: 26. * ear(((t - 0.146) / 0.854).max(0.)),
                }
            }
        }
    }
}

/// `p` turned clockwise around another point.
fn turned(p: (f32, f32), around: (f32, f32), degrees: f32) -> (f32, f32) {
    let (sin, cos) = degrees.to_radians().sin_cos();
    let (x, y) = (p.0 - around.0, p.1 - around.1);
    (around.0 + x * cos - y * sin, around.1 + x * sin + y * cos)
}

impl Pose {
    /// Where a point of a part ends up: the ear turns around its hinge, then everything around the
    /// foot of the neck.
    fn moved(self, p: (f32, f32), ear: bool) -> (f32, f32) {
        turned(turned(p, HINGE, self.own(ear)), FOOT, self.head)
    }

    fn own(self, ear: bool) -> f32 {
        if ear { self.ear } else { 0. }
    }

    /// GPUI turns things around their middle, so the rest is a shift.
    fn place(self, size: f32, ear: bool) -> Transformation {
        let middle = self.moved((0.5, 0.5), ear);
        Transformation::rotate(radians((self.own(ear) + self.head).to_radians())).with_translation(
            point(px((middle.0 - 0.5) * size), px((middle.1 - 0.5) * size)),
        )
    }

    fn draw(self, f: Fold, size: f32, el: Div) -> Div {
        el.relative()
            .size(px(size))
            .children([(HEAD, false), (EAR, true)].map(|(path, ear)| {
                svg()
                    .absolute()
                    .top_0()
                    .left_0()
                    .path(path)
                    .size(px(size))
                    .text_color(f.text)
                    .with_transformation(self.place(size, ear))
            }))
    }
}

/// One moment of a gesture, for a picture of it. `t` runs from 0 to 1.
pub fn dog_at(f: Fold, size: f32, mood: Mood, t: f32) -> Div {
    mood.pose(t).draw(f, size, div())
}

/// The mark, alive.
pub fn dog(id: impl Into<ElementId>, f: Fold, size: f32, mood: Mood) -> Dog {
    Dog {
        id: id.into(),
        f,
        size,
        mood,
    }
}

/// What a dog remembers between frames.
#[derive(Clone, Copy, Default)]
struct Seen {
    /// How often the pointer came by. Each time plays the flop from the start.
    visits: usize,
    nods: usize,
    /// The number of visits when it last nodded, so a visit after that flops again.
    nodded_at: Option<usize>,
}

impl Seen {
    /// Which gesture to play. A new number for the same one plays it again; zero is rest.
    fn gesture(&mut self, mood: Mood) -> (&'static str, usize) {
        match mood {
            Mood::Nod(count) if count > self.nods => {
                (self.nods, self.nodded_at) = (count, Some(self.visits));
            }
            _ => {}
        }
        match mood {
            Mood::Busy => ("busy", 1),
            Mood::Arrive if self.visits == 0 => ("arrive", 1),
            Mood::Nod(count) if self.nodded_at == Some(self.visits) => ("nod", count),
            _ => ("flop", self.visits),
        }
    }
}

#[derive(IntoElement)]
pub struct Dog {
    id: ElementId,
    f: Fold,
    size: f32,
    mood: Mood,
}

impl RenderOnce for Dog {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self { id, f, size, mood } = self;
        let nods = if let Mood::Nod(count) = mood {
            count
        } else {
            0
        };
        // A nod from before this dog was drawn is old news.
        let seen = window.use_keyed_state(id.clone(), cx, |_, _| Seen {
            nods,
            ..Seen::default()
        });
        let (key, plays) = seen.update(cx, |seen, _| seen.gesture(mood));
        let mood = if key == "flop" { Mood::Still } else { mood };
        let mark = if motion::reduce_motion() || plays == 0 {
            Pose::default().draw(f, size, div()).into_any_element()
        } else {
            let mut animation = Animation::new(mood.lasts());
            if mood == Mood::Busy {
                animation = animation.repeat();
            }
            div()
                .with_animation((key, plays), animation, move |el, t| {
                    mood.pose(t).draw(f, size, el)
                })
                .into_any_element()
        };
        div()
            .id(id)
            .flex_none()
            .size(px(size))
            .on_hover(move |near, _, cx| {
                if *near {
                    seen.update(cx, |seen, cx| {
                        seen.visits += 1;
                        cx.notify();
                    });
                }
            })
            .child(mark)
    }
}

/// Mark and name, for the top of the sidebar.
pub fn wordmark(id: impl Into<ElementId>, f: Fold, mood: Mood) -> Div {
    h_flex()
        .gap(px(8.))
        .items_center()
        .child(dog(id, f, 24., mood))
        .child(
            div()
                .text_size(px(15.))
                .line_height(px(20.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(f.text)
                .child("supadog"),
        )
}

/// The supadog mark as pixels, for the menu bar: `size * size * 4` bytes of RGBA with straight
/// alpha. A narrow empty margin keeps it level with other menu bar icons. With `alert`, the ear is
/// up.
pub fn logo_rgba(size: u32, color: [u8; 3], alert: bool) -> Vec<u8> {
    let mut pixels = vec![0; size as usize * size as usize * 4];
    let Some(mut canvas) = tiny_skia::Pixmap::new(size, size) else {
        return pixels;
    };
    // One point in eighteen, on each side. The raised ear needs a little more room on its left.
    let margin = (size as f32 / 18.).round();
    let (left, lift) = if alert {
        (margin * 2., 18.)
    } else {
        (margin, 0.)
    };
    for (path, turn) in [(HEAD, 0.), (EAR, lift)] {
        let bytes = crate::assets::bundled(path).expect("the supadog mark is bundled");
        let tree = usvg::Tree::from_data(bytes, &usvg::Options::default()).expect("a valid mark");
        let wide = tree.size().width();
        let scale = (size as f32 - left - margin) / wide;
        let place =
            tiny_skia::Transform::from_row(scale, 0., 0., scale, left, (left + margin) / 2.)
                .pre_concat(tiny_skia::Transform::from_rotate_at(
                    turn,
                    HINGE.0 * wide,
                    HINGE.1 * wide,
                ));
        resvg::render(&tree, place, &mut canvas.as_mut());
    }
    for (out, drawn) in pixels
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(canvas.pixels())
    {
        out[..3].copy_from_slice(&color);
        out[3] = drawn.alpha();
    }
    pixels
}

/// How a mark is drawn. Most are one shape in the text color.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Mark {
    Ink(&'static str),
    /// The owner's own colors, where they are part of the mark and read on paper and charcoal.
    Color(&'static str),
}

pub(crate) fn mark(id: &str) -> Option<Mark> {
    use Mark::*;
    Some(match id {
        "ao" => Ink("supadog/brands/ao.svg"),
        "t3" => Ink("supadog/brands/t3.svg"),
        "opencode" => Ink("supadog/brands/opencode.svg"),
        "claude" | "claude-plan" => Color("supadog/brands/claude.svg"),
        "codex" => Ink("supadog/brands/codex.svg"),
        "cursor" => Ink("supadog/brands/cursor.svg"),
        "gemini" => Color("supadog/brands/gemini.svg"),
        "antigravity" => Color("supadog/brands/antigravity.svg"),
        "muse" | "muse-plan" => Color("supadog/brands/muse.svg"),
        "copilot" => Ink("supadog/brands/githubcopilot.svg"),
        "amp" => Ink("supadog/brands/amp.svg"),
        "pi" => Ink("supadog/brands/pi.svg"),
        "grok" => Ink("supadog/brands/grok.svg"),
        "chatgpt-plan" | "openai" => Ink("supadog/brands/openai.svg"),
        "anthropic" => Ink("supadog/brands/anthropic.svg"),
        "meta" => Color("supadog/brands/meta.svg"),
        "xai" => Ink("supadog/brands/xai.svg"),
        "minimax" => Ink("supadog/brands/minimax.svg"),
        "openrouter" => Ink("supadog/brands/openrouter.svg"),
        "ollama" => Ink("supadog/brands/ollama.svg"),
        "lmstudio" => Ink("supadog/brands/lmstudio.svg"),
        "custom" => Ink("supadog/brands/custom.svg"),
        "docker" => Ink("supadog/brands/docker.svg"),
        "postgres" => Ink("supadog/brands/postgres.svg"),
        "redis" => Ink("supadog/brands/redis.svg"),
        "mysql" => Ink("supadog/brands/mysql.svg"),
        "mongodb" => Ink("supadog/brands/mongodb.svg"),
        "sqlite" => Ink("supadog/brands/sqlite.svg"),
        _ => return None,
    })
}

/// The mark of a chat tool or AI provider, by supadog's id for it ("claude", "codex", "openai").
/// Unknown ids get a tile with the first letter of `id`.
pub fn brand_icon(f: Fold, id: &str, size: f32) -> AnyElement {
    match mark(id) {
        Some(Mark::Ink(path)) => svg()
            .path(path)
            .size(px(size))
            .flex_none()
            .text_color(f.text)
            .into_any_element(),
        Some(Mark::Color(path)) => img(path).size(px(size)).flex_none().into_any_element(),
        None => {
            let letter = id.chars().next().unwrap_or('?').to_uppercase().to_string();
            h_flex()
                .flex_none()
                .size(px(size))
                .justify_center()
                .items_center()
                .rounded(px(size / 4.))
                .bg(f.track)
                .text_size(px(size * 0.625))
                .line_height(px(size))
                .font_weight(FontWeight::MEDIUM)
                .text_color(f.secondary)
                .child(letter)
                .into_any_element()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    // gpui_kit has a `test` of its own.
    use core::prelude::v1::test;

    const IDS: &str = "ao t3 opencode claude codex cursor gemini antigravity muse copilot amp pi \
        grok claude-plan chatgpt-plan muse-plan anthropic openai meta xai minimax openrouter \
        ollama lmstudio custom docker postgres redis mysql mongodb sqlite";

    /// Share of a 48 px square the drawing covers.
    fn coverage(bytes: &[u8]) -> f32 {
        let tree = usvg::Tree::from_data(bytes, &usvg::Options::default()).expect("valid SVG");
        let mut canvas = tiny_skia::Pixmap::new(48, 48).unwrap();
        let scale = 48. / tree.size().width();
        resvg::render(
            &tree,
            tiny_skia::Transform::from_scale(scale, scale),
            &mut canvas.as_mut(),
        );
        let covered: u32 = canvas.pixels().iter().map(|p| u32::from(p.alpha())).sum();
        covered as f32 / (48. * 48. * 255.)
    }

    #[test]
    fn every_id_has_a_mark_that_draws_something() {
        for id in IDS.split_whitespace() {
            let (Mark::Ink(path) | Mark::Color(path)) =
                mark(id).unwrap_or_else(|| panic!("no mark for {id}"));
            let bytes = crate::assets::bundled(path).unwrap_or_else(|| panic!("missing {path}"));
            let covered = coverage(bytes);
            assert!(
                (0.05..0.95).contains(&covered),
                "{id} covers {covered} of its square"
            );
        }
    }

    #[test]
    fn unknown_ids_have_no_mark() {
        assert_eq!(mark("something-new"), None);
        assert_eq!(mark(""), None);
    }

    #[test]
    fn menu_bar_pixels_are_one_color_inside_an_empty_margin() {
        for size in [18u32, 36, 54] {
            for alert in [false, true] {
                let pixels = logo_rgba(size, [10, 20, 30], alert);
                assert_eq!(pixels.len(), (size * size * 4) as usize);
                let alpha = |x: u32, y: u32| pixels[((y * size + x) * 4 + 3) as usize];
                for i in 0..size {
                    let edge = [
                        alpha(i, 0),
                        alpha(i, size - 1),
                        alpha(0, i),
                        alpha(size - 1, i),
                    ];
                    assert_eq!(edge, [0; 4], "margin at {size}px");
                }
                assert!(
                    pixels
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .all(|p| p[..3] == [10, 20, 30])
                );
                assert!(pixels.as_chunks::<4>().0.iter().any(|p| p[3] == 255));
            }
        }
        assert!(logo_rgba(0, [0; 3], false).is_empty());
    }

    #[test]
    fn a_visit_flops_and_only_a_new_cleanup_nods() {
        let mut dog = Seen::default();
        assert_eq!(dog.gesture(Mood::Arrive), ("arrive", 1));
        assert_eq!(dog.gesture(Mood::Nod(0)), ("flop", 0));
        dog.visits += 1;
        assert_eq!(dog.gesture(Mood::Nod(0)), ("flop", 1));
        assert_eq!(dog.gesture(Mood::Busy), ("busy", 1));
        assert_eq!(dog.gesture(Mood::Nod(1)), ("nod", 1));
        assert_eq!(dog.gesture(Mood::Nod(1)), ("nod", 1));
        dog.visits += 1;
        assert_eq!(dog.gesture(Mood::Nod(1)), ("flop", 2));
        assert_eq!(dog.gesture(Mood::Nod(2)), ("nod", 2));
    }

    #[test]
    fn every_gesture_ends_at_rest() {
        for mood in [Mood::Still, Mood::Arrive, Mood::Busy, Mood::Nod(1)] {
            let end = mood.pose(1.);
            assert!(end.head.abs() < 0.05 && end.ear.abs() < 0.05, "{mood:?}");
            for i in 0..=100 {
                // Outward only: inward, the ear would cover the gap to the head.
                assert!(mood.pose(i as f32 / 100.).ear >= 0., "{mood:?} at {i}");
            }
        }
        // It starts high and comes down.
        assert!(Mood::Arrive.pose(0.).ear > 45.);
    }

    #[test]
    fn hinge_and_foot_stay_put() {
        let near = |a: (f32, f32), b: (f32, f32)| (a.0 - b.0).hypot(a.1 - b.1) < 1e-5;
        let ear = Pose { head: 0., ear: 30. };
        assert!(near(ear.moved(HINGE, true), HINGE));
        assert!(near(ear.moved((0.5, 0.5), false), (0.5, 0.5)));
        // Clockwise: what hangs below the hinge swings out to the left.
        assert!(ear.moved((HINGE.0, 0.6), true).0 < HINGE.0);
        let nod = Pose { head: 8., ear: 20. };
        assert!(near(nod.moved(FOOT, false), FOOT));
        assert!(near(nod.moved(HINGE, true), nod.moved(HINGE, false)));
    }
}
