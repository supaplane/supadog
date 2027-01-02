//! supadog desktop: a native window and menu-bar item over the supadog watchdog.

mod data;
mod model;
mod platform;
mod shell;
#[cfg(feature = "shots")]
mod shots;
mod ui;

use std::time::Duration;

use futures::StreamExt;
use futures::channel::mpsc::UnboundedSender;
use gpui_kit::component::input;
use gpui_kit::*;

use crate::model::Page;
use crate::shell::{Command, Shell};

actions!(
    supadog,
    [
        Refresh,
        CleanUpNow,
        CloseDetail,
        CloseWindow,
        Hide,
        Minimize,
        Quit
    ]
);

/// Open the page at this position in [`Page::ALL`].
#[derive(Clone, PartialEq, Action)]
#[action(namespace = supadog, no_json)]
pub struct OpenPage(pub usize);

/// The menu-bar item, kept where any window can update it.
pub struct Tray(pub Shell);
impl Global for Tray {}

/// Sends a command to the app from anywhere, such as the popover.
pub struct Commands(pub UnboundedSender<Command>);
impl Global for Commands {}

pub fn send(command: Command, cx: &App) {
    if let Some(commands) = cx.try_global::<Commands>() {
        let _ = commands.0.unbounded_send(command);
    }
}

/// A shortcut with ⌘ on macOS and Ctrl elsewhere.
macro_rules! main_key {
    ($rest:literal) => {
        if cfg!(target_os = "macos") {
            concat!("cmd-", $rest)
        } else {
            concat!("ctrl-", $rest)
        }
    };
}

/// Shortcuts for the first nine pages, in sidebar order. Settings has ⌘, instead.
const PAGE_KEYS: [&str; Page::ALL.len() - 1] = [
    main_key!("1"),
    main_key!("2"),
    main_key!("3"),
    main_key!("4"),
    main_key!("5"),
    main_key!("6"),
    main_key!("7"),
    main_key!("8"),
    main_key!("9"),
];

fn shortcuts() -> Vec<KeyBinding> {
    let settings = OpenPage(Page::Settings.digit() - 1);
    PAGE_KEYS
        .iter()
        .enumerate()
        .map(|(i, keys)| KeyBinding::new(keys, OpenPage(i), None))
        .chain([
            KeyBinding::new(main_key!(","), settings, None),
            KeyBinding::new(main_key!("r"), Refresh, None),
            KeyBinding::new(main_key!("shift-k"), CleanUpNow, None),
            KeyBinding::new(main_key!("w"), CloseWindow, None),
            KeyBinding::new(main_key!("m"), Minimize, None),
            KeyBinding::new(main_key!("h"), Hide, None),
            KeyBinding::new(main_key!("q"), Quit, None),
            KeyBinding::new("escape", CloseDetail, None),
        ])
        .collect()
}

type MainWindow = (AnyWindowHandle, WeakEntity<ui::Main>);

fn open_main(cx: &mut App) -> Task<Option<MainWindow>> {
    let bounds = Bounds::centered(None, size(px(1080.), px(760.)), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(size(px(880.), px(560.))),
        titlebar: Some(TitlebarOptions {
            title: Some("supadog".into()),
            appears_transparent: true,
            traffic_light_position: Some(point(px(20.), px(20.))),
        }),
        ..Default::default()
    };
    let opening = gpui_kit::open_window(options, cx, |window, cx| {
        cx.new(|cx| ui::Main::new(window, cx))
    });
    cx.spawn(async move |_| {
        opening
            .await
            .inspect_err(|e| eprintln!("could not open the window: {e}"))
            .ok()
            .map(|(handle, entity)| (handle, entity.downgrade()))
    })
}

fn set_app_menus(cx: &mut App) {
    let pages = Page::ALL
        .iter()
        .enumerate()
        .map(|(i, page)| MenuItem::action(page.label(), OpenPage(i)));
    cx.set_menus([
        Menu::new("supadog").items([
            MenuItem::action("Settings…", OpenPage(Page::Settings.digit() - 1)),
            MenuItem::separator(),
            MenuItem::action("Hide supadog", Hide),
            MenuItem::separator(),
            MenuItem::action("Quit supadog", Quit),
        ]),
        Menu::new("Edit").items([
            MenuItem::os_action("Undo", input::Undo, OsAction::Undo),
            MenuItem::os_action("Redo", input::Redo, OsAction::Redo),
            MenuItem::separator(),
            MenuItem::os_action("Cut", input::Cut, OsAction::Cut),
            MenuItem::os_action("Copy", input::Copy, OsAction::Copy),
            MenuItem::os_action("Paste", input::Paste, OsAction::Paste),
            MenuItem::os_action("Select All", input::SelectAll, OsAction::SelectAll),
        ]),
        Menu::new("View").items(
            pages
                .chain([
                    MenuItem::separator(),
                    MenuItem::action("Clean Up Now…", CleanUpNow),
                    MenuItem::action("Check Again", Refresh),
                ])
                .collect::<Vec<_>>(),
        ),
        Menu::new("Window").items([
            MenuItem::action("Minimize", Minimize),
            MenuItem::action("Close", CloseWindow),
        ]),
    ]);
}

/// Bring the window forward, opening a new one if it is gone.
async fn show_main(main: &mut Option<MainWindow>, cx: &mut AsyncApp) {
    let alive = main.as_ref().is_some_and(|(handle, _)| {
        handle
            .update(cx, |_, window, _| window.activate_window())
            .is_ok()
    });
    if !alive {
        *main = cx.update(open_main).await;
    }
    with_main(main, cx, |view, _, cx| view.shown(cx));
    cx.update(|cx| cx.activate(true));
}

