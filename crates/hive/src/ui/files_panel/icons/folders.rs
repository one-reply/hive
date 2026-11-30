//! Folders whose name says what they hold get their own glyph and color, the way Material Icon
//! Theme does it in VS Code, but drawn with Lucide's folder emblems and the theme palette so they
//! sit next to the Seti file icons in every theme.
use gpui_kit::Hsla;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::theme::ThemeColor;
use hive_core::settings::FileIcons;

/// What a well-known folder name says the folder holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Source,
    App,
    Components,
    Hooks,
    Scripts,
    Tests,
    Docs,
    Packages,
    GitHosting,
    Assets,
    Localization,
    Platform,
    Build,
    Secrets,
    Dependencies,
    Config,
    Temporary,
}

/// Matches like Material Icon Theme: case-insensitively, and also behind one leading `.`, `_` or
/// `-` or wrapped in `__…__`, so `.github`, `_build` and `__tests__` read as their plain names.
pub(super) fn kind(name: &str) -> Option<Kind> {
    let stem = name
        .strip_prefix("__")
        .and_then(|inner| inner.strip_suffix("__"))
        .filter(|inner| !inner.is_empty())
        .or_else(|| name.strip_prefix(['.', '_', '-']))
        .unwrap_or(name);
    Some(match stem.to_ascii_lowercase().as_str() {
        "src" | "srcs" | "source" | "sources" | "code" | "lib" | "libs" => Kind::Source,
        "app" | "application" => Kind::App,
        "component" | "components" | "widget" | "widgets" | "ui" => Kind::Components,
        "hook" | "hooks" | "composable" | "composables" => Kind::Hooks,
        "script" | "scripts" | "xtask" | "tools" | "tooling" => Kind::Scripts,
        "test" | "tests" | "testing" | "spec" | "specs" | "e2e" | "fixtures" | "testdata"
        | "snapshots" => Kind::Tests,
        "doc" | "docs" | "documentation" | "wiki" | "notes" | "guides" => Kind::Docs,
        "crates" | "packages" | "apps" | "services" | "workspaces" => Kind::Packages,
        "github" | "gitlab" | "githooks" | "husky" | "circleci" | "workflows" => Kind::GitHosting,
        "assets" | "public" | "static" | "images" | "img" | "icons" | "media" | "fonts"
        | "resources" => Kind::Assets,
        "i18n" | "l10n" | "locale" | "locales" | "localization" | "localisation" | "lang"
        | "langs" | "language" | "languages" | "translation" | "translations" => Kind::Localization,
        "android" | "ios" | "macos" | "linux" | "windows" => Kind::Platform,
        "dist" | "out" | "output" | "build" | "target" | "release" | "coverage" => Kind::Build,
        "secrets" | "keys" | "certs" | "certificates" | "ssh" | "gnupg" => Kind::Secrets,
        "node_modules" | "vendor" | "third_party" | "third-party" | "deps" | "venv"
        | "bower_components" => Kind::Dependencies,
        "config" | "configs" | "conf" | "settings" | "devcontainer" | "vscode" | "idea" | "zed"
        | "eas" | "claude" | "cursor" | "codex" | "opencode" | "cargo" | "expo" => Kind::Config,
        "tmp" | "temp" | "cache" | "logs" | "log" | "pycache" | "pytest_cache" => Kind::Temporary,
        _ => return None,
    })
}

