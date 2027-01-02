//! Pictures of every story, drawn without a window or a logged-in screen.

use std::cell::Cell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::base::Root;
use gpui_kit::prelude::*;
use gpui_kit::test::{TestEventExt, TestWindowExt};
use gpui_kit::*;
use image::RgbaImage;

use crate::book::{Book, MEASURE, Pose, STORIES};

const SCALE: f32 = 2.;
/// Taller than any story, to find out how tall each one is.
const TALL: f32 = 3000.;

pub fn hover(id: &'static str, window: &mut Window, cx: &mut App) {
    window.hover(id, cx);
}

pub fn press(id: &'static str, window: &mut Window, cx: &mut App) {
    let at = window.find(id).bounds().center();
    window.pointer_move(at, None, cx);
    window.pointer_down(at, MouseButton::Left, cx);
}

/// Take hold of something, and keep it in hand this much further up.
pub fn lift(id: &'static str, up: f32, window: &mut Window, cx: &mut App) {
    let from = window.find(id).bounds().center();
    window.pointer_down(from, MouseButton::Left, cx);
    window.render_frame(cx);
    window.pointer_move(from - point(px(0.), px(up)), Some(MouseButton::Left), cx);
}

pub fn tab(times: usize, window: &mut Window, cx: &mut App) {
    for _ in 0..times {
        window.press("tab", cx);
    }
}

pub fn select_all(window: &mut Window, cx: &mut App) {
    window.press("cmd-a", cx);
}

/// Put the pointer over the first graph of a story: a part of the way across, and so far down.
pub fn point_at(part: f32, down: f32, window: &mut Window, cx: &mut App) {
    let at = point(
        px(24. + 14. + (MEASURE - 28.) * part),
        px(48. + 24. + 48. + down),
    );
    window.pointer_move(at, None, cx);
}

