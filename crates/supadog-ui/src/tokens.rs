//! Fold's color tokens, read from the same stylesheet Supaplane ships.

use std::borrow::Cow;
use std::sync::LazyLock;

use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::{App, Hsla, Rgba, Window, WindowAppearance, px, rgb};

use crate::motion;

/// The interface typeface, in weights 400, 500 and 600.
pub const FONT: &str = "Inter";
/// Paths, commands and logs, in weights 400 and 500.
pub const MONO: &str = "JetBrains Mono";

const TOKENS: &str = include_str!("../tokens/fold-tokens.css");

static DARK: LazyLock<Fold> = LazyLock::new(|| Fold::from_tokens(true));
static LIGHT: LazyLock<Fold> = LazyLock::new(|| Fold::from_tokens(false));

#[derive(Clone, Copy, Debug)]
pub struct Fold {
    pub dark: bool,
    /// Behind everything.
    pub app: Hsla,
    /// Sidebar, cards, dialogs.
    pub panel: Hsla,
    /// Chips and secondary buttons on a panel.
    pub elevated: Hsla,
    /// Wells: graphs, meters, code.
    pub inset: Hsla,
    pub hairline: Hsla,
    pub subtle_border: Hsla,
    pub control_border: Hsla,
    pub focus: Hsla,
    pub text: Hsla,
    pub secondary: Hsla,
    pub muted: Hsla,
    pub subtle: Hsla,
    pub accent: Hsla,
    pub accent_hover: Hsla,
    pub on_accent: Hsla,
    pub hover: Hsla,
    pub selected: Hsla,
    pub success_text: Hsla,
    pub error_text: Hsla,
    pub error_bg: Hsla,
    /// Amber: happening now, or needs a look.
    pub live: Hsla,
    /// Green: finished, healthy.
    pub landed: Hsla,
    /// Red: broken.
    pub crashed: Hsla,
    pub disabled_bg: Hsla,
    pub disabled_text: Hsla,
    pub overlay: Hsla,
    /// History on graphs and meters. Ink, so amber and red keep their meaning.
    pub ink: Hsla,
    /// Unlit graph cells on a well: measured, but below this height.
    pub cell: Hsla,
    /// Unlit meter cells on a panel.
    pub track: Hsla,
}

impl Fold {
    pub fn dark() -> Self {
        *DARK
    }

    pub fn light() -> Self {
        *LIGHT
    }

    pub fn for_window(window: &Window) -> Self {
        if is_dark(window) { *DARK } else { *LIGHT }
    }

    /// The dot color for supadog's health levels.
    /// Tones for the parts of a whole, strongest first. The label beside each says what it is.
    pub fn tone(&self, index: usize) -> Hsla {
        let strength = [0.92, 0.62, 0.4, 0.24];
        self.text.opacity(strength[index.min(strength.len() - 1)])
    }

    pub fn level(&self, level: &str) -> Hsla {
        match level {
            "EMERGENCY" => self.crashed,
            "WARN" => self.live,
            "OK" => self.landed,
            _ => self.muted,
        }
    }

