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
    Views,
    Hooks,
    State,
    Api,
    Types,
    Styles,
    Utils,
    Plugins,
    Data,
    Scripts,
    Tests,
    Docs,
    Packages,
    GitHosting,
    Assets,
    Localization,
    Platform,
    Infra,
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
        "src" | "srcs" | "source" | "sources" | "code" | "lib" | "libs" | "library"
        | "libraries" | "core" | "internal" => Kind::Source,
        "app" | "application" => Kind::App,
        "component" | "components" | "widget" | "widgets" | "ui" | "uikit" | "ui-kit"
        | "design-system" | "primitives" | "elements" | "fragments" | "partials" | "modal"
        | "modals" | "dialog" | "dialogs" | "popup" | "popups" | "stories" => Kind::Components,
        "view" | "views" | "screen" | "screens" | "page" | "pages" | "layout" | "layouts"
        | "route" | "routes" | "router" | "routing" | "navigation" | "navigator" | "navigators"
        | "template" | "templates" | "scene" | "scenes" => Kind::Views,
        "hook" | "hooks" | "composable" | "composables" | "mixin" | "mixins" => Kind::Hooks,
        "state" | "states" | "store" | "stores" | "redux" | "context" | "contexts" | "provider"
        | "providers" | "reducer" | "reducers" | "slice" | "slices" | "selector" | "selectors"
        | "saga" | "sagas" | "atom" | "atoms" | "signals" | "mobx" | "zustand" | "recoil"
        | "jotai" | "vuex" | "pinia" | "ngrx" => Kind::State,
        "api" | "apis" | "query" | "queries" | "graphql" | "gql" | "trpc" | "request"
        | "requests" | "http" | "endpoint" | "endpoints" | "rest" | "rpc" | "grpc" | "proto"
        | "protos" | "server" | "servers" | "backend" | "middleware" | "middlewares"
        | "controller" | "controllers" | "handler" | "handlers" | "resolver" | "resolvers"
        | "webhook" | "webhooks" | "socket" | "sockets" | "websocket" | "websockets" => Kind::Api,
        "type" | "types" | "typing" | "typings" | "@types" | "typedefs" | "declarations"
        | "interface" | "interfaces" | "model" | "models" | "entity" | "entities" | "schema"
        | "schemas" | "dto" | "dtos" | "constant" | "constants" | "consts" | "enum" | "enums"
        | "validation" | "validators" => Kind::Types,
        "style" | "styles" | "stylesheet" | "stylesheets" | "theme" | "themes" | "css" | "scss"
        | "sass" | "less" | "stylus" | "design-tokens" => Kind::Styles,
        "util" | "utils" | "utility" | "utilities" | "helper" | "helpers" | "shared" | "common"
        | "misc" => Kind::Utils,
        "plugin" | "plugins" | "extension" | "extensions" | "addon" | "addons" | "add-ons"
        | "integrations" => Kind::Plugins,
        "data" | "dataset" | "datasets" | "db" | "database" | "databases" | "sql" | "migration"
        | "migrations" | "seed" | "seeds" | "seeders" | "repository" | "repositories" | "dao"
        | "prisma" | "drizzle" | "supabase" => Kind::Data,
        "script" | "scripts" | "scripting" | "xtask" | "tools" | "tooling" | "toolkit"
        | "toolbox" | "automation" | "bin" | "cmd" | "cli" | "command" | "commands" => {
            Kind::Scripts
        }
        "test" | "tests" | "testing" | "spec" | "specs" | "e2e" | "integration" | "unit" | "qa"
        | "fixtures" | "testdata" | "snapshots" | "mock" | "mocks" | "stub" | "stubs" | "bench"
        | "benches" | "benchmark" | "benchmarks" | "cypress" | "playwright" | "jest" | "vitest" => {
            Kind::Tests
        }
        "doc" | "docs" | "documentation" | "wiki" | "notes" | "guide" | "guides" | "tutorial"
        | "tutorials" | "manual" | "handbook" | "book" | "adr" | "adrs" | "rfc" | "rfcs"
        | "example" | "examples" | "sample" | "samples" | "demo" | "demos" => Kind::Docs,
        "crates" | "package" | "packages" | "pkg" | "pkgs" | "apps" | "services"
        | "microservices" | "workspaces" | "modules" | "feature" | "features" => Kind::Packages,
        "github" | "gitlab" | "gitea" | "forgejo" | "bitbucket" | "git" | "githooks" | "husky"
        | "circleci" | "buildkite" | "ci" | "workflows" | "changeset" | "changesets" => {
            Kind::GitHosting
        }
        "assets" | "asset" | "public" | "static" | "images" | "image" | "img" | "imgs"
        | "icons" | "icon" | "svg" | "svgs" | "sprites" | "graphics" | "illustrations"
        | "animations" | "lottie" | "media" | "fonts" | "font" | "resources" | "res"
        | "drawable" => Kind::Assets,
        "i18n" | "l10n" | "intl" | "locale" | "locales" | "localization" | "localisation"
        | "lang" | "langs" | "language" | "languages" | "translation" | "translations" => {
            Kind::Localization
        }
        "android" | "ios" | "ipados" | "watchos" | "tvos" | "visionos" | "macos" | "linux"
        | "windows" | "web" | "desktop" | "mobile" | "electron" | "tauri" | "src-tauri" => {
            Kind::Platform
        }
        "infra" | "infrastructure" | "deploy" | "deployment" | "deployments" | "provisioning"
        | "docker" | "dockerfiles" | "k8s" | "kubernetes" | "kustomize" | "helm" | "terraform"
        | "pulumi" | "cdk" | "cloudformation" | "serverless" | "ansible" | "nginx" | "ops"
        | "devops" | "aws" | "gcp" | "azure" | "vercel" | "netlify" | "fly" => Kind::Infra,
        "dist" | "out" | "output" | "outputs" | "build" | "builds" | "target" | "release"
        | "bundle" | "bundles" | "compiled" | "generated" | "gen" | "obj" | "next" | "nuxt"
        | "svelte-kit" | "deriveddata" | "storybook-static" | "coverage" => Kind::Build,
        "secrets" | "secret" | "keys" | "certs" | "cert" | "certificates" | "credentials"
        | "creds" | "pki" | "ssl" | "tls" | "ssh" | "gnupg" => Kind::Secrets,
        "node_modules" | "bower_components" | "jspm_packages" | "vendor" | "vendors"
        | "third_party" | "third-party" | "external" | "externals" | "extern" | "submodules"
        | "deps" | "venv" | "virtualenv" | "site-packages" | "pods" | "carthage" | "yarn"
        | "elm-stuff" => Kind::Dependencies,
        "config" | "configs" | "cfg" | "conf" | "configuration" | "configurations" | "settings"
        | "env" | "envs" | "environment" | "environments" | "devcontainer" | "vscode" | "idea"
        | "fleet" | "zed" | "nvim" | "vim" | "helix" | "storybook" | "eas" | "expo" | "cargo"
        | "claude" | "cursor" | "codex" | "opencode" | "windsurf" | "gemini" | "kiro" | "junie"
        | "trae" | "roo" | "cline" | "aider" | "continue" => Kind::Config,
        "tmp" | "temp" | "temporary" | "cache" | "caches" | "logs" | "log" | "pycache"
        | "pytest_cache" | "mypy_cache" | "ruff_cache" | "parcel-cache" | "sass-cache"
        | "turbo" | "nyc_output" | "backup" | "backups" | "trash" => Kind::Temporary,
        _ => return None,
    })
}

