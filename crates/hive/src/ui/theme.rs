//! Applies the appearance settings (theme, fonts, scrollbars) to the global `Theme`, which every
//! window reads, so a change in the settings window shows up everywhere at once.

use gpui_kit::component::scroll::ScrollbarMode;
use gpui_kit::component::theme::{Theme, ThemeMode};
use gpui_kit::*;
use hive_core::settings::{DarkTheme, LightTheme, Scrollbars, Settings, ThemeChoice};
use std::rc::Rc;

use crate::app::AppState;

pub(crate) mod catalog;

pub(super) const SELECTED_BACKGROUND_OPACITY: f32 = 0.09;
pub(super) const SELECTED_BORDER_OPACITY: f32 = 0.14;
/// Tint behind matched text. Strong enough to scan a long result list at a glance.
const MATCH_HIGHLIGHT_OPACITY: f32 = 0.4;

/// Keep the theme's hue and saturation, moving lightness only as far as needed on this surface.
/// Pass the actual opaque background after compositing any selection or hover tint.
pub(crate) fn readable(ink: Hsla, background: Hsla) -> Hsla {
    const MIN_CONTRAST: f32 = 4.5;
    if catalog::contrast(background.blend(ink), background) >= MIN_CONTRAST {
        return ink;
    }
    let opaque = Hsla { a: 1., ..ink };
    if ink.a < 1. && catalog::contrast(opaque, background) >= MIN_CONTRAST {
        return opaque;
    }
    let mut visible = Hsla {
        l: if catalog::contrast(black(), background) >= MIN_CONTRAST {
            0.
        } else {
            1.
        },
        ..opaque
    };
    let mut faint = ink.l;
    // Eight bisections give one step of 8-bit lightness.
    for _ in 0..8 {
        let candidate = Hsla {
            l: (faint + visible.l) / 2.,
            ..visible
        };
        if catalog::contrast(candidate, background) >= MIN_CONTRAST {
            visible = candidate;
        } else {
            faint = candidate.l;
        }
    }
    visible
}

/// How matched text is drawn in file names, content results and search excerpts: the
/// editors' yellow find-match marker, because a primary-colored tint is barely visible where
/// primary is close to the foreground (dark themes).
pub(crate) fn match_highlight(cx: &App) -> HighlightStyle {
    let theme = gpui_kit::component::ActiveTheme::theme(cx);
    HighlightStyle {
        color: Some(theme.foreground),
        background_color: Some(theme.yellow.opacity(MATCH_HIGHLIGHT_OPACITY)),
        font_weight: Some(FontWeight::SEMIBOLD),
        ..Default::default()
    }
}

/// What `apply` last wrote to the global theme; other settings changes skip the reload.
#[derive(Clone, PartialEq)]
struct Appearance {
    theme: ThemeChoice,
    light_theme: LightTheme,
    dark_theme: DarkTheme,
    ui_font_size: f32,
    terminal_font_size: f32,
    ui_font_family: Option<SharedString>,
    code_font_family: Option<SharedString>,
    scrollbars: Scrollbars,
}

impl From<&Settings> for Appearance {
    fn from(settings: &Settings) -> Self {
        Self {
            theme: settings.theme,
            light_theme: settings.light_theme(),
            dark_theme: settings.dark_theme(),
            ui_font_size: settings.ui_font_size(),
            terminal_font_size: settings.terminal_font_size(),
            ui_font_family: settings.ui_font_family().map(SharedString::new),
            code_font_family: settings.code_font_family().map(SharedString::new),
            scrollbars: settings.scrollbars,
        }
    }
}

impl Appearance {
    fn palette(&self, system: ThemeMode) -> &'static catalog::Definition {
        if resolved_mode(self.theme, system).is_dark() {
            catalog::dark(self.dark_theme)
        } else {
            catalog::light(self.light_theme)
        }
    }
}

