//! One project's page: what it is on top, then how the sidebar shows it (name, color and
//! badge), and removing it from Hive.

mod badge;
mod emoji;
mod header;

use hive_core::host::Host;
use std::path::{Path, PathBuf};

use crate::ui::text_field::TextField;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::Button;
use gpui_kit::component::color_picker::{ColorPicker, ColorPickerEvent, ColorPickerState};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use hive_core::identity::{Badge, PALETTE, ProjectIdentity};

use super::section::{Item, Section, row};
use crate::app::AppState;
use crate::ui::hover::{ButtonLook, Hover, SmoothButton as _};
use crate::ui::project_badge;
use badge::BadgeTab;

const SWATCH: Pixels = px(24.);
const NAME_FIELD_WIDTH: Rems = rems(16.);

const DISPLAY_NAME: Item = Item::new(
    "Display name",
    "Shown in the sidebar and tabs. Empty uses the folder name.",
);
const COLOR: Item = Item::new("Color", "Tints the badge and the project's marks.");
const REMOVE: Item = Item::new(
    "Remove from Hive",
    "Hive forgets this project and how it looks. The folder stays on disk.",
);

/// What the page shows of its project, read fresh from the store on every render.
struct Snapshot {
    identity: ProjectIdentity,
    /// Position in the project list: picks the default color.
    ix: usize,
    /// The name the sidebar shows, so the page and the navigation agree.
    name: String,
    is_git: bool,
}

pub(crate) struct ProjectPage {
    pub(super) host: Host,
    path: PathBuf,
    tab: BadgeTab,
    name_input: Entity<InputState>,
    emoji_input: Entity<InputState>,
    custom_color: Entity<ColorPickerState>,
    _subscriptions: Vec<Subscription>,
}

