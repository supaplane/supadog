//! supadog desktop: a native GPUI window over the supadog collector/engine.

mod model;
mod theme;
mod ui;

use gpui_kit::component::TitleBar;
use gpui_kit::*;

actions!(
    supadog,
    [
        Refresh,
        ShowHealth,
        ShowWorkloads,
        ShowSessions,
        ShowStuck,
        ShowRemotes,
        ShowDoctor,
        CloseDetail,
        Quit
    ]
);

#[cfg(target_os = "macos")]
macro_rules! primary {
    () => {
        "cmd"
    };
}
#[cfg(not(target_os = "macos"))]
macro_rules! primary {
    () => {
        "ctrl"
    };
}

fn open_main(cx: &mut App) -> Task<Option<(AnyWindowHandle, Entity<ui::Main>)>> {
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(1080.), px(720.)),
            cx,
        ))),
        window_min_size: Some(size(px(760.), px(520.))),
        ..TitleBar::window_options()
    };
    let opening = gpui_kit::open_window(options, cx, |window, cx| {
        cx.new(|cx| ui::Main::new(window, cx))
    });
    cx.spawn(async move |_| {
        opening
            .await
            .inspect_err(|e| eprintln!("could not open the window: {e}"))
            .ok()
    })
}

fn main() {
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(|cx: &mut App| {
            gpui_kit::init(cx);
            cx.bind_keys([
                KeyBinding::new(concat!(primary!(), "-r"), Refresh, None),
                KeyBinding::new(concat!(primary!(), "-1"), ShowHealth, None),
                KeyBinding::new(concat!(primary!(), "-2"), ShowWorkloads, None),
                KeyBinding::new(concat!(primary!(), "-3"), ShowSessions, None),
                KeyBinding::new(concat!(primary!(), "-4"), ShowStuck, None),
                KeyBinding::new(concat!(primary!(), "-5"), ShowRemotes, None),
                KeyBinding::new(concat!(primary!(), "-6"), ShowDoctor, None),
                KeyBinding::new(concat!(primary!(), "-q"), Quit, None),
                KeyBinding::new("escape", CloseDetail, None),
            ]);
            cx.on_action(|_: &Quit, cx| cx.quit());
            let _first = open_main(cx);
            cx.activate(true);
        });
}