    fn from_tokens(dark: bool) -> Self {
        let base = TOKENS.split('}').next().unwrap_or_default();
        let light = TOKENS
            .split_once("[data-theme=\"light\"] {")
            .and_then(|(_, block)| block.split('}').next())
            .unwrap_or_default();
        let raw = |name: &str| {
            let value = (!dark)
                .then(|| declaration(light, name))
                .flatten()
                .or_else(|| declaration(base, name))
                .unwrap_or_else(|| panic!("Fold token {name}"));
            let value = match value
                .strip_prefix("var(--fold-")
                .and_then(|v| v.strip_suffix(')'))
            {
                Some(alias) => declaration(base, alias).expect("Fold token alias"),
                None => value,
            };
            rgb(u32::from_str_radix(value.trim_start_matches('#'), 16).expect("Fold hex color"))
        };
        let color = |name: &str| -> Hsla { raw(name).into() };
        let (panel, inset, text, accent, error) = (
            raw("bg-panel"),
            raw("bg-inset"),
            raw("text-primary"),
            raw("accent"),
            raw("state-error"),
        );
        Self {
            dark,
            app: color("bg-app"),
            panel: panel.into(),
            elevated: color("bg-elevated"),
            inset: inset.into(),
            hairline: color("border-hairline"),
            subtle_border: color("border-subtle"),
            control_border: color("border-control"),
            focus: color("border-focus"),
            text: text.into(),
            secondary: color("text-secondary"),
            muted: color("text-muted"),
            subtle: color("text-subtle"),
            accent: accent.into(),
            accent_hover: color("accent-hover"),
            on_accent: color("text-on-accent"),
            hover: mix(panel, text, 0.06),
            selected: mix(panel, accent, 0.09),
            success_text: color("text-success"),
            error_text: color("text-error"),
            error_bg: mix(panel, error, 0.08),
            live: color("state-live"),
            landed: color("state-landed"),
            crashed: error.into(),
            disabled_bg: color("bg-disabled"),
            disabled_text: color("text-disabled"),
            overlay: color("ink").opacity(0.48),
            ink: color("text-muted"),
            cell: mix(inset, panel, 0.55),
            // Light enough that green, Fold's palest state color, still stands out on it.
            track: if dark {
                mix(panel, text, 0.09)
            } else {
                mix(panel, inset, 0.36)
            },
        }
    }
}

fn declaration<'a>(block: &'a str, name: &str) -> Option<&'a str> {
    block.lines().find_map(|line| {
        let (key, value) = line.trim().strip_prefix("--fold-")?.split_once(':')?;
        (key == name).then(|| value.trim().trim_end_matches(';'))
    })
}

fn mix(base: Rgba, over: Rgba, amount: f32) -> Hsla {
    let blend = |a: f32, b: f32| a + (b - a) * amount;
    Rgba {
        r: blend(base.r, over.r),
        g: blend(base.g, over.g),
        b: blend(base.b, over.b),
        a: 1.,
    }
    .into()
}

fn is_dark(window: &Window) -> bool {
    matches!(
        window.appearance(),
        WindowAppearance::Dark | WindowAppearance::VibrantDark
    )
}

/// Call once at startup, after `gpui_kit::init`. Registers Fold's typefaces.
pub fn init(cx: &mut App) {
    let fonts = crate::assets::FONTS.map(Cow::Borrowed).to_vec();
    if let Err(error) = cx.text_system().add_fonts(fonts) {
        // The app still works in the system typeface.
        eprintln!("supadog: could not load its typefaces: {error}");
    }
}

/// Bring the component library's controls in line with Fold, in the window's appearance.
pub fn apply(window: &mut Window, cx: &mut App) {
    apply_fold(Fold::for_window(window), window, cx);
}

/// The same for a theme chosen by hand, whatever the system uses.
pub fn apply_fold(f: Fold, window: &mut Window, cx: &mut App) {
    let mode = if f.dark {
        ThemeMode::Dark
    } else {
        ThemeMode::Light
    };
    Theme::change(mode, Some(window), cx);
    Theme::update(cx, |theme| colors(theme, f));
    // The danger button is its border and label. Its fill is separate from its color.
    Theme::update(cx, |theme| {
        theme.tokens.button_danger.background = f.elevated.into();
    });
    window.refresh();
}

