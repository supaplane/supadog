//! supadog's components on their own, in every state.
//!
//! `supadog-storybook` opens a window. `--shots <dir>` draws every story in light and dark to PNG
//! files without one, and `--smoke` does the same without writing, failing if a story is blank.
//! `--only <text>` after either keeps the pictures with that text in their name.

mod book;
mod foundations;
mod graphs;
mod parts;
mod shots;

use std::path::PathBuf;
use std::process::ExitCode;

use gpui_kit::prelude::*;
use gpui_kit::*;

use book::Book;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let (args, only) = match args.as_slice() {
        [rest @ .., "--only", only] => (rest, *only),
        all => (all, ""),
    };
    match args {
        [] if only.is_empty() => {
            open();
            ExitCode::SUCCESS
        }
        ["--shots", dir] => shots::run(Some(PathBuf::from(dir)), only),
        ["--smoke"] => shots::run(None, only),
        _ => {
            eprintln!("usage: supadog-storybook [--shots <dir> | --smoke] [--only <text>]");
            ExitCode::from(2)
        }
    }
}

fn open() {
    gpui_kit::application()
        .with_assets(supadog_ui::Assets)
        .run(|cx| {
            gpui_kit::init(cx);
            supadog_ui::init(cx);
            supadog_ui::set_reduce_motion(cx.reduce_motion());
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::centered(None, size(px(1180.), px(780.)), cx)),
                titlebar: Some(TitlebarOptions {
                    title: Some("supadog storybook".into()),
                    ..Default::default()
                }),
                ..Default::default()
            };
            gpui_kit::open_window(options, cx, |window, cx| {
                let dark = supadog_ui::Fold::for_window(window).dark;
                cx.new(|cx| Book::new(dark, window, cx))
            })
            .detach_and_log_err(cx);
            cx.activate(true);
        });
}