impl ProjectPage {
    pub(crate) fn new(
        host: Host,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let identity = identity(&host, &path, cx).unwrap_or_default();
        let emoji = match identity.badge() {
            Badge::Emoji(emoji) => emoji.as_str(),
            _ => "",
        };
        let name_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(folder_name(&path))
                .default_value(identity.name().unwrap_or_default().to_owned())
        });
        let emoji_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Type or paste an emoji")
                .default_value(emoji.to_owned())
        });
        let custom_color = cx.new(|cx| {
            let picker = ColorPickerState::new(window, cx);
            match identity.color().filter(|rgb| !PALETTE.contains(rgb)) {
                Some(rgb) => picker.default_value(gpui_kit::rgb(rgb)),
                None => picker,
            }
        });
        let store = AppState::get(cx).store.clone();
        let projects = AppState::get(cx).projects.clone();
        let subscriptions = vec![
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.observe(&projects, |_, _, cx| cx.notify()),
            cx.subscribe(&name_input, |this, input, event, cx| {
                if is_commit(event) {
                    let name = input.read(cx).value();
                    this.update_identity(cx, |identity| identity.set_name(&name));
                }
            }),
            cx.subscribe(&emoji_input, |this, input, event, cx| {
                if is_commit(event) {
                    let emoji = input.read(cx).value();
                    this.update_identity(cx, |identity| identity.set_emoji(&emoji));
                }
            }),
            cx.subscribe(&custom_color, |this, _, event, cx| {
                let ColorPickerEvent::Change(Some(color)) = event else {
                    return;
                };
                let rgb = project_badge::to_rgb_hex(*color);
                this.update_identity(cx, |identity| identity.set_color(rgb));
            }),
        ];
        Self {
            host,
            path,
            tab: BadgeTab::from(identity.badge()),
            name_input,
            emoji_input,
            custom_color,
            _subscriptions: subscriptions,
        }
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    fn update_identity(&self, cx: &mut App, edit: impl FnOnce(&mut ProjectIdentity)) {
        let store = AppState::get(cx).store.clone();
        store.update(cx, |store, cx| {
            store.update_identity(&self.host, &self.path, edit, cx)
        });
    }

    fn snapshot(&self, cx: &App) -> Option<Snapshot> {
        let state = AppState::get(cx);
        let (ix, project) = state
            .store
            .read(cx)
            .state
            .projects
            .iter()
            .enumerate()
            .find(|(_, project)| project.host == self.host && project.path == self.path)?;
        let scanned = state.projects.read(cx).project(&self.host, &self.path);
        let name = match scanned {
            Some(scanned) => scanned.name.clone(),
            None => project
                .identity
                .name()
                .map_or_else(|| folder_name(&self.path), str::to_owned),
        };
        Some(Snapshot {
            identity: project.identity.clone(),
            ix,
            name,
            is_git: scanned.is_some_and(|project| !project.worktrees.is_empty()),
        })
    }

    fn reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.update_identity(cx, |identity| *identity = ProjectIdentity::default());
        self.name_input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.emoji_input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.custom_color
            .update(cx, |picker, cx| picker.clear_value(window, cx));
        self.tab = BadgeTab::Icon;
        cx.notify();
    }

    fn render_colors(&self, snapshot: &Snapshot, cx: &mut Context<Self>) -> Div {
        let selected = snapshot.identity.color();
        let (ring, focus) = (cx.theme().foreground, cx.theme().ring);
        let swatches = PALETTE.iter().enumerate().map(|(ix, &rgb)| {
            div()
                .id(("project-color", ix))
                .role(Role::Button)
                .aria_label(format!("Project color #{rgb:06X}"))
                .aria_toggled(if selected == Some(rgb) {
                    Toggled::True
                } else {
                    Toggled::False
                })
                .tab_index(0)
                .size(SWATCH)
                .rounded_full()
                .focus_visible(move |style| style.border_2().border_color(focus))
                .cursor_pointer()
                .bg(gpui_kit::rgb(rgb))
                .when(selected == Some(rgb), |swatch| {
                    swatch.border_2().border_color(ring)
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.update_identity(cx, |identity| identity.set_color(rgb));
                    this.custom_color
                        .update(cx, |picker, cx| picker.clear_value(window, cx));
                }))
        });
        h_flex()
            .flex_wrap()
            .gap_2()
            .items_center()
            .children(swatches)
            .child(ColorPicker::new(&self.custom_color).small().label("Custom"))
    }

    fn render_reset(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let hover = Hover::new("reset-identity", window, cx);
        Button::new("reset-identity")
            .cursor_pointer()
            .small()
            .icon(Lucide::RotateCcw)
            .label("Reset")
            .on_click(cx.listener(|this, _, window, cx| this.reset(window, cx)))
            .smooth_hover(ButtonLook::Ghost, &hover, cx)
    }

    /// Removing asks first about unsaved files of the project, like closing them would.
    fn render_remove(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let hover = Hover::new("remove-project", window, cx);
        let (host, path) = (self.host.clone(), self.path.clone());
        let remove = Button::new("remove-project")
            .cursor_pointer()
            .small()
            .icon(Lucide::Trash)
            .label("Remove")
            .on_click(move |_, window, cx| {
                let (host, path) = (host.clone(), path.clone());
                crate::ui::editor_panel::close::guard(
                    crate::ui::editor_panel::close::Scope::Project(host.clone(), path.clone()),
                    window,
                    cx,
                    move |_, cx| {
                        let store = AppState::get(cx).store.clone();
                        store.update(cx, |store, cx| store.remove_project(&host, &path, cx));
                    },
                );
            })
            .smooth_hover(ButtonLook::Danger, &hover, cx);
        row(REMOVE.label(cx), remove)
    }
}

impl Render for ProjectPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The window swaps this page out once the project is removed; until then, nothing.
        let Some(snapshot) = self.snapshot(cx) else {
            return div().into_any_element();
        };
        let reset = (!snapshot.identity.is_default()).then(|| self.render_reset(window, cx));
        let name = div()
            .w(NAME_FIELD_WIDTH)
            .max_w_full()
            .child(TextField::input(
                Input::new(&self.name_input).aria_label(DISPLAY_NAME.title),
                &self.name_input,
                cx,
            ));
        v_flex()
            .gap_6()
            .child(self.render_header(&snapshot, cx))
            .child(
                Section::titled("Identity")
                    .when_some(reset, |section, reset| section.action(reset))
                    .row(row(DISPLAY_NAME.label(cx), name))
                    .row(row(COLOR.label(cx), self.render_colors(&snapshot, cx)))
                    .row(self.render_badge_picker(&snapshot, window, cx)),
            )
            .child(Section::new().row(self.render_remove(window, cx)))
            .into_any_element()
    }
}

/// Text fields save on Enter or when they lose focus, not per keystroke: every save rescans
/// all projects with git.
fn is_commit(event: &InputEvent) -> bool {
    matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur)
}

fn identity(host: &Host, path: &Path, cx: &App) -> Option<ProjectIdentity> {
    let store = AppState::get(cx).store.read(cx);
    let project = store
        .state
        .projects
        .iter()
        .find(|p| p.host == *host && p.path == path)?;
    Some(project.identity.clone())
}

fn folder_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}