/// Lucide has no open variants of its emblem folders, so a named folder keeps its emblem while
/// expanded (the chevron shows the state); plain folders open and close as before.
pub(super) fn glyph(kind: Option<Kind>, expanded: bool) -> Lucide {
    let emblem = kind.and_then(|kind| match kind {
        Kind::Source | Kind::Scripts => Some(Lucide::FolderCode),
        Kind::App => Some(Lucide::FolderRoot),
        Kind::Components => Some(Lucide::FolderKanban),
        Kind::Hooks => Some(Lucide::FolderSync),
        Kind::Localization => Some(Lucide::FolderBookmark),
        Kind::Platform => Some(Lucide::FolderDot),
        Kind::Tests => Some(Lucide::FolderCheck),
        Kind::Docs => Some(Lucide::FolderPen),
        Kind::Packages => Some(Lucide::FolderTree),
        Kind::GitHosting => Some(Lucide::FolderGit2),
        Kind::Build => Some(Lucide::FolderOutput),
        Kind::Secrets => Some(Lucide::FolderKey),
        Kind::Dependencies => Some(Lucide::FolderArchive),
        Kind::Config => Some(Lucide::FolderCog),
        Kind::Temporary => Some(Lucide::FolderClock),
        Kind::Assets => None,
    });
    match emblem {
        Some(emblem) => emblem,
        None if expanded => Lucide::FolderOpen,
        None => Lucide::Folder,
    }
}