fn colors(theme: &mut Theme, f: Fold) {
    let lift = |amount: f32| mix(f.elevated.into(), f.text.into(), amount);
    let clear = f.text.opacity(0.);

    theme.radius = px(8.);
    theme.radius_lg = px(12.);
    theme.font_family = FONT.into();
    theme.font_size = px(13.);
    theme.mono_font_family = MONO.into();
    theme.mono_font_size = px(12.);
    theme.motion.duration_fast = motion::CONTROL;
    theme.motion.duration_normal = motion::ENTER;
    theme.motion.easing_enter = motion::ease_out();

    let c = &mut theme.colors;
    c.background = f.panel;
    c.foreground = f.text;
    c.border = f.hairline;
    c.input = f.control_border;
    c.ring = f.focus;
    c.caret = f.accent;
    c.selection = f.accent.opacity(0.28);
    c.overlay = f.overlay;
    c.muted = f.inset;
    c.muted_foreground = f.subtle;
    // The library halves this in dark mode for ghost buttons.
    c.accent = f.text.opacity(if f.dark { 0.14 } else { 0.07 });
    c.accent_foreground = f.text;
    c.popover = f.elevated;
    c.popover_foreground = f.text;
    c.group_box = f.panel;
    c.group_box_foreground = f.text;
    c.accordion = f.panel;
    c.link = f.accent;
    c.link_hover = f.accent_hover;
    c.link_active = f.accent_hover;

    c.primary = f.accent;
    c.primary_hover = f.accent_hover;
    c.primary_active = f.accent_hover;
    c.primary_foreground = f.on_accent;
    c.button_primary = f.accent;
    c.button_primary_hover = f.accent_hover;
    c.button_primary_active = f.accent_hover;
    c.button_primary_foreground = f.on_accent;

    c.button = f.elevated;
    c.button_hover = lift(0.08);
    c.button_active = lift(0.14);
    c.button_foreground = f.text;
    c.secondary = f.elevated;
    c.secondary_hover = lift(0.08);
    c.secondary_active = f.selected;
    c.secondary_foreground = f.text;
    c.button_secondary = f.elevated;
    c.button_secondary_hover = lift(0.08);
    c.button_secondary_active = lift(0.14);
    c.button_secondary_foreground = f.text;

    c.danger = f.error_text;
    c.danger_hover = f.error_text;
    c.danger_active = f.error_text;
    c.danger_foreground = f.panel;
    c.button_danger = f.error_text;
    c.button_danger_hover = f.error_bg;
    c.button_danger_active = mix(f.panel.into(), f.crashed.into(), 0.16);
    c.button_danger_foreground = f.error_text;

    c.success = f.success_text;
    c.success_hover = f.success_text;
    c.success_active = f.success_text;
    c.success_foreground = f.panel;
    c.warning = f.live;
    c.warning_hover = f.accent_hover;
    c.warning_active = f.accent_hover;
    c.warning_foreground = f.on_accent;
    c.info = f.secondary;
    c.info_hover = f.text;
    c.info_active = f.text;
    c.info_foreground = f.panel;

    c.switch = f.control_border;
    c.switch_thumb = f.on_accent;
    c.slider_bar = f.accent;
    c.slider_thumb = f.panel;
    c.progress_bar = f.ink;
    c.skeleton = f.track;
    c.scrollbar = clear;
    c.scrollbar_thumb = f.muted.opacity(0.4);
    c.scrollbar_thumb_hover = f.muted.opacity(0.7);
    c.drag_border = f.focus;
    c.drop_target = f.selected;

    c.list = f.panel;
    c.list_even = f.panel;
    c.list_head = f.panel;
    c.list_hover = f.hover;
    c.list_active = f.selected;
    c.list_active_border = f.accent;
    c.table = f.panel;
    c.table_even = f.panel;
    c.table_head = f.panel;
    c.table_head_foreground = f.muted;
    c.table_foot = f.panel;
    c.table_foot_foreground = f.muted;
    c.table_hover = f.hover;
    c.table_active = f.selected;
    c.table_active_border = f.accent;
    c.table_row_border = f.subtle_border;
    c.tab = clear;
    c.tab_active = f.elevated;
    c.tab_active_foreground = f.text;
    c.tab_bar = f.panel;
    c.tab_bar_segmented = f.inset;
    c.tab_foreground = f.muted;
    c.sidebar = f.panel;
    c.sidebar_accent = f.selected;
    c.sidebar_accent_foreground = f.text;
    c.sidebar_border = f.hairline;
    c.sidebar_foreground = f.text;
    c.sidebar_primary = f.accent;
    c.sidebar_primary_foreground = f.on_accent;
    c.title_bar = f.panel;
    c.title_bar_border = f.hairline;
    c.status_bar = f.panel;
    c.status_bar_border = f.hairline;
    c.window_border = f.hairline;
    c.description_list_label = f.panel;
    c.description_list_label_foreground = f.muted;

    c.chart_1 = f.ink;
    c.chart_2 = f.live;
    c.chart_3 = f.landed;
    c.chart_4 = f.crashed;
    c.chart_5 = f.subtle;
    c.chart_grid = f.hairline;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn luminance(color: Hsla) -> f32 {
        let c = Rgba::from(color);
        let linear = |v: f32| {
            if v <= 0.040_45 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(c.r) + 0.7152 * linear(c.g) + 0.0722 * linear(c.b)
    }

    #[track_caller]
    fn at_least(ratio: f32, over: Hsla, under: Hsla, what: &str) {
        let (a, b) = (luminance(over), luminance(under));
        let got = (a.max(b) + 0.05) / (a.min(b) + 0.05);
        assert!(got >= ratio, "{what}: {got:.2} is under {ratio}");
    }

    /// Every color in the stylesheet, read the way the app reads it.
    #[test]
    fn every_token_parses_in_both_themes() {
        assert!(Fold::dark().dark && !Fold::light().dark);
        assert_eq!(Fold::dark().accent, rgb(0xe8b33d).into());
        assert_eq!(Fold::light().accent, rgb(0x8c6110).into());
        assert_ne!(Fold::dark().subtle, Fold::light().subtle);
    }

    #[test]
    fn text_is_readable_where_it_is_used() {
        for f in [Fold::dark(), Fold::light()] {
            let on = |what: &str| format!("{what}, dark: {}", f.dark);
            for ground in [f.app, f.panel, f.elevated, f.inset] {
                for text in [f.text, f.secondary, f.muted, f.subtle] {
                    at_least(4.5, text, ground, &on("text"));
                }
            }
            for ground in [f.hover, f.selected] {
                for text in [f.text, f.secondary, f.muted] {
                    at_least(4.5, text, ground, &on("text on a row"));
                }
            }
            at_least(4.5, f.on_accent, f.accent, &on("primary button"));
            at_least(
                4.5,
                f.on_accent,
                f.accent_hover,
                &on("primary button, hovered"),
            );
            at_least(4.5, f.error_text, f.elevated, &on("danger button"));
            at_least(4.5, f.error_text, f.error_bg, &on("danger button, hovered"));
            at_least(4.5, f.error_text, f.panel, &on("error"));
            at_least(4.5, f.success_text, f.panel, &on("success"));
            at_least(4.5, f.disabled_text, f.disabled_bg, &on("disabled"));
            at_least(4.5, f.secondary, f.track, &on("letter tile"));
        }
    }

    #[test]
    fn shapes_that_carry_meaning_stand_out() {
        for f in [Fold::dark(), Fold::light()] {
            let on = |what: &str| format!("{what}, dark: {}", f.dark);
            for ground in [f.app, f.panel, f.elevated, f.inset] {
                at_least(3., f.control_border, ground, &on("control border"));
                at_least(3., f.focus, ground, &on("focus ring"));
            }
            for lit in [f.ink, f.live, f.crashed] {
                at_least(3., lit, f.inset, &on("graph cell on its well"));
                at_least(3., lit, f.cell, &on("graph cell beside an unlit one"));
            }
            for lit in [f.ink, f.live, f.landed, f.crashed] {
                at_least(3., lit, f.track, &on("meter"));
                at_least(3., lit, f.panel, &on("dot on a panel"));
                at_least(3., lit, f.elevated, &on("dot on a chip"));
            }
        }
    }
}
