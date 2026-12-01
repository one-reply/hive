use super::*;
use gpui_kit::hsla;

const ALL_KINDS: [Kind; 26] = [
    Kind::Source,
    Kind::App,
    Kind::Components,
    Kind::Views,
    Kind::Hooks,
    Kind::State,
    Kind::Api,
    Kind::Types,
    Kind::Styles,
    Kind::Utils,
    Kind::Plugins,
    Kind::Data,
    Kind::Scripts,
    Kind::Tests,
    Kind::Docs,
    Kind::Packages,
    Kind::GitHosting,
    Kind::Assets,
    Kind::Localization,
    Kind::Platform,
    Kind::Infra,
    Kind::Build,
    Kind::Secrets,
    Kind::Dependencies,
    Kind::Config,
    Kind::Temporary,
];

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

fn assert_kinds(cases: &[(&str, Kind)]) {
    for &(name, expected) in cases {
        assert_eq!(kind(name), Some(expected), "{name:?}");
    }
}

#[test]
fn matches_folder_names_case_insensitively() {
    assert_eq!(kind("Docs"), Some(Kind::Docs));
    assert_eq!(kind("SRC"), Some(Kind::Source));
    assert_eq!(kind("Node_Modules"), Some(Kind::Dependencies));
    assert_eq!(kind("DerivedData"), Some(Kind::Build));
    assert_eq!(kind("Pods"), Some(Kind::Dependencies));
}

#[test]
fn matches_material_prefix_variants() {
    assert_kinds(&[
        (".github", Kind::GitHosting),
        ("_build", Kind::Build),
        ("-src", Kind::Source),
        ("__tests__", Kind::Tests),
        ("__mocks__", Kind::Tests),
        ("__pycache__", Kind::Temporary),
        (".vscode", Kind::Config),
        (".cargo", Kind::Config),
        (".next", Kind::Build),
        (".turbo", Kind::Temporary),
        (".storybook", Kind::Config),
        (".terraform", Kind::Infra),
        ("@types", Kind::Types),
    ]);
}

#[test]
fn matches_app_project_folder_names() {
    assert_kinds(&[
        ("app", Kind::App),
        ("apps", Kind::Packages),
        ("components", Kind::Components),
        ("UI", Kind::Components),
        ("hooks", Kind::Hooks),
        (".githooks", Kind::GitHosting),
        ("android", Kind::Platform),
        ("ios", Kind::Platform),
        ("localization", Kind::Localization),
        ("locales", Kind::Localization),
        (".expo", Kind::Config),
        (".eas", Kind::Config),
        (".opencode", Kind::Config),
    ]);
}

/// The top-level folders of an Expo / React Native app that used to stay plain.
#[test]
fn matches_frontend_architecture_folder_names() {
    assert_kinds(&[
        ("modals", Kind::Components),
        ("screens", Kind::Views),
        ("pages", Kind::Views),
        ("navigation", Kind::Views),
        ("providers", Kind::State),
        ("redux", Kind::State),
        ("store", Kind::State),
        ("query", Kind::Api),
        ("api", Kind::Api),
        ("types", Kind::Types),
        ("models", Kind::Types),
        ("theme", Kind::Styles),
        ("styles", Kind::Styles),
        ("utils", Kind::Utils),
        ("helpers", Kind::Utils),
        ("shared", Kind::Utils),
        ("plugins", Kind::Plugins),
    ]);
}

#[test]
fn matches_backend_infrastructure_and_tooling_names() {
    assert_kinds(&[
        ("controllers", Kind::Api),
        ("middleware", Kind::Api),
        ("migrations", Kind::Data),
        ("db", Kind::Data),
        ("prisma", Kind::Data),
        ("docker", Kind::Infra),
        ("k8s", Kind::Infra),
        ("deploy", Kind::Infra),
        ("benches", Kind::Tests),
        ("bin", Kind::Scripts),
        ("examples", Kind::Docs),
        ("src-tauri", Kind::Platform),
        ("generated", Kind::Build),
        ("credentials", Kind::Secrets),
    ]);
}

/// A test suite folder and a folder of third-party integrations differ by one letter.
#[test]
fn integration_tests_and_integrations_are_different_kinds() {
    assert_eq!(kind("integration"), Some(Kind::Tests));
    assert_eq!(kind("integrations"), Some(Kind::Plugins));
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

/// Domain folders say what the product is about, not what the code is: a `screens/audios`
/// folder holds screens, so media names that could be either stay plain.
#[test]
fn leaves_domain_folder_names_plain() {
    for name in [
        "session",
        "tech-debt",
        "articles",
        "audios",
        "videos",
        "journal",
        "profile",
    ] {
        assert_eq!(kind(name), None, "{name:?}");
    }
}

#[test]
fn emblem_folders_keep_their_glyph_when_expanded() {
    for kind in ALL_KINDS.into_iter().filter(|&kind| kind != Kind::Assets) {
        assert_eq!(
            glyph(Some(kind), true),
            glyph(Some(kind), false),
            "{kind:?}"
        );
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
    assert_eq!(colored(Kind::Views), theme.green);
    assert_eq!(colored(Kind::Plugins), theme.green);
    assert_eq!(colored(Kind::Components), theme.yellow);
    assert_eq!(colored(Kind::Data), theme.yellow);
    assert_eq!(colored(Kind::Tests), theme.cyan);
    assert_eq!(colored(Kind::Utils), theme.cyan);
    assert_eq!(colored(Kind::Api), theme.cyan);
    assert_eq!(colored(Kind::Docs), theme.blue);
    assert_eq!(colored(Kind::Types), theme.blue);
    assert_eq!(colored(Kind::Localization), theme.magenta);
    assert_eq!(colored(Kind::Styles), theme.magenta);
    assert_eq!(colored(Kind::State), theme.magenta);
    assert_eq!(colored(Kind::Build), theme.red);
    assert_eq!(colored(Kind::Infra), theme.red);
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
    for kind in ALL_KINDS {
        assert_eq!(
            color(Some(kind), FileIcons::Monochrome, &theme),
            theme.muted_foreground,
            "{kind:?}"
        );
    }
}

/// Every named folder can be told from every other one by glyph and color together.
#[test]
fn named_folders_differ_by_glyph_or_color() {
    let theme = palette();
    let looks: Vec<_> = ALL_KINDS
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
            ALL_KINDS[ix]
        );
    }
    assert!(
        !looks.contains(&(Lucide::Folder, theme.muted_foreground)),
        "a named folder looks like a plain one"
    );
}
