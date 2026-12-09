//! The Dictate anywhere card: the shortcut held in any app to dictate, and whether the text is
//! pasted where the keyboard is. Recording the shortcut lets go of the old one meanwhile, so
//! pressing it reaches the recorder instead of starting a dictation.

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::Button;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::app::AppState;
use crate::state::global_dictation::{GlobalDictation, Shortcut};
use crate::ui::hover::{ButtonLook, Hover, SmoothButton as _};
use crate::ui::keymap::{self, Rejection};
use crate::ui::settings::section::{Item, Section, row, switch};
use crate::ui::settings::shortcuts::{key_chip, keys_label};

pub(super) const ANYWHERE: Item = Item::new(
    "Dictate anywhere",
    "Hold the shortcut in any app to record, release it to send. The text goes to the \
     clipboard; dictation also starts from Hive in the menu bar.",
)
.keywords(&["global", "hotkey", "voice", "microphone", "menu bar"]);

pub(super) const SHORTCUT: Item = Item::new(
    "Shortcut",
    "Hold to record, release to send. Use ⌘ or ⌃, or a function key.",
)
.keywords(&["hotkey", "keys", "global"]);

pub(super) const PASTE: Item = Item::new(
    "Paste into the active app",
    "Put the text where you were typing, as ⌘V would.",
)
.keywords(&["insert", "type", "accessibility", "clipboard"]);

pub(in crate::ui::settings) struct AnywhereCard {
    global: Entity<GlobalDictation>,
    /// Waiting for keys; every keystroke in this window goes to the recorder until then.
    recording: Option<Recording>,
    _subscriptions: Vec<Subscription>,
}

struct Recording {
    rejection: Option<Rejection>,
    _intercept: Subscription,
}

impl AnywhereCard {
    pub(in crate::ui::settings) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = AppState::get(cx);
        let (store, global) = (state.store.clone(), state.global_dictation.clone());
        let subscriptions = vec![
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.observe(&global, |_, _, cx| cx.notify()),
            // The user allows Accessibility in System Settings and comes back here.
            cx.observe_window_activation(window, |card, window, cx| {
                if window.is_window_active() {
                    card.global
                        .update(cx, GlobalDictation::refresh_paste_access);
                }
            }),
            // A closed window must give the shortcut back.
            cx.on_release(|card, cx| {
                if card.recording.is_some() {
                    card.global
                        .update(cx, |global, cx| global.pause_shortcut(false, cx));
                }
            }),
        ];
        Self {
            global,
            recording: None,
            _subscriptions: subscriptions,
        }
    }

    /// Key bindings match before any element sees the key, so the recorder intercepts
    /// keystrokes, as the Shortcuts page does.
    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let card = cx.weak_entity();
        let settings_window = window.window_handle();
        let intercept = cx.intercept_keystrokes(move |event, window, cx| {
            if window.window_handle() != settings_window {
                return;
            }
            cx.stop_propagation();
            let keystroke = event.keystroke.clone();
            if let Err(err) = card.update(cx, |card, cx| card.record(&keystroke, cx)) {
                tracing::warn!(%err, "dictation shortcut recorder is gone");
            }
        });
        self.recording = Some(Recording {
            rejection: None,
            _intercept: intercept,
        });
        self.global
            .update(cx, |global, cx| global.pause_shortcut(true, cx));
        cx.notify();
    }

    /// Stops waiting for keys; nothing changes. The window calls this when it leaves the page.
    pub(in crate::ui::settings) fn cancel(&mut self, cx: &mut Context<Self>) {
        if self.recording.take().is_some() {
            self.global
                .update(cx, |global, cx| global.pause_shortcut(false, cx));
            cx.notify();
        }
    }

    fn record(&mut self, keystroke: &Keystroke, cx: &mut Context<Self>) {
        if keystroke.key == "escape" && keystroke.modifiers == Modifiers::none() {
            return self.cancel(cx);
        }
        let store = AppState::get(cx).store.clone();
        let os = cx.platform_info().os;
        let keybindings = store.read(cx).state.settings.keybindings();
        match keymap::assign_global(keystroke, keybindings, os) {
            Ok(keys) => {
                store.update(cx, |store, cx| {
                    store.edit_global_dictation(cx, |global| global.set_shortcut(Some(keys)))
                });
                self.cancel(cx);
            }
            Err(rejection) => {
                if let Some(recording) = &mut self.recording {
                    recording.rejection = Some(rejection);
                }
                cx.notify();
            }
        }
    }

    fn shortcut_row(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let (muted, danger) = (theme.muted_foreground, theme.danger);
        let saved = AppState::get(cx)
            .store
            .read(cx)
            .state
            .settings
            .global_dictation
            .shortcut()
            .map(str::to_owned);
        let os = cx.platform_info().os;
        let listening = self.recording.is_some();
        let note: Option<(SharedString, Hsla)> =
            match (&self.recording, self.global.read(cx).shortcut()) {
                (
                    Some(Recording {
                        rejection: Some(rejection),
                        ..
                    }),
                    _,
                ) => Some((rejection.message(), danger)),
                (Some(_), _) => Some(("Press the new keys. Esc cancels.".into(), muted)),
                (None, Shortcut::Refused(reason)) => Some((reason.clone(), danger)),
                (None, Shortcut::Off | Shortcut::Registered) => None,
            };
        let label = SHORTCUT.label(cx).when_some(note, |label, (note, color)| {
            label.child(div().text_xs().text_color(color).child(note))
        });
        let chip_text: SharedString = match (&saved, listening) {
            (_, true) => "Press keys…".into(),
            (Some(keys), false) => keys_label(keys, os).into(),
            (None, false) => "Record shortcut".into(),
        };
        let chip = key_chip(
            "dictation-shortcut",
            chip_text,
            listening,
            cx.listener(move |card, _: &ClickEvent, window, cx| {
                if listening {
                    card.cancel(cx);
                } else {
                    card.start(window, cx);
                }
            }),
            window,
            cx,
        );
        let clear_hover = Hover::new("clear-dictation-shortcut", window, cx);
        let clear = (saved.is_some() && !listening).then(|| {
            Button::new("clear-dictation-shortcut")
                .cursor_pointer()
                .small()
                .icon(Lucide::X)
                .tooltip("Turn the shortcut off")
                .on_click(|_, _, cx| {
                    let store = AppState::get(cx).store.clone();
                    store.update(cx, |store, cx| {
                        store.edit_global_dictation(cx, |global| global.set_shortcut(None))
                    });
                })
                .smooth_hover(ButtonLook::Ghost, &clear_hover, cx)
        });
        row(
            label,
            h_flex().gap_1().items_center().children(clear).child(chip),
        )
    }

    /// Shown while pasting is on and macOS has not allowed it.
    fn access_row(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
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
                .child(div().flex_1().min_w_0().child(
                    "Hive needs Accessibility access to paste. Until then the text is only copied.",
                )),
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
        let paste = AppState::get(cx)
            .store
            .read(cx)
            .state
            .settings
            .global_dictation
            .paste;
        let needs_access = paste && !self.global.read(cx).can_paste();
        let shortcut = self.shortcut_row(window, cx);
        let access = needs_access.then(|| self.access_row(window, cx));
        Section::titled(ANYWHERE.title)
            .description(ANYWHERE.description)
            .row(shortcut)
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
