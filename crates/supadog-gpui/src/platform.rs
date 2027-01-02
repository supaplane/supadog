//! The few things GPUI has no API for: hiding one window, finding the menu-bar item, accessibility
//! settings, sounds, asking another app to quit, and local time.

use gpui_kit::Window;

/// Take a window off the screen without closing it. `Window::activate_window` brings it back.
#[cfg(target_os = "macos")]
pub fn hide_window(window: &Window) {
    use objc2_app_kit::NSView;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    // `Window` also has an inherent `window_handle`, so name the trait.
    if let Ok(handle) = HasWindowHandle::window_handle(window)
        && let RawWindowHandle::AppKit(handle) = handle.as_raw()
    {
        // SAFETY: GPUI hands out a pointer to its live NSView, and this runs on the main thread
        // while the window is borrowed, so the view outlives this reference.
        let view: &NSView = unsafe { handle.ns_view.cast::<NSView>().as_ref() };
        if let Some(window) = view.window() {
            window.orderOut(None);
        }
    }
}

#[cfg(not(target_os = "macos"))]
pub fn hide_window(window: &Window) {
    window.minimize_window();
}

/// The point under the menu-bar item where its popover belongs.
#[derive(Clone, Copy, Debug)]
pub struct Anchor {
    /// The system's number for the display.
    pub display: u32,
    /// Middle and bottom edge of the item, from the display's top left corner.
    pub x: f32,
    pub y: f32,
}

#[cfg(target_os = "macos")]
pub fn tray_anchor(tray: &tray_icon::TrayIcon) -> Option<Anchor> {
    use objc2::MainThreadMarker;
    use objc2_foundation::{NSNumber, ns_string};

    let item = tray.ns_status_item()?;
    let window = item.button(MainThreadMarker::new()?)?.window()?;
    let screen = window.screen()?;
    let (item, area) = (window.frame(), screen.frame());
    let number = screen
        .deviceDescription()
        .objectForKey(ns_string!("NSScreenNumber"))?
        .downcast::<NSNumber>()
        .ok()?;
    Some(Anchor {
        display: number.as_u32(),
        x: (item.origin.x + item.size.width / 2.0 - area.origin.x) as f32,
        // AppKit measures up from the bottom.
        y: (area.origin.y + area.size.height - item.origin.y) as f32,
    })
}

#[cfg(not(target_os = "macos"))]
pub fn tray_anchor(_: &tray_icon::TrayIcon) -> Option<Anchor> {
    None
}

/// The user's "Reduce motion" accessibility setting.
#[cfg(target_os = "macos")]
pub fn reduce_motion() -> bool {
    objc2_app_kit::NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion()
}

#[cfg(not(target_os = "macos"))]
pub fn reduce_motion() -> bool {
    false
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Sound {
    /// Something was cleaned.
    Done,
    /// This machine just became critical.
    Alert,
}

/// Play a short sound at a modest volume. Call it on the main thread.
#[cfg(target_os = "macos")]
pub fn play(sound: Sound) {
    use objc2::{AnyThread, rc::Retained};
    use objc2_app_kit::NSSound;
    use objc2_foundation::NSData;
    use std::cell::RefCell;

    thread_local! {
        // Keeps the sound alive until it has finished.
        static PLAYING: RefCell<Option<Retained<NSSound>>> = const { RefCell::new(None) };
    }
    let Some(player) = NSSound::initWithData(NSSound::alloc(), &NSData::with_bytes(sound.bytes()))
    else {
        return;
    };
    player.setVolume(0.5);
    player.play();
    PLAYING.set(Some(player));
}

#[cfg(not(target_os = "macos"))]
pub fn play(sound: Sound) {
    let _ = sound.bytes();
}

impl Sound {
    fn bytes(self) -> &'static [u8] {
        match self {
            Self::Done => include_bytes!("../assets/sounds/done.wav"),
            Self::Alert => include_bytes!("../assets/sounds/alert.wav"),
        }
    }
}

