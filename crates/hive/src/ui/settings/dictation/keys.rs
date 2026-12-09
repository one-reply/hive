//! The shortcuts of dictation anywhere as rows that record new keys: hold to dictate, start
//! or stop, and cancel. Both the Dictation page and the Shortcuts page show them, each with
//! its own recorder. Recording lets go of every dictation shortcut meanwhile, so pressing one
//! reaches the recorder instead of starting a dictation.

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::Button;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use hive_core::dictation::GlobalKey;

use crate::app::AppState;
use crate::state::global_dictation::{GlobalDictation, Shortcut};
use crate::ui::hover::{ButtonLook, Hover, SmoothButton as _};
use crate::ui::keymap::{self, Rejection};
use crate::ui::settings::search::Entry;
use crate::ui::settings::section::{Item, label, row};
use crate::ui::settings::shortcuts::{key_chip, keys_label};

pub(in crate::ui::settings) const HOLD: Item = Item::new(
    "Hold to dictate",
    "Hold in any app to record, release to send: Control alone, or keys with ⌘ or ⌃.",
)
.keywords(&["hotkey", "keys", "global", "push to talk"]);

pub(in crate::ui::settings) const TOGGLE: Item = Item::new(
    "Start or stop dictation",
    "Press once in any app to record, again to send. For long dictation.",
)
.keywords(&["hotkey", "keys", "global", "hands free"]);

pub(in crate::ui::settings) const CANCEL: Item = Item::new(
    "Cancel dictation",
    "Drops the dictation under way without sending it. Taken only while one is.",
)
.keywords(&["hotkey", "keys", "escape", "discard"]);

fn item(key: GlobalKey) -> &'static Item {
    match key {
        GlobalKey::Hold => &HOLD,
        GlobalKey::Toggle => &TOGGLE,
        GlobalKey::Cancel => &CANCEL,
    }
}

/// The Shortcuts page's search: each dictation shortcut by its name, "Dictation" and keys.
pub(in crate::ui::settings) fn entry(key: GlobalKey, cx: &App) -> Entry {
    let os = cx.platform_info().os;
    let global = &AppState::get(cx)
        .store
        .read(cx)
        .state
        .settings
        .global_dictation;
    let entry = Entry::default().title(item(key).title).text("Dictation");
    let keystroke = global
        .keys(key)
        .and_then(|keys| Keystroke::parse_with_os(keys, os).ok());
    match keystroke {
        Some(keystroke) => entry.keys(
            &keys_label(&keystroke.unparse(os), os),
            &keystroke.unparse(os),
        ),
        None => entry,
    }
}

/// Recording started here; the Shortcuts page stops its own recorder.
pub(in crate::ui::settings) struct Started;

pub(in crate::ui::settings) struct DictationKeys {
    global: Entity<GlobalDictation>,
    /// Waiting for the keys of this shortcut; every keystroke in this window goes to the
    /// recorder until then.
    recording: Option<Recording>,
    _subscriptions: Vec<Subscription>,
}

struct Recording {
    key: GlobalKey,
    rejection: Option<Rejection>,
    _intercept: Subscription,
}

impl EventEmitter<Started> for DictationKeys {}

