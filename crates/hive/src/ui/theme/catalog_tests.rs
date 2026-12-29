use super::*;
use gpui_kit::component::theme::{Theme, try_parse_color};
use std::rc::Rc;

#[test]
fn bundled_palettes_have_valid_colors_and_expected_modes() {
    for (name, mode, source) in SOURCES {
        let definition = parse(source, mode).unwrap();
        assert_eq!(definition.config.name, name);
        assert_eq!(definition.config.mode, mode);
        let raw: serde_json::Value = serde_json::from_str(source).unwrap();
        let known = serde_json::to_value(&definition.config.colors).unwrap();
        for (key, value) in raw["colors"].as_object().unwrap() {
            assert!(known.get(key).is_some(), "{name}: unknown color {key}");
            assert!(
                try_parse_color(value.as_str().unwrap()).is_ok(),
                "{name}: {key}"
            );
        }
        let known_highlight = serde_json::to_value(&definition.config.highlight).unwrap();
        for key in raw["highlight"].as_object().unwrap().keys() {
            assert!(
                known_highlight.get(key).is_some(),
                "{name}: unknown highlight role {key}"
            );
        }
        let mut theme = Theme::default();
        theme.apply_config(&Rc::new(definition.config));
        assert_eq!(definition.terminal.background, theme.background, "{name}");
        assert_eq!(definition.terminal.foreground, theme.foreground, "{name}");
        assert_ne!(
            definition.terminal.background,
            definition.terminal.foreground
        );
        assert_eq!(definition.terminal.ansi.len(), 16);
    }
    for choice in LightTheme::ALL {
        assert_eq!(light(choice).config.name, choice.label());
    }
    for choice in DarkTheme::ALL {
        assert_eq!(dark(choice).config.name, choice.label());
    }
}

#[test]
fn switching_palettes_leaves_no_colors_from_the_previous_theme() {
    for before in THEMES.iter() {
        for after in THEMES.iter() {
            let mut changed = Theme::default();
            changed.apply_config(&Rc::new(before.config.clone()));
            changed.apply_config(&Rc::new(after.config.clone()));
            let mut fresh = Theme::default();
            fresh.apply_config(&Rc::new(after.config.clone()));
            assert_eq!(changed.colors, fresh.colors);
            assert_eq!(changed.highlight_theme, fresh.highlight_theme);
            assert_eq!(changed.theme_name(), &after.config.name);
        }
    }
}

#[test]
fn hive_palettes_keep_stock_roles_and_distinct_jsx_colors() {
    for definition in [light(LightTheme::Hive), dark(DarkTheme::Hive)] {
        let style = definition.config.highlight.as_ref().unwrap();
        let stock = stock_highlight(definition.config.mode);
        assert_eq!(
            style.syntax.style("link_uri"),
            stock.style.syntax.style("link_uri")
        );
        assert_eq!(style.editor_invisible, stock.style.editor_invisible);
        if definition.config.mode.is_dark() {
            assert_eq!(
                style.editor_background,
                Some(definition.terminal.background)
            );
            assert_eq!(
                style.editor_foreground,
                Some(definition.terminal.foreground)
            );
        } else {
            assert_eq!(style.editor_background, stock.style.editor_background);
        }
        let roles = [
            "type",
            "tag",
            "attribute",
            "function",
            "keyword",
            "property",
            "string",
            "constant",
            "operator",
            "punctuation.bracket",
            "variable",
        ];
        let colors: Vec<_> = roles
            .iter()
            .map(|name| style.syntax.style(name).and_then(|style| style.color))
            .collect();
        for (ix, color) in colors.iter().enumerate() {
            assert!(color.is_some(), "{} has no color", roles[ix]);
            assert!(
                !colors[..ix].contains(color),
                "{} repeats an earlier color",
                roles[ix]
            );
        }
    }
}

// Unset roles fall back to unrelated ones (primary text to `foreground`), which once left
// white-on-white primary buttons.
#[test]
fn every_palette_keeps_primary_text_visible() {
    for (name, theme) in resolved() {
        assert!(
            contrast(theme.button_primary, theme.button_primary_foreground) >= 3.,
            "{name}: primary button text"
        );
    }
}

#[test]
fn malformed_and_truncated_palettes_fail_without_panicking() {
    for source in ["", "{", "null", "[]", "{}", r#"{"terminal":{"ansi":[]}}"#] {
        assert!(parse(source, ThemeMode::Light).is_err());
    }
    let source = SOURCES[0].2.replace("#ffffff", "invalid-color");
    assert!(parse(&source, ThemeMode::Light).is_err());
}

#[test]
fn carbon_keeps_text_and_focus_readable_on_work_and_selected_surfaces() {
    let carbon = dark(DarkTheme::Hive);
    assert!(std::ptr::eq(carbon, named("Carbon").unwrap()));
    assert!(named("Hive Dark").is_none());
    let mut theme = Theme::default();
    theme.apply_config(&Rc::new(carbon.config.clone()));
    // Menus and commands highlight with accent, searchable lists use list_active.
    for selected in [theme.accent, theme.list_active] {
        assert!(contrast(theme.popover, selected) >= 1.18);
        assert!(contrast(theme.list_hover, selected) >= 1.08);
    }
    assert!(contrast(theme.accent_foreground, theme.accent) >= 4.5);
    let style = &theme.highlight_theme.style;
    for background in [
        theme.title_bar,
        theme.sidebar,
        theme.background,
        theme.secondary,
        theme.popover,
        theme.accent,
        theme.list_hover,
        theme.list_active,
        theme.tab_active,
        style.editor_active_line.unwrap(),
        style.diff_added_background.unwrap(),
        style.diff_removed_background.unwrap(),
    ] {
        for ink in [
            theme.foreground,
            theme.muted_foreground,
            theme.secondary_foreground,
            theme.success,
            theme.danger,
            theme.warning,
            style.editor_line_number.unwrap(),
        ] {
            assert!(
                contrast(ink, background) >= 4.5,
                "{ink:?} on {background:?}"
            );
        }
        assert!(contrast(theme.ring, background) >= 3.);
    }
    for track in [theme.switch, theme.primary] {
        assert!(contrast(theme.switch_thumb, track) >= 3.);
        assert!(contrast(track, theme.group_box) >= 3.);
        assert!(contrast(track, theme.sidebar) >= 3.);
    }
    for surface in [
        theme.sidebar,
        theme.background,
        theme.group_box,
        theme.popover,
    ] {
        let idle = surface.blend(theme.button);
        let hover = surface.blend(theme.button_hover);
        let pressed = surface.blend(theme.button_active);
        assert!(surface.l < idle.l && idle.l < hover.l && hover.l < pressed.l);
        assert!(contrast(theme.muted_foreground, idle) >= 4.5);
        assert!(contrast(theme.ring, idle) >= 3.);
        for fill in [idle, hover, pressed] {
            assert!(contrast(theme.button_foreground, fill) >= 4.5);
        }
    }
    for background in [
        theme.button_primary,
        theme.button_primary_hover,
        theme.button_primary_active,
    ] {
        assert!(contrast(theme.button_primary_foreground, background) >= 4.5);
    }
}
