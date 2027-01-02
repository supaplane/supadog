//! Fold's motion: short, eased out, and gone when the system asks for less.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gpui_kit::base::motion::{Easing, Transition};
use gpui_kit::prelude::*;
use gpui_kit::*;

/// Hover, press, and a meter moving to its new value.
pub(crate) const CONTROL: Duration = Duration::from_millis(120);
/// Something new on screen.
pub(crate) const ENTER: Duration = Duration::from_millis(160);

/// `--fold-ease-out`.
pub(crate) fn ease_out() -> Easing {
    Easing::cubic_bezier(0.22, 1., 0.36, 1.).expect("Fold's curve")
}

static REDUCED: AtomicBool = AtomicBool::new(false);

/// Follow the system setting. The app calls this when the setting changes.
pub fn set_reduce_motion(reduced: bool) {
    REDUCED.store(reduced, Ordering::Relaxed);
}

pub fn reduce_motion() -> bool {
    REDUCED.load(Ordering::Relaxed)
}

/// A flop: up, then down onto the head in ever smaller bounces. `t` runs from 0 to 1, and so does
/// the height. Each bounce takes 1/phi of the time of the one before it, and so, as with anything
/// that falls, reaches 1/phi² of its height.
pub(crate) fn flop(t: f32) -> f32 {
    const BOUNCES: i32 = 4;
    let shrink = 1. / std::f32::consts::GOLDEN_RATIO;
    let total: f32 = (0..BOUNCES).map(|k| shrink.powi(k)).sum();
    let mut left = t.clamp(0., 1.) * total;
    for k in 0..BOUNCES {
        let long = shrink.powi(k);
        if left < long {
            let u = left / long;
            return 4. * u * (1. - u) * shrink.powi(2 * k);
        }
        left -= long;
    }
    0.
}

/// Bring something in once: a short fade and rise. Pass a new `id` to play it again.
/// It animates `content` itself, so it fits anything but an element with its own `top` offset.
pub fn reveal<E: IntoElement + Styled + 'static>(
    id: impl Into<ElementId>,
    content: E,
) -> AnyElement {
    enter(id, 6., content)
}

/// Fade in while rising by `rise` pixels. With `rise` at zero it only fades.
pub(crate) fn enter<E: IntoElement + Styled + 'static>(
    id: impl Into<ElementId>,
    rise: f32,
    content: E,
) -> AnyElement {
    let curve = ease_out();
    let animation = Animation::new(ENTER).with_easing(move |t| curve.sample(t.min(1.)));
    content
        .with_animation(id, animation, move |el, t| {
            if t >= 1. || reduce_motion() {
                return el;
            }
            let el = el.opacity(t);
            if rise == 0. {
                el
            } else {
                el.top(px(rise * (1. - t)))
            }
        })
        .into_any_element()
}

/// The way from an old value to a new one. The first value appears without moving.
pub(crate) fn glide(window: &mut Window, cx: &mut App, target: f32) -> f32 {
    if reduce_motion() {
        return target;
    }
    let policy = Transition::new(ENTER).easing(ease_out());
    gpui_kit::base::motion::transition("glide", target, policy, window, cx)
}

#[cfg(test)]
mod tests {
    use super::*;
    // gpui_kit has a `test` of its own.
    use core::prelude::v1::test;

    #[test]
    fn a_flop_starts_and_ends_at_rest_and_dies_down() {
        assert_eq!(flop(0.), 0.);
        assert!(flop(1.) < 1e-3);
        let heights: Vec<f32> = (0..=1000).map(|i| flop(i as f32 / 1000.)).collect();
        assert!(heights.iter().all(|h| (0. ..=1.).contains(h)));
        let tops: Vec<f32> = heights
            .windows(3)
            .filter(|w| w[1] > w[0] && w[1] >= w[2])
            .map(|w| w[1])
            .collect();
        assert_eq!(tops.len(), 4);
        for pair in tops.windows(2) {
            assert!((pair[1] / pair[0] - 0.382).abs() < 0.02, "{pair:?}");
        }
    }
}