/// Lucide has no open variants of its emblem folders, so a named folder keeps its emblem while
/// expanded (the chevron shows the state); plain folders open and close as before.
pub(super) fn glyph(kind: Option<Kind>, expanded: bool) -> Lucide {
    let emblem = kind.and_then(|kind| match kind {
        Kind::Source | Kind::Scripts | Kind::Types => Some(Lucide::FolderCode),
        Kind::App => Some(Lucide::FolderRoot),
        Kind::Components => Some(Lucide::FolderKanban),
        Kind::Views => Some(Lucide::Folders),
        Kind::Hooks | Kind::State => Some(Lucide::FolderSync),
        Kind::Api => Some(Lucide::FolderSearch),
        Kind::Styles => Some(Lucide::FolderHeart),
        Kind::Utils => Some(Lucide::FolderSymlink),
        Kind::Plugins => Some(Lucide::FolderPlus),
        Kind::Data => Some(Lucide::FolderDown),
        Kind::Infra => Some(Lucide::FolderUp),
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
        Some(Kind::Source | Kind::App | Kind::Views | Kind::Plugins) => theme.green,
        Some(Kind::Scripts | Kind::Dependencies | Kind::Components | Kind::Data) => theme.yellow,
        Some(Kind::Tests | Kind::Hooks | Kind::Utils | Kind::Api) => theme.cyan,
        Some(Kind::Docs | Kind::Packages | Kind::Platform | Kind::Types) => theme.blue,
        Some(Kind::GitHosting | Kind::Assets | Kind::Localization | Kind::Styles | Kind::State) => {
            theme.magenta
        }
        Some(Kind::Build | Kind::Secrets | Kind::Infra) => theme.red,
        Some(Kind::Config | Kind::Temporary) | None => theme.muted_foreground,
    }
}

#[cfg(test)]
mod tests;
