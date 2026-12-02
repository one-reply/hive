//! The status bar's switch for the versions of every package.json.
use super::*;
use crate::ui::key_hint;

/// Key context of a package.json tab, where the versions shortcut applies.
const PACKAGE_MANIFEST_CONTEXT: &str = "PackageManifest";

/// Show or hide the versions in every package.json; off, no registry client runs.
pub(in crate::ui::editor_panel) fn toggle(cx: &mut App) {
    let store = AppState::get(cx).store.clone();
    let mut settings = store.read(cx).state.settings.files.clone();
    settings.package_versions = !settings.package_versions;
    store.update(cx, |store, cx| store.set_files_settings(settings, cx));
}

/// The status bar's switch for the versions, the same one Settings → Editor has.
pub(in crate::ui::editor_panel) fn switch(
    document: &Entity<Document>,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    let shown = document.read(cx).shows_package_versions(cx);
    let hover = Hover::new("package-versions", window, cx);
    Button::new("package-versions")
        .xsmall()
        .cursor_pointer()
        .icon(Lucide::Package)
        .selected(shown)
        .accessibility_label("Dependency versions")
        .tooltip(key_hint::tooltip(
            if shown {
                "Hide dependency versions"
            } else {
                "Show dependency versions"
            },
            &TogglePackageVersions,
            PACKAGE_MANIFEST_CONTEXT,
            window,
        ))
        .on_click(|_, _, cx| toggle(cx))
        .smooth_hover(ButtonLook::Ghost, &hover, cx)
        .debug_selector(|| "status-file-packages".into())
}