pub fn run(dir: Option<PathBuf>, only: &str) -> ExitCode {
    if let Some(dir) = &dir
        && let Err(error) = std::fs::create_dir_all(dir)
    {
        eprintln!("cannot make {}: {error}", dir.display());
        return ExitCode::FAILURE;
    }
    let mut cx = HeadlessAppContext::with_platform(
        gpui_kit::platform::current_platform(true).text_system(),
        Arc::new(supadog_ui::Assets),
        gpui_kit::platform::current_headless_renderer,
    );
    cx.update(|cx| {
        gpui_kit::init(cx);
        supadog_ui::init(cx);
    });

    let (mut drawn, mut failed) = (0, 0);
    let mut keep = |name: String, draw: &mut dyn FnMut() -> Result<Picture>| {
        if !name.contains(only) {
            return;
        }
        match draw() {
            Ok(picture) if picture.blank => {
                eprintln!("{name}: blank");
                failed += 1;
            }
            Ok(picture) => {
                drawn += 1;
                if let Some(dir) = &dir
                    && let Err(error) = picture.image.save(dir.join(format!("{name}.png")))
                {
                    eprintln!("{name}: {error}");
                    failed += 1;
                }
            }
            Err(error) => {
                eprintln!("{name}: {error:#}");
                failed += 1;
            }
        }
    };
    for (theme, dark) in [("light", false), ("dark", true)] {
        for (i, story) in STORIES.iter().enumerate() {
            let name = format!("{}-{}", story.group, story.name)
                .to_lowercase()
                .replace(' ', "-");
            keep(format!("{name}-{theme}"), &mut || {
                alone(&mut cx, i, dark, None)
            });
            for (pose, act) in story.poses {
                keep(format!("{name}-{pose}-{theme}"), &mut || {
                    alone(&mut cx, i, dark, Some(*act))
                });
            }
        }
        keep(format!("browser-{theme}"), &mut || whole(&mut cx, dark));
    }
    println!("{drawn} pictures, {failed} failed");
    if failed == 0 && drawn > 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

struct Picture {
    image: RgbaImage,
    blank: bool,
}

/// One story by itself, cut to its own height.
fn alone(
    cx: &mut HeadlessAppContext,
    story: usize,
    dark: bool,
    pose: Option<Pose>,
) -> Result<Picture> {
    let seen = Rc::new(Cell::new(Bounds::default()));
    let mut open = |height: f32| {
        let seen = seen.clone();
        open(
            cx,
            size(px(MEASURE + 48.), px(height)),
            move |window, cx| {
                let mut book = Book::new(dark, window, cx);
                book.story = story;
                book.alone = Some(seen);
                book
            },
        )
    };
    let window = open(TALL)?;
    let height = f32::from(seen.get().bottom()) + 24.;
    let exact = open(height.ceil())?;
    close(cx, window)?;
    let image = shoot(cx, exact, pose)?;
    let blank = is_blank(&image, seen.get());
    Ok(Picture { image, blank })
}

/// The browser window as it opens.
fn whole(cx: &mut HeadlessAppContext, dark: bool) -> Result<Picture> {
    let size = size(px(1180.), px(780.));
    let window = open(cx, size, move |window, cx| {
        let mut book = Book::new(dark, window, cx);
        book.story = STORIES
            .iter()
            .position(|s| s.name == "History")
            .unwrap_or(0);
        book
    })?;
    let image = shoot(cx, window, None)?;
    let origin = Point::default();
    let blank = is_blank(&image, Bounds { origin, size });
    Ok(Picture { image, blank })
}

fn open(
    cx: &mut HeadlessAppContext,
    size: Size<Pixels>,
    build: impl FnOnce(&mut Window, &mut Context<Book>) -> Book,
) -> Result<AnyWindowHandle> {
    let window = cx
        .open_window(size, |window, cx| {
            let book = cx.new(|cx| build(window, cx));
            cx.new(|cx| Root::new(book, window, cx))
        })?
        .into();
    cx.update_window(window, |_, window, cx| window.render_frame(cx))?;
    Ok(window)
}

fn close(cx: &mut HeadlessAppContext, window: AnyWindowHandle) -> Result<()> {
    cx.update_window(window, |_, window, _| window.remove_window())?;
    cx.run_until_parked();
    Ok(())
}

fn shoot(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    pose: Option<Pose>,
) -> Result<RgbaImage> {
    cx.simulate_window_scale_factor_change(window, SCALE);
    settle(cx, window)?;
    if let Some(pose) = pose {
        cx.update_window(window, |_, window, cx| pose(window, cx))?;
        settle(cx, window)?;
    }
    let image = cx.capture_screenshot(window);
    close(cx, window)?;
    image
}

/// Draw until images are loaded and entrances are over.
fn settle(cx: &mut HeadlessAppContext, window: AnyWindowHandle) -> Result<()> {
    for _ in 0..2 {
        cx.update_window(window, |_, window, cx| window.render_frame(cx))?;
        cx.run_until_parked();
        cx.advance_clock(Duration::from_millis(700));
    }
    cx.update_window(window, |_, window, cx| window.render_frame(cx))
}

/// Whether nearly every pixel inside `area` has the same color.
fn is_blank(image: &RgbaImage, area: Bounds<Pixels>) -> bool {
    let edge = |v: Pixels, end: u32| ((f32::from(v) * SCALE).max(0.) as u32).min(end);
    let (width, height) = image.dimensions();
    let (left, right) = (edge(area.left(), width), edge(area.right(), width));
    let (top, bottom) = (edge(area.top(), height), edge(area.bottom(), height));
    let mut counts: HashMap<[u8; 4], usize> = HashMap::new();
    // One pixel per point is plenty.
    for y in (top..bottom).step_by(SCALE as usize) {
        for x in (left..right).step_by(SCALE as usize) {
            *counts.entry(image.get_pixel(x, y).0).or_default() += 1;
        }
    }
    let total: usize = counts.values().sum();
    let most = counts.values().max().copied().unwrap_or(0);
    // Even the sparsest story covers more than this with text.
    (total - most) * 200 < total || total == 0
}