/// Open the popover under the menu-bar item, or close it.
async fn toggle_popover(
    main: &Option<MainWindow>,
    popover: &mut Option<AnyWindowHandle>,
    cx: &mut AsyncApp,
) {
    if let Some(open) = popover.take()
        && open
            .update(cx, |_, window, _| window.remove_window())
            .is_ok()
    {
        return;
    }
    let Some(main) = main.as_ref().and_then(|(_, view)| view.upgrade()) else {
        return;
    };
    // The click that lands on the item first takes focus from an open popover, which closes it.
    // Without this it would open again at once.
    let just_closed = cx.read_entity(&main, |main, _| {
        main.mini_closed
            .is_some_and(|at| at.elapsed() < Duration::from_millis(250))
    });
    if just_closed {
        return;
    }
    let opening = cx.update(|cx| open_popover(main, cx));
    *popover = opening.await;
}

fn open_popover(main: Entity<ui::Main>, cx: &mut App) -> Task<Option<AnyWindowHandle>> {
    let anchor = cx.global::<Tray>().0.anchor();
    let display = anchor.map(|a| DisplayId::new(a.display as u64));
    let wide = display
        .and_then(|id| cx.find_display(id))
        .or_else(|| cx.primary_display())
        .map_or(px(1440.), |d| d.bounds().size.width);
    let (width, height) = (px(ui::mini::WIDTH), px(ui::mini::HEIGHT));
    let (x, y) = anchor.map_or((wide, px(24.)), |a| (px(a.x), px(a.y)));
    let margin = px(8.);
    let left = (x - width / 2.).min(wide - width - margin).max(margin);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
            point(left, y + px(6.)),
            size(width, height),
        ))),
        display_id: display,
        titlebar: None,
        kind: WindowKind::PopUp,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        window_background: WindowBackgroundAppearance::Transparent,
        ..Default::default()
    };
    let opening = gpui_kit::open_window(options, cx, move |window, cx| {
        cx.new(|cx| ui::Mini::new(main, window, cx))
    });
    cx.spawn(async move |_| {
        opening
            .await
            .inspect_err(|e| eprintln!("could not open the popover: {e}"))
            .ok()
            .map(|(handle, _)| handle)
    })
}

fn main() {
    #[cfg(feature = "shots")]
    if let Some(folder) = shots::requested() {
        std::process::exit(shots::draw(&folder));
    }
    let app = gpui_kit::application()
        .with_assets(supadog_ui::Assets)
        .with_quit_mode(QuitMode::Explicit);
    // From the Dock, or opening the app again while its window is hidden.
    app.on_reopen(|cx| send(Command::Open, cx));
    app.run(|cx: &mut App| {
        gpui_kit::init(cx);
        supadog_ui::init(cx);
        supadog_ui::set_reduce_motion(platform::reduce_motion());
        cx.bind_keys(shortcuts());
        cx.on_action(|_: &Quit, cx| cx.quit());
        cx.on_action(|_: &Hide, cx| cx.hide());
        set_app_menus(cx);

        let (sender, mut commands) = futures::channel::mpsc::unbounded();
        shell::listen(sender.clone());
        cx.set_global(Commands(sender));
        let shell = Shell::new();
        // Without a menu-bar item there is no way back to a closed window, so closing it quits.
        if !shell.is_visible() {
            cx.set_quit_mode(QuitMode::LastWindowClosed);
        }
        cx.set_global(Tray(shell));

        let first = open_main(cx);
        cx.activate(true);
        cx.spawn(async move |cx| {
            let mut main = first.await;
            let mut popover = None;
            while let Some(command) = commands.next().await {
                match command {
                    Command::Popover => toggle_popover(&main, &mut popover, cx).await,
                    Command::Quit => {
                        cx.update(|cx| cx.quit());
                        return;
                    }
                    Command::Refresh => {
                        let sent = main.as_ref().is_some_and(|(_, view)| {
                            view.update(cx, |view, cx| view.refresh(cx)).is_ok()
                        });
                        if !sent {
                            show_main(&mut main, cx).await;
                        }
                    }
                    Command::Open => show_main(&mut main, cx).await,
                    Command::Show(page) => {
                        show_main(&mut main, cx).await;
                        with_main(&main, cx, move |view, window, cx| {
                            view.open_page(page, window, cx)
                        });
                    }
                    Command::Look(stat) => {
                        show_main(&mut main, cx).await;
                        with_main(&main, cx, move |view, window, cx| {
                            view.open_stat(stat, window, cx)
                        });
                    }
                    Command::CleanUp => {
                        show_main(&mut main, cx).await;
                        with_main(&main, cx, |view, window, cx| {
                            view.confirm_clean_ready(window, cx)
                        });
                    }
                }
            }
        })
        .detach();
    });
}

fn with_main(
    main: &Option<MainWindow>,
    cx: &mut AsyncApp,
    f: impl FnOnce(&mut ui::Main, &mut Window, &mut Context<ui::Main>) + 'static,
) {
    if let Some((handle, view)) = main
        && let Some(view) = view.upgrade()
    {
        let _ = handle.update(cx, |_, window, cx| {
            view.update(cx, |view, cx| f(view, window, cx));
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    /// GPUI panics on a shortcut it cannot read, which would stop the app from opening.
    #[test]
    fn every_shortcut_can_be_read() {
        assert_eq!(shortcuts().len(), Page::ALL.len() + 7);
    }
}