/// Applies the stored appearance now and again whenever it changes.
pub fn init(cx: &mut App) {
    let store = AppState::get(cx).store.clone();
    let mut applied = Appearance::from(&store.read(cx).state.settings);
    apply(&applied, None, cx);
    cx.observe(&store, move |store, cx| {
        let appearance = Appearance::from(&store.read(cx).state.settings);
        if appearance != applied {
            apply(&appearance, None, cx);
            applied = appearance;
        }
    })
    .detach();
}

/// Follows the OS light/dark switch while the theme is `System`.
pub fn sync_system_appearance(window: &mut Window, cx: &mut App) {
    let appearance = Appearance::from(&AppState::get(cx).store.read(cx).state.settings);
    if appearance.theme == ThemeChoice::System {
        apply(&appearance, Some(window), cx);
    }
}

fn apply(appearance: &Appearance, window: Option<&mut Window>, cx: &mut App) {
    let system = window
        .as_ref()
        .map(|window| window.appearance())
        .unwrap_or_else(|| cx.window_appearance());
    let definition = appearance.palette(system.into());
    let config = Rc::new(definition.config.clone());
    Theme::update(cx, |theme| theme.apply_config(&config));
    hive_core::terminal::set_palette(reported_palette(&definition.terminal()));
    // A theme reload keeps the previous families, so the defaults are written back explicitly;
    // the theme then swaps an uninstalled default monospace family for an installed one.
    let defaults = Theme::default();
    let font_family = appearance
        .ui_font_family
        .clone()
        .unwrap_or(defaults.font_family);
    let mono_font_family = appearance
        .code_font_family
        .clone()
        .unwrap_or(defaults.mono_font_family);
    // User typography wins over palette defaults; `font_size` is every window's rem.
    Theme::update(cx, |theme| {
        theme.font_size = px(appearance.ui_font_size);
        theme.mono_font_size = px(appearance.terminal_font_size);
        theme.font_family = font_family;
        theme.mono_font_family = mono_font_family;
    });
    apply_scrollbars(appearance.scrollbars, cx);
}

/// What a terminal tells a program that asks for its colors: the colors it draws with.
fn reported_palette(palette: &catalog::TerminalPalette) -> hive_core::terminal::Palette {
    hive_core::terminal::Palette {
        foreground: to_rgb(palette.foreground),
        background: to_rgb(palette.background),
        cursor: to_rgb(palette.cursor),
        ansi: palette.ansi.map(to_rgb),
    }
}

fn to_rgb(color: Hsla) -> hive_core::terminal::Rgb {
    let color = Rgba::from(color);
    let byte = |channel: f32| (channel.clamp(0., 1.) * 255.).round() as u8;
    hive_core::terminal::Rgb {
        r: byte(color.r),
        g: byte(color.g),
        b: byte(color.b),
    }
}

fn apply_scrollbars(scrollbars: Scrollbars, cx: &mut App) {
    match scrollbar_mode(scrollbars) {
        Some(mode) => Theme::set_scrollbar_mode(mode, cx),
        None => Theme::sync_scrollbar_appearance(cx),
    }
}

/// The fixed mode for `scrollbars`, or `None` to follow macOS.
fn scrollbar_mode(scrollbars: Scrollbars) -> Option<ScrollbarMode> {
    match scrollbars {
        Scrollbars::System => None,
        Scrollbars::Scrolling => Some(ScrollbarMode::Scrolling),
        Scrollbars::Hover => Some(ScrollbarMode::Hover),
        Scrollbars::Always => Some(ScrollbarMode::Always),
    }
}

fn resolved_mode(theme: ThemeChoice, system: ThemeMode) -> ThemeMode {
    match theme {
        ThemeChoice::System => system,
        ThemeChoice::Light => ThemeMode::Light,
        ThemeChoice::Dark => ThemeMode::Dark,
    }
}

pub(crate) fn terminal_palette(cx: &App) -> catalog::TerminalPalette {
    let theme = Theme::global(cx);
    catalog::named(theme.theme_name())
        .unwrap_or_else(|| {
            if theme.is_dark() {
                catalog::dark(DarkTheme::Hive)
            } else {
                catalog::light(LightTheme::Hive)
            }
        })
        .terminal()
}

