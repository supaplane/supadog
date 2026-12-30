//! supadog palette: graphite panels with a copper accent, following system appearance.

use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::{App, Hsla, Window, WindowAppearance, rgb};

#[derive(Clone, Copy)]
pub struct Palette {
    pub bg: Hsla,
    pub panel: Hsla,
    pub fg: Hsla,
    pub muted: Hsla,
    pub line: Hsla,
    pub accent: Hsla,
    pub on_accent: Hsla,
    pub accent_soft: Hsla,
    pub ok: Hsla,
    pub warn: Hsla,
    pub emergency: Hsla,
}

fn hex(value: u32) -> Hsla {
    rgb(value).into()
}

impl Palette {
    pub fn for_window(window: &Window) -> Self {
        if is_dark(window) {
            Self {
                bg: hex(0x17191c),
                panel: hex(0x1f2226),
                fg: hex(0xedeff2),
                muted: hex(0x9aa3ad),
                line: hex(0x343a41),
                accent: hex(0xe08a4c),
                on_accent: hex(0x241407),
                accent_soft: hex(0x3d2b1a),
                ok: hex(0x7ccf9b),
                warn: hex(0xf2c14e),
                emergency: hex(0xff8a80),
            }
        } else {
            Self {
                bg: hex(0xf7f8f9),
                panel: hex(0xeef0f2),
                fg: hex(0x1c2126),
                muted: hex(0x67727d),
                line: hex(0xdde2e7),
                accent: hex(0xa85a1e),
                on_accent: hex(0xffffff),
                accent_soft: hex(0xf3e3d3),
                ok: hex(0x2e7d52),
                warn: hex(0x9a6b00),
                emergency: hex(0xb3261e),
            }
        }
    }

    pub fn level_color(&self, level: &str) -> Hsla {
        match level {
            "EMERGENCY" => self.emergency,
            "WARN" => self.warn,
            _ => self.ok,
        }
    }
}

fn is_dark(window: &Window) -> bool {
    matches!(
        window.appearance(),
        WindowAppearance::Dark | WindowAppearance::VibrantDark
    )
}

pub fn apply(window: &mut Window, cx: &mut App) {
    let p = Palette::for_window(window);
    let mode = if is_dark(window) {
        ThemeMode::Dark
    } else {
        ThemeMode::Light
    };
    Theme::change(mode, Some(window), cx);
    let theme = Theme::global_mut(cx);
    theme.background = p.bg;
    theme.foreground = p.fg;
    theme.muted_foreground = p.muted;
    theme.border = p.line;
    theme.input = p.line;
    theme.primary = p.accent;
    theme.primary_foreground = p.on_accent;
    theme.ring = p.accent;
    theme.button_primary = p.accent;
    theme.button_primary_foreground = p.on_accent;
    theme.button_primary_hover = p.accent.opacity(0.9);
    theme.button_primary_active = p.accent.opacity(0.8);
    theme.title_bar = p.panel;
    theme.title_bar_border = p.line;
    window.refresh();
}