#[cfg(target_os = "macos")]
mod tray {
    use std::cell::{OnceCell, RefCell};

    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, NSObject};
    use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
    use objc2_app_kit::{NSMenu, NSStatusItem};
    use tray_icon::TrayIcon;
    use tray_icon::menu::{ContextMenu, Menu};

    struct Kept {
        item: Retained<NSStatusItem>,
        menu: Menu,
        /// The button only holds a weak reference to it.
        _target: Retained<Target>,
    }

    thread_local! {
        static KEPT: RefCell<Option<Kept>> = const { RefCell::new(None) };
        static PRESS: OnceCell<Box<dyn Fn()>> = const { OnceCell::new() };
    }

    define_class!(
        // SAFETY: NSObject has no subclassing requirements, and this does not implement Drop.
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[ivars = ()]
        struct Target;

        impl Target {
            /// The item was pressed without a pointer, for example by VoiceOver.
            #[unsafe(method(pressed:))]
            fn pressed(&self, _: Option<&AnyObject>) {
                PRESS.with(|press| {
                    if let Some(press) = press.get() {
                        press();
                    }
                });
            }
        }
    );

    impl Target {
        fn new(main: MainThreadMarker) -> Retained<Self> {
            let this = Self::alloc(main).set_ivars(());
            // SAFETY: the signature of NSObject's init.
            unsafe { msg_send![super(this), init] }
        }
    }

    pub fn keep_tray_menu(tray: &TrayIcon, menu: Menu) {
        let (Some(item), Some(main)) = (tray.ns_status_item(), MainThreadMarker::new()) else {
            return;
        };
        let target = Target::new(main);
        if let Some(button) = item.button(main) {
            // SAFETY: the target is kept as long as the item, and has this method.
            unsafe {
                button.setTarget(Some(&target));
                button.setAction(Some(sel!(pressed:)));
            }
        }
        KEPT.set(Some(Kept {
            item,
            menu,
            _target: target,
        }));
    }

    pub fn on_tray_press(press: impl Fn() + 'static) {
        PRESS.with(|kept| {
            let _ = kept.set(Box::new(press));
        });
    }

    /// Show the menu under the item and return when it closes.
    pub fn open_tray_menu() {
        let Some(main) = MainThreadMarker::new() else {
            return;
        };
        let Some((item, menu)) = KEPT.with_borrow(|kept| {
            let kept = kept.as_ref()?;
            // SAFETY: muda returns its live NSMenu, which `kept.menu` owns.
            let menu = unsafe { Retained::retain(kept.menu.ns_menu().cast::<NSMenu>()) }?;
            Some((kept.item.clone(), menu))
        }) else {
            return;
        };
        item.setMenu(Some(&menu));
        if let Some(button) = item.button(main) {
            // SAFETY: a plain click with no sender.
            unsafe { button.performClick(None) };
            button.highlight(false);
        }
        item.setMenu(None);
    }
}
#[cfg(target_os = "macos")]
pub use tray::{keep_tray_menu, on_tray_press, open_tray_menu};

/// Open the folder this is in, with it selected.
pub fn show_in_finder(path: &str) {
    #[cfg(target_os = "macos")]
    let mut open = {
        let mut open = std::process::Command::new("/usr/bin/open");
        open.arg("-R").arg(path);
        open
    };
    #[cfg(not(target_os = "macos"))]
    let mut open = {
        let mut open = std::process::Command::new("xdg-open");
        open.arg(
            std::path::Path::new(path)
                .parent()
                .unwrap_or(std::path::Path::new("/")),
        );
        open
    };
    // Wait elsewhere, so the finished process does not linger.
    std::thread::spawn(move || open.status());
}

/// Ask an app to quit the way ⌘Q does, so it can still offer to save. Returns whether the request
/// was delivered.
#[cfg(target_os = "macos")]
pub fn quit_app(pid: i32) -> bool {
    objc2_app_kit::NSRunningApplication::runningApplicationWithProcessIdentifier(pid)
        .is_some_and(|app| app.terminate())
}

#[cfg(not(target_os = "macos"))]
pub fn quit_app(_: i32) -> bool {
    false
}

pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// `HH:MM` in the user's time zone.
pub fn clock(epoch: i64) -> String {
    let (hour, minute, _) = local_time(epoch);
    format!("{hour:02}:{minute:02}")
}

/// `HH:MM:SS` in the user's time zone.
pub fn clock_seconds(epoch: i64) -> String {
    let (hour, minute, second) = local_time(epoch);
    format!("{hour:02}:{minute:02}:{second:02}")
}

/// "Thu", in the user's time zone.
pub fn weekday(epoch: i64) -> &'static str {
    DAYS[day_number(epoch).rem_euclid(7) as usize].split_at(3).0
}

/// "today", "yesterday" or "Thursday". Only for the last week.
pub fn day(epoch: i64, now: i64) -> String {
    match day_number(now) - day_number(epoch) {
        0 => "today".into(),
        1 => "yesterday".into(),
        _ => DAYS[day_number(epoch).rem_euclid(7) as usize].into(),
    }
}

/// From the day the Unix epoch fell on.
const DAYS: [&str; 7] = [
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
];

/// Days since the epoch on the user's calendar.
fn day_number(epoch: i64) -> i64 {
    (epoch + zone_offset(epoch)).div_euclid(86_400)
}

#[cfg(unix)]
fn zone_offset(epoch: i64) -> i64 {
    local_tm(epoch).tm_gmtoff
}

#[cfg(not(unix))]
fn zone_offset(_: i64) -> i64 {
    0
}

#[cfg(unix)]
fn local_time(epoch: i64) -> (i32, i32, i32) {
    let tm = local_tm(epoch);
    (tm.tm_hour, tm.tm_min, tm.tm_sec)
}

#[cfg(unix)]
fn local_tm(epoch: i64) -> libc::tm {
    let time = epoch as libc::time_t;
    // SAFETY: `tm` is plain data that is valid when zeroed, and `localtime_r` only writes to the
    // struct it is given.
    unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&time, &mut tm);
        tm
    }
}

#[cfg(not(unix))]
fn local_time(epoch: i64) -> (i32, i32, i32) {
    let seconds = epoch.rem_euclid(86_400) as i32;
    (seconds / 3600, seconds / 60 % 60, seconds % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_follow_the_calendar_and_not_the_clock() {
        let noon = 1_798_761_600 - zone_offset(1_798_761_600);
        // 2027-01-01 was a Friday.
        assert_eq!((weekday(noon), clock(noon).as_str()), ("Fri", "00:00"));
        assert_eq!(day(noon, noon + 3600), "today");
        assert_eq!(day(noon - 60, noon), "yesterday");
        assert_eq!(day(noon - 86_460, noon), "Wednesday");
    }
}