impl DictationKeys {
    pub(in crate::ui::settings) fn new(cx: &mut Context<Self>) -> Self {
        let state = AppState::get(cx);
        let (store, global) = (state.store.clone(), state.global_dictation.clone());
        let subscriptions = vec![
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.observe(&global, |_, _, cx| cx.notify()),
            // A closed window must give the shortcuts back.
            cx.on_release(|keys, cx| {
                if keys.recording.is_some() {
                    keys.global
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
    fn start(&mut self, key: GlobalKey, window: &mut Window, cx: &mut Context<Self>) {
        let keys = cx.weak_entity();
        let settings_window = window.window_handle();
        let intercept = cx.intercept_keystrokes(move |event, window, cx| {
            if window.window_handle() != settings_window {
                return;
            }
            cx.stop_propagation();
            let keystroke = event.keystroke.clone();
            if let Err(err) = keys.update(cx, |keys, cx| keys.record(&keystroke, cx)) {
                tracing::warn!(%err, "dictation shortcut recorder is gone");
            }
        });
        let was_recording = self.recording.is_some();
        self.recording = Some(Recording {
            key,
            rejection: None,
            _intercept: intercept,
        });
        if !was_recording {
            self.global
                .update(cx, |global, cx| global.pause_shortcut(true, cx));
        }
        cx.emit(Started);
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
        let Some(key) = self.recording.as_ref().map(|recording| recording.key) else {
            return;
        };
        // Esc is a key Cancel may want, so only the other shortcuts give up on it.
        let is_escape = keystroke.key == "escape" && keystroke.modifiers == Modifiers::none();
        if is_escape && key != GlobalKey::Cancel {
            return self.cancel(cx);
        }
        let store = AppState::get(cx).store.clone();
        let os = cx.platform_info().os;
        let settings = &store.read(cx).state.settings;
        let assigned = keymap::assign_global(
            key,
            keystroke,
            &settings.global_dictation,
            settings.keybindings(),
            os,
        );
        match assigned {
            Ok(keys) => {
                store.update(cx, |store, cx| {
                    store.edit_global_dictation(cx, |global| global.set_keys(key, Some(keys)))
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

    /// A row for each shortcut of `keys`, in that order.
    pub(in crate::ui::settings) fn rows(
        &mut self,
        keys: &[GlobalKey],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Div> {
        keys.iter().map(|key| self.row(*key, window, cx)).collect()
    }

    fn row(&self, key: GlobalKey, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let (muted, danger) = (theme.muted_foreground, theme.danger);
        let saved = AppState::get(cx)
            .store
            .read(cx)
            .state
            .settings
            .global_dictation
            .keys(key)
            .map(str::to_owned);
        let os = cx.platform_info().os;
        let recording = self
            .recording
            .as_ref()
            .filter(|recording| recording.key == key);
        let listening = recording.is_some();
        let hint = match key {
            GlobalKey::Cancel => "Press the new keys.",
            GlobalKey::Hold | GlobalKey::Toggle => "Press the new keys. Esc cancels.",
        };
        let note: Option<(SharedString, Hsla)> =
            match (recording, self.global.read(cx).shortcut(key)) {
                (
                    Some(Recording {
                        rejection: Some(rejection),
                        ..
                    }),
                    _,
                ) => Some((rejection.message(), danger)),
                (Some(_), _) => Some((hint.into(), muted)),
                (None, Shortcut::Refused(reason)) => Some((reason.clone(), danger)),
                (None, Shortcut::Off | Shortcut::Registered) => None,
            };
        let item = item(key);
        let title = label(item.title, item.description, cx)
            .when_some(note, |title, (note, color)| {
                title.child(div().text_xs().text_color(color).child(note))
            });
        let chip_text: SharedString = match (&saved, listening) {
            (_, true) => "Press keys…".into(),
            (Some(keys), false) => keys_label(keys, os).into(),
            (None, false) => "Record shortcut".into(),
        };
        let chip = key_chip(
            ("dictation-shortcut", key as usize),
            chip_text,
            listening,
            cx.listener(move |keys, _: &ClickEvent, window, cx| {
                if listening {
                    keys.cancel(cx);
                } else {
                    keys.start(key, window, cx);
                }
            }),
            window,
            cx,
        );
        let clear_hover = Hover::new(("clear-dictation-shortcut", key as usize), window, cx);
        let clear = (saved.is_some() && !listening).then(|| {
            Button::new(("clear-dictation-shortcut", key as usize))
                .cursor_pointer()
                .small()
                .icon(Lucide::X)
                .tooltip("Turn the shortcut off")
                .on_click(move |_, _, cx| {
                    let store = AppState::get(cx).store.clone();
                    store.update(cx, |store, cx| {
                        store.edit_global_dictation(cx, |global| global.set_keys(key, None))
                    });
                })
                .smooth_hover(ButtonLook::Ghost, &clear_hover, cx)
        });
        row(
            title,
            h_flex().gap_1().items_center().children(clear).child(chip),
        )
    }
}
