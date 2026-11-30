//! Version and update controls; Sparkle presents download and installation progress.

use std::sync::{Arc, LazyLock};

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::Button;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::page::Page;
use super::search::Findable;
use super::section::{Item, Section, row};
use crate::app::AppState;
use crate::state::updates::Updates;
use crate::ui::app_menu::CheckForUpdates;
use crate::ui::hover::{ButtonLook, Hover, SmoothButton as _};

const APP_ICON_SIZE: Pixels = px(56.);
/// Below this width the version moves under the icon instead of squeezing the button.
const VERSION_MIN_WIDTH: Rems = rems(10.);
/// The hero card's subject; its description is the note under the card.
const SOFTWARE_UPDATES: Item = Item::new(
    "Software updates",
    "Hive checks on launch and daily. You choose when to install and restart; finish active \
     agent sessions before restarting.",
)
.keywords(&["version", "upgrade", "install"]);
const RELEASE_NOTES: Item = Item::new("Release notes", "Changes in every Hive release.")
    .keywords(&["changelog", "what's new"]);

/// The Updates settings for the settings search.
pub(super) fn findables() -> Vec<Findable> {
    vec![
        Findable::setting(Page::Updates, &SOFTWARE_UPDATES),
        Findable::setting(Page::Updates, &RELEASE_NOTES),
    ]
}

/// The app icon as the Dock shows it, in the variant of each appearance.
static DARK_ICON: LazyLock<Arc<Image>> = LazyLock::new(|| {
    app_icon(include_bytes!(
        "../../../assets/icons/Hive-dark.iconset/icon_128x128@2x.png"
    ))
});
static LIGHT_ICON: LazyLock<Arc<Image>> = LazyLock::new(|| {
    app_icon(include_bytes!(
        "../../../assets/icons/Hive-light.iconset/icon_128x128@2x.png"
    ))
});

fn app_icon(png: &[u8]) -> Arc<Image> {
    Arc::new(Image::from_bytes(ImageFormat::Png, png.to_vec()))
}

pub(super) struct UpdatesPage {
    updates: Entity<Updates>,
    _subscription: Subscription,
}

impl UpdatesPage {
    pub(super) fn new(cx: &mut Context<Self>) -> Self {
        let updates = AppState::get(cx).updates.clone();
        Self {
            _subscription: cx.observe(&updates, |_, _, cx| cx.notify()),
            updates,
        }
    }
}

impl Render for UpdatesPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let updates = self.updates.read(cx);
        let loading = updates.is_loading();
        let available = updates.is_available();
        let error = updates.error().map(str::to_owned);
        let check_hover = Hover::new("check-updates-hover", window, cx).enabled(available);
        let releases_hover = Hover::new("release-notes-hover", window, cx);
        let theme = cx.theme();
        let (muted, danger) = (theme.muted_foreground, theme.danger);
        let icon = if theme.is_dark() {
            DARK_ICON.clone()
        } else {
            LIGHT_ICON.clone()
        };
        let check = Button::new("check-updates")
            .label("Check for Updates")
            .icon(Lucide::RefreshCw)
            .loading(loading)
            .disabled(!available)
            .cursor_pointer()
            .on_click(|_, window, cx| window.dispatch_action(Box::new(CheckForUpdates), cx))
            .smooth_hover(ButtonLook::Outline, &check_hover, cx);
        let hero = h_flex()
            .flex_wrap()
            .items_center()
            .gap_4()
            .p_4()
            .child(img(icon).size(APP_ICON_SIZE).flex_none())
            .child(
                v_flex()
                    .flex_1()
                    .min_w(VERSION_MIN_WIDTH)
                    .gap_0p5()
                    .child(
                        div()
                            .text_lg()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Hive"),
                    )
                    .child(div().text_sm().text_color(muted).child(format!(
                        "Version {} · macOS · Apple Silicon",
                        env!("CARGO_PKG_VERSION")
                    ))),
            )
            .child(check);
        let error = error.map(|error| {
            h_flex()
                .gap_2()
                .px_4()
                .py_3()
                .text_sm()
                .text_color(danger)
                .child(Icon::new(Lucide::CircleAlert).size_4().flex_none())
                .child(div().min_w_0().child(error))
        });
        let view_releases = Button::new("open-releases")
            .label("View Releases")
            .icon(Lucide::ExternalLink)
            .small()
            .cursor_pointer()
            .on_click(|_, _, cx| Updates::open_releases(cx))
            .smooth_hover(ButtonLook::Outline, &releases_hover, cx);
        v_flex()
            .gap_6()
            .child(
                Section::new()
                    .row(hero)
                    .when_some(error, |section, error| section.row(error))
                    .footer(SOFTWARE_UPDATES.description),
            )
            .child(Section::new().row(row(RELEASE_NOTES.label(cx), view_releases)))
    }
}