/// Configuration and scratch folders stay neutral even in color: they are everywhere and say
/// little about the project, so the emblem alone is enough.
pub(super) fn color(kind: Option<Kind>, mode: FileIcons, theme: &ThemeColor) -> Hsla {
    if mode != FileIcons::Colored {
        return theme.muted_foreground;
    }
    match kind {
        Some(Kind::Source | Kind::App) => theme.green,
        Some(Kind::Scripts | Kind::Dependencies | Kind::Components) => theme.yellow,
        Some(Kind::Tests | Kind::Hooks) => theme.cyan,
        Some(Kind::Docs | Kind::Packages | Kind::Platform) => theme.blue,
        Some(Kind::GitHosting | Kind::Assets | Kind::Localization) => theme.magenta,
        Some(Kind::Build | Kind::Secrets) => theme.red,
        Some(Kind::Config | Kind::Temporary) | None => theme.muted_foreground,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::hsla;

    /// A palette where every color is distinct, so a test can tell which one was picked.
    fn palette() -> ThemeColor {
        let mut theme = ThemeColor::default();
        theme.red = hsla(0., 0.7, 0.5, 1.);
        theme.green = hsla(0.33, 0.7, 0.5, 1.);
        theme.blue = hsla(0.6, 0.7, 0.5, 1.);
        theme.yellow = hsla(0.15, 0.7, 0.5, 1.);
        theme.magenta = hsla(0.83, 0.7, 0.5, 1.);
        theme.cyan = hsla(0.5, 0.7, 0.5, 1.);
        theme.muted_foreground = hsla(0., 0., 0.6, 1.);
        theme
    }

    #[test]
    fn matches_folder_names_case_insensitively() {
        assert_eq!(kind("Docs"), Some(Kind::Docs));
        assert_eq!(kind("SRC"), Some(Kind::Source));
        assert_eq!(kind("Node_Modules"), Some(Kind::Dependencies));
    }

    #[test]
    fn matches_material_prefix_variants() {
        assert_eq!(kind(".github"), Some(Kind::GitHosting));
        assert_eq!(kind("_build"), Some(Kind::Build));
        assert_eq!(kind("-src"), Some(Kind::Source));
        assert_eq!(kind("__tests__"), Some(Kind::Tests));
        assert_eq!(kind("__pycache__"), Some(Kind::Temporary));
        assert_eq!(kind(".vscode"), Some(Kind::Config));
        assert_eq!(kind(".cargo"), Some(Kind::Config));
    }

    #[test]
    fn matches_app_project_folder_names() {
        assert_eq!(kind("app"), Some(Kind::App));
        assert_eq!(kind("apps"), Some(Kind::Packages));
        assert_eq!(kind("components"), Some(Kind::Components));
        assert_eq!(kind("UI"), Some(Kind::Components));
        assert_eq!(kind("hooks"), Some(Kind::Hooks));
        assert_eq!(kind(".githooks"), Some(Kind::GitHosting));
        assert_eq!(kind("android"), Some(Kind::Platform));
        assert_eq!(kind("ios"), Some(Kind::Platform));
        assert_eq!(kind("localization"), Some(Kind::Localization));
        assert_eq!(kind("locales"), Some(Kind::Localization));
        assert_eq!(kind(".expo"), Some(Kind::Config));
        assert_eq!(kind(".eas"), Some(Kind::Config));
        assert_eq!(kind(".opencode"), Some(Kind::Config));
    }

    #[test]
    fn leaves_unknown_and_degenerate_names_plain() {
        for name in [
            "artifacts",
            "licenses",
            "packaging",
            "",
            ".",
            "_",
            "__",
            "____",
            "..src",
            "_.src",
            "__src",
            "src-old",
            "source code",
            "eas-hooks",
            "today-tasks",
        ] {
            assert_eq!(kind(name), None, "{name:?}");
        }
    }

    #[test]
    fn emblem_folders_keep_their_glyph_when_expanded() {
        for expanded in [false, true] {
            assert_eq!(glyph(Some(Kind::Tests), expanded), Lucide::FolderCheck);
            assert_eq!(glyph(Some(Kind::GitHosting), expanded), Lucide::FolderGit2);
        }
    }

    #[test]
    fn plain_folders_open_and_close() {
        for kind in [None, Some(Kind::Assets)] {
            assert_eq!(glyph(kind, false), Lucide::Folder);
            assert_eq!(glyph(kind, true), Lucide::FolderOpen);
        }
    }

    #[test]
    fn colored_uses_the_theme_palette() {
        let theme = palette();
        let colored = |kind| color(Some(kind), FileIcons::Colored, &theme);
        assert_eq!(colored(Kind::Source), theme.green);
        assert_eq!(colored(Kind::Tests), theme.cyan);
        assert_eq!(colored(Kind::Docs), theme.blue);
        assert_eq!(colored(Kind::GitHosting), theme.magenta);
        assert_eq!(colored(Kind::Build), theme.red);
        assert_eq!(colored(Kind::Dependencies), theme.yellow);
        assert_eq!(colored(Kind::App), theme.green);
        assert_eq!(colored(Kind::Components), theme.yellow);
        assert_eq!(colored(Kind::Hooks), theme.cyan);
        assert_eq!(colored(Kind::Platform), theme.blue);
        assert_eq!(colored(Kind::Localization), theme.magenta);
    }

    #[test]
    fn neutral_kinds_stay_muted_when_colored() {
        let theme = palette();
        for kind in [None, Some(Kind::Config), Some(Kind::Temporary)] {
            assert_eq!(
                color(kind, FileIcons::Colored, &theme),
                theme.muted_foreground
            );
        }
    }

    #[test]
    fn monochrome_keeps_named_folders_neutral() {
        let theme = palette();
        for kind in [Kind::Source, Kind::Tests, Kind::Build] {
            assert_eq!(
                color(Some(kind), FileIcons::Monochrome, &theme),
                theme.muted_foreground
            );
        }
    }

    /// Every named folder can be told from every other one by glyph and color together.
    #[test]
    fn named_folders_differ_by_glyph_or_color() {
        let theme = palette();
        let kinds = [
            Kind::Source,
            Kind::App,
            Kind::Components,
            Kind::Hooks,
            Kind::Scripts,
            Kind::Tests,
            Kind::Docs,
            Kind::Packages,
            Kind::GitHosting,
            Kind::Assets,
            Kind::Localization,
            Kind::Platform,
            Kind::Build,
            Kind::Secrets,
            Kind::Dependencies,
            Kind::Config,
            Kind::Temporary,
        ];
        let looks: Vec<_> = kinds
            .iter()
            .map(|&kind| {
                (
                    glyph(Some(kind), false),
                    color(Some(kind), FileIcons::Colored, &theme),
                )
            })
            .collect();
        for (ix, look) in looks.iter().enumerate() {
            assert!(
                !looks[ix + 1..].contains(look),
                "{:?} looks like another kind",
                kinds[ix]
            );
        }
        assert!(
            !looks.contains(&(Lucide::Folder, theme.muted_foreground)),
            "a named folder looks like a plain one"
        );
    }
}