#[cfg(test)]
mod tests {
    use super::{Appearance, catalog, readable, reported_palette, resolved_mode};
    use gpui_kit::component::theme::ThemeMode;
    use hive_core::settings::{DarkTheme, LightTheme, Settings, ThemeChoice};

    #[test]
    fn session_text_keeps_its_hue_and_contrast_in_every_palette() {
        for (name, theme) in catalog::resolved() {
            for surface in [
                theme.title_bar,
                theme.title_bar.blend(theme.list_active),
                theme.tab_active,
                theme.tab_active.blend(theme.button_active),
                theme.secondary,
                theme.sidebar,
                theme.background,
            ] {
                for ink in [
                    theme.tab_active_foreground,
                    theme.secondary_foreground,
                    theme.muted_foreground,
                    theme.ring,
                    theme.warning,
                    theme.danger,
                    theme.foreground.opacity(0.2),
                ] {
                    let text = readable(ink, surface);
                    assert_eq!((text.h, text.s), (ink.h, ink.s));
                    assert!(
                        catalog::contrast(surface.blend(text), surface) >= 4.5,
                        "{name}"
                    );
                    if catalog::contrast(surface.blend(ink), surface) >= 4.5 {
                        assert_eq!(text, ink, "{name}");
                    } else if catalog::contrast(ink, surface) >= 4.5 {
                        assert_eq!(text.l, ink.l, "{name}");
                    }
                }
            }
        }
    }

    #[test]
    fn only_system_follows_the_os_appearance() {
        for system in [ThemeMode::Light, ThemeMode::Dark] {
            assert_eq!(resolved_mode(ThemeChoice::System, system), system);
            assert_eq!(resolved_mode(ThemeChoice::Light, system), ThemeMode::Light);
            assert_eq!(resolved_mode(ThemeChoice::Dark, system), ThemeMode::Dark);
        }
    }

    #[test]
    fn system_switches_the_editor_and_terminal_together_without_changing_user_choices() {
        let mut settings = Settings::default();
        settings.set_light_theme(LightTheme::One);
        let appearance = Appearance::from(&settings);
        let mut theme = gpui_kit::component::theme::Theme::default();
        for (mode, name) in [
            (ThemeMode::Light, "One Light"),
            (ThemeMode::Dark, "Carbon"),
            (ThemeMode::Light, "One Light"),
        ] {
            let palette = appearance.palette(mode);
            theme.apply_config(&std::rc::Rc::new(palette.config.clone()));
            assert_eq!(palette.config.name, name);
            assert_eq!(theme.background, palette.terminal().background);
            assert_eq!(theme.foreground, palette.terminal().foreground);
        }
        assert_eq!(appearance.theme, ThemeChoice::System);
        assert!(appearance == Appearance::from(&settings));
    }

    #[test]
    fn appearance_observer_tracks_both_palette_choices() {
        let mut settings = Settings::default();
        let original = Appearance::from(&settings);
        settings.set_light_theme(LightTheme::One);
        assert!(Appearance::from(&settings) != original);
        settings.set_light_theme(LightTheme::Hive);
        settings.set_dark_theme(DarkTheme::Dracula);
        assert!(Appearance::from(&settings) != original);
    }

    #[test]
    fn a_program_asking_for_terminal_colors_hears_the_theme_hex_values() {
        let reported = reported_palette(&catalog::dark(DarkTheme::Hive).terminal());
        let rgb = |r, g, b| hive_core::terminal::Rgb { r, g, b };
        assert_eq!(reported.background, rgb(0x15, 0x15, 0x16));
        assert_eq!(reported.foreground, rgb(0xe5, 0xe5, 0xe6));
        assert_eq!(reported.cursor, reported.foreground);
        assert_eq!(reported.ansi[1], rgb(0xe0, 0x55, 0x61));
        assert_eq!(reported.ansi[12], rgb(0x4d, 0xc4, 0xff));
    }
}
