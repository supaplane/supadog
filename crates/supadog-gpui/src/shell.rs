//! The menu-bar item: health at a glance. A click opens the popover, a right click the full menu.

use futures::channel::mpsc::UnboundedSender;
use tray_icon::menu::{IsMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use crate::model::{Page, Stat, TraySummary};
use crate::platform::{self, Anchor};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Command {
    /// Open the popover, or close it.
    Popover,
    Open,
    Show(Page),
    /// A closer look at one reading.
    Look(Stat),
    CleanUp,
    Refresh,
    Quit,
}

const COMMANDS: [(&str, Command); 9] = [
    ("open", Command::Open),
    ("clean", Command::CleanUp),
    ("programs", Command::Show(Page::Programs)),
    ("chats", Command::Show(Page::Chats)),
    ("services", Command::Show(Page::Services)),
    ("activity", Command::Show(Page::Activity)),
    ("settings", Command::Show(Page::Settings)),
    ("refresh", Command::Refresh),
    ("quit", Command::Quit),
];

/// The command a clicked menu item stands for.
pub fn command_for(id: &str) -> Option<Command> {
    COMMANDS.iter().find(|(k, _)| *k == id).map(|(_, c)| *c)
}

/// Menu text treats `&` as a shortcut marker, so a literal one has to be doubled.
fn menu_text(text: &str) -> String {
    text.replace('&', "&&")
}

fn item(id: &str, text: &str, enabled: bool) -> MenuItem {
    MenuItem::with_id(id, menu_text(text), enabled, None)
}

/// A submenu whose rows change with each refresh. Every row opens the same page.
struct LiveList {
    menu: Submenu,
    id: &'static str,
    empty: &'static str,
    shown: Vec<String>,
}

impl LiveList {
    fn new(id: &'static str, title: &str, empty: &'static str) -> Self {
        let menu = Submenu::new(menu_text(title), true);
        let _ = menu.append(&item(id, empty, false));
        Self {
            menu,
            id,
            empty,
            shown: Vec::new(),
        }
    }

    fn update(&mut self, rows: &[String]) {
        if self.shown == rows {
            return;
        }
        self.shown = rows.to_vec();
        while self.menu.remove_at(0).is_some() {}
        if rows.is_empty() {
            let _ = self.menu.append(&item(self.id, self.empty, false));
        }
        for row in rows {
            let _ = self.menu.append(&item(self.id, row, true));
        }
    }
}

/// The menu-bar item, if there is one. Dropping it removes the icon.
#[derive(Default)]
pub struct Shell(Option<Item>);

struct Item {
    tray: TrayIcon,
    status: MenuItem,
    detail: MenuItem,
    clean: MenuItem,
    top: LiveList,
    chats: LiveList,
    containers: LiveList,
    title: String,
    level: String,
    alert: bool,
}

impl Shell {
    /// Must run on the main thread inside `Application::run`.
    pub fn new() -> Self {
        if std::env::var_os("SUPADOG_NO_TRAY").is_some() {
            return Self::default();
        }
        let start = TraySummary::default();
        let status = item("open", &start.status_line(), true);
        let detail = item("open", "", false);
        let clean = item("clean", &start.clean_label(), false);
        let top = LiveList::new("programs", "Using the Most Memory", "Nothing yet");
        let chats = LiveList::new("chats", "Chats", "No chats running");
        let containers = LiveList::new("services", "Docker", "No containers");
        let menu = Menu::new();
        let line = PredefinedMenuItem::separator;
        let rows: [&dyn IsMenuItem; 15] = [
            &status,
            &detail,
            &line(),
            &clean,
            &line(),
            &top.menu,
            &chats.menu,
            &containers.menu,
            &line(),
            &item("open", "Open supadog", true),
            &item("activity", "Activity", true),
            &item("settings", "Settings…", true),
            &line(),
            &item("refresh", "Check Again", true),
            &item("quit", "Quit supadog", true),
        ];
        let _ = menu.append_items(&rows);
        let tray = level_icon("", false).and_then(|icon| {
            let builder = TrayIconBuilder::new()
                .with_icon(icon)
                .with_icon_as_template(true)
                .with_tooltip(start.tooltip());
            // macOS opens an attached menu on every click, so there it is only shown on request.
            #[cfg(not(target_os = "macos"))]
            let builder = builder.with_menu(Box::new(menu.clone()));
            builder
                .build()
                .inspect_err(|e| eprintln!("menu-bar item unavailable: {e}"))
                .ok()
        });
        #[cfg(target_os = "macos")]
        if let Some(tray) = &tray {
            platform::keep_tray_menu(tray, menu);
        }
        Self(tray.map(|tray| Item {
            tray,
            status,
            detail,
            clean,
            top,
            chats,
            containers,
            title: String::new(),
            level: String::new(),
            alert: false,
        }))
    }

    pub fn is_visible(&self) -> bool {
        self.0.is_some()
    }

    /// Where a popover under the item goes.
    pub fn anchor(&self) -> Option<Anchor> {
        platform::tray_anchor(&self.0.as_ref()?.tray)
    }

    pub fn update(&mut self, summary: &TraySummary) {
        let Some(item) = &mut self.0 else {
            return;
        };
        item.status.set_text(menu_text(&summary.status_line()));
        item.detail.set_text(menu_text(&summary.detail_line()));
        item.clean.set_text(menu_text(&summary.clean_label()));
        item.clean.set_enabled(summary.ready.unwrap_or(0) > 0);
        item.top.update(&summary.top);
        item.chats.update(&summary.chats);
        item.containers.update(&summary.containers);
        let _ = item.tray.set_tooltip(Some(summary.tooltip()));
        let alert = summary.alert();
        if item.level != summary.level || item.alert != alert {
            (item.level, item.alert) = (summary.level.clone(), alert);
            // A template icon follows the menu bar's own color. Only trouble gets one of its own.
            let _ = item
                .tray
                .set_icon_with_as_template(level_icon(&item.level, alert), !summary.trouble());
        }
        self.update_title(summary);
    }

    /// Only the text beside the icon, which can change every couple of seconds.
    pub fn update_title(&mut self, summary: &TraySummary) {
        let title = summary.title();
        if let Some(item) = self.0.as_mut().filter(|item| item.title != title) {
            item.tray.set_title(Some(&title));
            item.title = title;
        }
    }
}

/// 22 points at 2x.
const ICON_SIZE: u32 = 44;

/// The ear is up while there is something to do.
fn level_icon(level: &str, alert: bool) -> Option<Icon> {
    let color = match level {
        "EMERGENCY" => [232, 72, 64],
        "WARN" => [240, 158, 32],
        // The system recolors a template icon, so only its shape counts.
        _ => [0, 0, 0],
    };
    Icon::from_rgba(
        supadog_ui::logo_rgba(ICON_SIZE, color, alert),
        ICON_SIZE,
        ICON_SIZE,
    )
    .ok()
}

/// Send menu choices and clicks on the item to the app's own task, so nothing has to poll.
pub fn listen(sender: UnboundedSender<Command>) {
    let menu = sender.clone();
    MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
        if let Some(command) = command_for(event.id.as_ref()) {
            let _ = menu.unbounded_send(command);
        }
    }));
    #[cfg(target_os = "macos")]
    {
        let sender = sender.clone();
        platform::on_tray_press(move || {
            let _ = sender.unbounded_send(Command::Popover);
        });
    }
    TrayIconEvent::set_event_handler(Some(move |event| {
        if let TrayIconEvent::Click {
            button,
            button_state: MouseButtonState::Up,
            ..
        } = event
        {
            match button {
                MouseButton::Left => {
                    let _ = sender.unbounded_send(Command::Popover);
                }
                // Called by AppKit on the main thread, outside of any GPUI update, so the app
                // keeps running while the menu is open.
                #[cfg(target_os = "macos")]
                MouseButton::Right => platform::open_tray_menu(),
                _ => {}
            }
        }
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_menu_id_has_a_command() {
        assert_eq!(command_for("clean"), Some(Command::CleanUp));
        assert_eq!(command_for("chats"), Some(Command::Show(Page::Chats)));
        assert_eq!(command_for("nope"), None);
        assert_eq!(menu_text("Docker & Services"), "Docker && Services");
    }
}
