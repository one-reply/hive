//! The Dictate anywhere card: the shortcuts that dictate in any app, and whether the text is
//! pasted where the keyboard is.

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::Button;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex};
use gpui_kit::*;
use hive_core::dictation::GlobalKey;

use super::keys::DictationKeys;
use crate::app::AppState;
use crate::state::global_dictation::{GlobalDictation, lone_modifier};
use crate::ui::hover::{ButtonLook, Hover, SmoothButton as _};
use crate::ui::settings::section::{Item, Section, row, switch};

pub(super) const ANYWHERE: Item = Item::new(
    "Dictate anywhere",
    "Start dictation in any app with a shortcut or from Hive in the menu bar.",
)
.keywords(&["global", "hotkey", "voice", "microphone", "menu bar"]);

pub(super) const PASTE: Item = Item::new(
    "Paste into the active app",
    "Insert at the cursor and keep your clipboard. If there is no editable field, copy the text instead.",
)
.keywords(&["insert", "type", "accessibility", "clipboard"]);

pub(in crate::ui::settings) struct AnywhereCard {
    global: Entity<GlobalDictation>,
    keys: Entity<DictationKeys>,
    _subscriptions: Vec<Subscription>,
}

impl AnywhereCard {
    pub(in crate::ui::settings) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = AppState::get(cx);
        let (store, global) = (state.store.clone(), state.global_dictation.clone());
        let keys = cx.new(DictationKeys::new);
        let subscriptions = vec![
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.observe(&global, |_, _, cx| cx.notify()),
            cx.observe(&keys, |_, _, cx| cx.notify()),
            // The user allows Accessibility in System Settings and comes back here.
            cx.observe_window_activation(window, |card, window, cx| {
                if window.is_window_active() {
                    card.global.update(cx, GlobalDictation::refresh_access);
                }
            }),
        ];
        Self {
            global,
            keys,
            _subscriptions: subscriptions,
        }
    }

    /// Stops recording keys; the window calls this when it leaves the page.
    pub(in crate::ui::settings) fn cancel(&mut self, cx: &mut Context<Self>) {
        self.keys.update(cx, |keys, cx| keys.cancel(cx));
    }

    /// Shown while pasting is on and macOS has not allowed it.
    fn access_row(&self, reason: &'static str, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let hover = Hover::new("dictation-accessibility", window, cx);
        let warning = cx.theme().warning;
        row(
            h_flex()
                .items_start()
                .gap_2()
                .text_sm()
                .child(
                    Icon::new(Lucide::TriangleAlert)
                        .size_4()
                        .flex_none()
                        .text_color(warning),
                )
                // Without `min_w_0` the sentence keeps its full width and runs under the button.
                .child(div().flex_1().min_w_0().child(reason)),
            Button::new("dictation-accessibility")
                .cursor_pointer()
                .small()
                .label("Open System Settings")
                .on_click(|_, _, cx| {
                    // The first time this adds Hive to the list, so there is a switch to turn on.
                    crate::paste::request_access();
                    cx.open_url(crate::paste::settings_url());
                })
                .smooth_hover(ButtonLook::Outline, &hover, cx),
        )
    }
}

impl Render for AnywhereCard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let settings = &AppState::get(cx).store.read(cx).state.settings;
        let paste = settings.global_dictation.paste;
        let holds_a_modifier = settings
            .global_dictation
            .shortcut()
            .and_then(lone_modifier)
            .is_some();
        // Accessibility also lets Hive watch a modifier held alone.
        let reason = match (paste, holds_a_modifier) {
            (_, true) => {
                Some("Hive needs Accessibility access to notice a key held alone and to paste.")
            }
            (true, false) => Some(
                "Allow Accessibility to insert into other apps. Without access, Hive copies the text.",
            ),
            (false, false) => None,
        };
        let needs_access = reason.filter(|_| !self.global.read(cx).can_paste());
        let keys = self
            .keys
            .update(cx, |keys, cx| keys.rows(&GlobalKey::ALL, window, cx));
        let access = needs_access.map(|reason| self.access_row(reason, window, cx));
        Section::titled(ANYWHERE.title)
            .description(ANYWHERE.description)
            .rows(keys)
            .row(row(
                PASTE.label(cx),
                switch(&PASTE, paste, |paste, cx| {
                    let store = AppState::get(cx).store.clone();
                    store.update(cx, |store, cx| {
                        store.edit_global_dictation(cx, |global| global.paste = paste)
                    });
                }),
            ))
            .rows(access)
    }
}
