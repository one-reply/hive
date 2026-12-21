//! Shortcuts page: Hive's shortcuts by category, one line each, with a filter. Clicking a
//! shortcut's keys records new ones.

use std::collections::BTreeMap;

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use hive_core::settings::Settings;

use super::search::{Entry, Findable, Query};
use super::section::{Section, label, row};
use crate::app::AppState;
use crate::ui::hover::{ButtonLook, Hover, SmoothButton as _};
use crate::ui::key_hint;
use crate::ui::keymap::{self, Assignment, Category, Rejection, SHORTCUTS, Shortcut};
use crate::ui::settings::dictation::keys::{DictationKeys, Started, entry as dictation_entry};
use crate::ui::text_field::TextField;
use hive_core::dictation::GlobalKey;

/// Key chips share a width so the column of keys lines up.
const CHIP_MIN_WIDTH: Rems = rems(4.5);

/// Whether a row is waiting for keys.
enum Recording {
    Idle,
    /// Every keystroke in this window goes to `record` until it is accepted or cancelled.
    Listening {
        ix: usize,
        rejection: Option<Rejection>,
        _intercept: Subscription,
    },
}

/// What a key pressed while recording does.
#[derive(Debug, PartialEq)]
enum Decision {
    Cancel,
    Reject(Rejection),
    Assign(Assignment),
}

/// Esc alone cancels; anything else is checked as the new keys of `SHORTCUTS[ix]`, which
/// may not be keys that dictation takes from every app (`global`, labels and keys).
fn decide(
    ix: usize,
    keystroke: &Keystroke,
    keybindings: &BTreeMap<String, String>,
    global: &[(&'static str, &str)],
    os: OperatingSystem,
) -> Decision {
    if keystroke.key == "escape" && keystroke.modifiers == Modifiers::none() {
        return Decision::Cancel;
    }
    let keys = keys_label(&keystroke.unparse(os), os);
    if let Some((label, _)) = global
        .iter()
        .find(|(_, other)| keys_label(other, os) == keys)
    {
        return Decision::Reject(Rejection::TakenBy(label));
    }
    match keymap::assign(ix, keystroke, keybindings, os) {
        Ok(assignment) => Decision::Assign(assignment),
        Err(rejection) => Decision::Reject(rejection),
    }
}

pub(super) struct ShortcutsPage {
    recording: Recording,
    filter: Entity<InputState>,
    /// The shortcuts of dictation anywhere, which live outside the keymap.
    dictation: Entity<DictationKeys>,
    _subscriptions: Vec<Subscription>,
}

impl ShortcutsPage {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = AppState::get(cx).store.clone();
        let filter = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Filter by name or keys")
                .clean_on_escape()
        });
        let dictation = cx.new(DictationKeys::new);
        let subscriptions = vec![
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.observe(&dictation, |_, _, cx| cx.notify()),
            // One recorder at a time: a dictation shortcut being recorded ends this page's.
            cx.subscribe(&dictation, |this, _, _: &Started, cx| {
                this.stop_recording(cx)
            }),
            cx.subscribe(&filter, |this, _, event, cx| match event {
                // The recorder takes every key of the window, the filter's typing included.
                InputEvent::Focus => this.cancel(cx),
                InputEvent::Change => {
                    this.cancel_if_hidden(cx);
                    cx.notify();
                }
                InputEvent::PressEnter { .. } | InputEvent::Blur => {}
            }),
        ];
        Self {
            recording: Recording::Idle,
            filter,
            dictation,
            _subscriptions: subscriptions,
        }
    }

    /// Key bindings match before any element sees the key, so recording intercepts keystrokes
    /// instead of listening for key-down: otherwise pressing a bound combination would run it.
    fn start(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.dictation
            .update(cx, |dictation, cx| dictation.cancel(cx));
        let page = cx.weak_entity();
        let settings_window = window.window_handle();
        let intercept = cx.intercept_keystrokes(move |event, window, cx| {
            if window.window_handle() != settings_window {
                return;
            }
            cx.stop_propagation();
            let keystroke = event.keystroke.clone();
            if let Err(err) = page.update(cx, |page, cx| page.record(ix, &keystroke, cx)) {
                tracing::warn!(%err, "shortcut recorder is gone");
            }
        });
        self.recording = Recording::Listening {
            ix,
            rejection: None,
            _intercept: intercept,
        };
        cx.notify();
    }

    /// Stops waiting for keys; nothing changes. The window calls this when it leaves the
    /// page, so keys typed elsewhere never become a hidden row's shortcut.
    pub(super) fn cancel(&mut self, cx: &mut Context<Self>) {
        self.dictation
            .update(cx, |dictation, cx| dictation.cancel(cx));
        self.stop_recording(cx);
    }

    fn stop_recording(&mut self, cx: &mut Context<Self>) {
        if matches!(self.recording, Recording::Listening { .. }) {
            self.recording = Recording::Idle;
            cx.notify();
        }
    }

    /// Shows only the shortcuts `text` finds, as if it had been typed into the filter.
    /// Leaves the page as it opens: nothing recording, no filter. The window calls this on
    /// every move to another page or a project.
    pub(super) fn reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_filter("", window, cx);
    }

    pub(super) fn set_filter(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel(cx);
        self.filter
            .update(cx, |input, cx| input.set_value(text.to_owned(), window, cx));
        cx.notify();
    }

    fn cancel_if_hidden(&mut self, cx: &mut Context<Self>) {
        let Recording::Listening { ix, .. } = self.recording else {
            return;
        };
        let os = cx.platform_info().os;
        let query = Query::parse(&self.filter.read(cx).value(), os);
        let settings = &AppState::get(cx).store.read(cx).state.settings;
        if !visible(&SHORTCUTS[ix], settings, query.as_ref(), os) {
            self.cancel(cx);
        }
    }

    fn record(&mut self, ix: usize, keystroke: &Keystroke, cx: &mut Context<Self>) {
        let store = AppState::get(cx).store.clone();
        let os = cx.platform_info().os;
        let settings = &store.read(cx).state.settings;
        let decision = decide(
            ix,
            keystroke,
            settings.keybindings(),
            &keymap::always_global(&settings.global_dictation),
            os,
        );
        let assignment = match decision {
            Decision::Cancel => return self.cancel(cx),
            Decision::Reject(err) => {
                if let Recording::Listening { rejection, .. } = &mut self.recording {
                    *rejection = Some(err);
                }
                return cx.notify();
            }
            Decision::Assign(assignment) => assignment,
        };
        let name = SHORTCUTS[ix].name();
        store.update(cx, |store, cx| match assignment {
            Assignment::Default => store.reset_keybinding(name, cx),
            Assignment::Custom(keys) => store.set_keybinding(name, &keys, cx),
        });
        self.cancel(cx);
    }

    fn render_row(&self, ix: usize, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let reset_hover = Hover::new(("reset-shortcut", ix), window, cx);
        let shortcut = &SHORTCUTS[ix];
        let theme = cx.theme();
        let (muted, danger) = (theme.muted_foreground, theme.danger);
        let settings = &AppState::get(cx).store.read(cx).state.settings;
        let is_custom = settings.keybinding(shortcut.name()).is_some();
        let keys = shortcut.keystrokes(settings).to_owned();
        let os = cx.platform_info().os;

        let (listening, rejection) = match &self.recording {
            Recording::Listening {
                ix: active,
                rejection,
                ..
            } if *active == ix => (true, rejection.as_ref().map(Rejection::message)),
            _ => (false, None),
        };
        let title = label(shortcut.label, "", cx).when(listening, |title| {
            let (note, color): (SharedString, _) = match rejection {
                Some(message) => (message, danger),
                None => ("Press the new keys. Esc cancels.".into(), muted),
            };
            title.child(div().text_xs().text_color(color).child(note))
        });
        let chip_text: SharedString = if listening {
            "Press keys…".into()
        } else {
            keys_label(&keys, os).into()
        };
        let chip = key_chip(
            ("shortcut-keys", ix),
            chip_text,
            listening,
            cx.listener(move |this, _: &ClickEvent, window, cx| {
                if listening {
                    this.cancel(cx);
                } else {
                    this.start(ix, window, cx);
                }
            }),
            window,
            cx,
        );
        let reset = (is_custom && !listening).then(|| {
            Button::new(("reset-shortcut", ix))
                .cursor_pointer()
                .small()
                .icon(Lucide::RotateCcw)
                .tooltip(if shortcut.default.is_empty() {
                    "Remove shortcut".to_owned()
                } else {
                    format!("Reset to {}", keys_label(shortcut.default, os))
                })
                .on_click(move |_, _, cx| {
                    AppState::get(cx)
                        .store
                        .clone()
                        .update(cx, |store, cx| store.reset_keybinding(shortcut.name(), cx))
                })
                .smooth_hover(ButtonLook::Ghost, &reset_hover, cx)
        });
        row(
            title,
            h_flex().gap_1().items_center().children(reset).child(chip),
        )
    }

    fn render_filter(&self, cx: &App) -> TextField {
        TextField::input(
            Input::new(&self.filter)
                .prefix(
                    Icon::new(Lucide::Search)
                        .small()
                        .text_color(cx.theme().muted_foreground),
                )
                .cleanable(true)
                .aria_label("Filter shortcuts"),
            &self.filter,
            cx,
        )
    }
}

impl Render for ShortcutsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let os = cx.platform_info().os;
        let text = self.filter.read(cx).value();
        let query = Query::parse(&text, os);
        let settings = &AppState::get(cx).store.read(cx).state.settings;
        let groups: Vec<(Category, Vec<usize>)> = Category::ALL
            .into_iter()
            .map(|category| {
                let shown = SHORTCUTS
                    .iter()
                    .enumerate()
                    .filter(|(_, shortcut)| shortcut.category == category)
                    .filter(|(_, shortcut)| visible(shortcut, settings, query.as_ref(), os))
                    .map(|(ix, _)| ix)
                    .collect();
                (category, shown)
            })
            .filter(|(_, shown): &(Category, Vec<usize>)| !shown.is_empty())
            .collect();
        let sections: Vec<Section> = groups
            .into_iter()
            .map(|(category, shown)| {
                Section::titled(category.label())
                    .rows(shown.into_iter().map(|ix| self.render_row(ix, window, cx)))
            })
            .collect();
        let dictation_keys: Vec<GlobalKey> = GlobalKey::ALL
            .into_iter()
            .filter(|key| {
                query
                    .as_ref()
                    .is_none_or(|query| dictation_entry(*key, cx).matches(query))
            })
            .collect();
        let dictation = (!dictation_keys.is_empty()).then(|| {
            let rows = self
                .dictation
                .update(cx, |keys, cx| keys.rows(&dictation_keys, window, cx));
            Section::titled("Dictation")
                .description("Work in any app, not only in Hive.")
                .rows(rows)
        });
        let nothing_found = (sections.is_empty() && dictation.is_none()).then(|| {
            div()
                .py_6()
                .text_sm()
                .text_center()
                .text_color(cx.theme().muted_foreground)
                .child(format!("No shortcuts match “{}”", text.trim()))
        });
        v_flex()
            .gap_6()
            .child(self.render_filter(cx))
            .children(sections)
            .children(dictation)
            .children(nothing_found)
    }
}

/// Every shortcut for the settings search, found by its name, category and current keys.
pub(super) fn findables(cx: &App) -> Vec<Findable> {
    let os = cx.platform_info().os;
    let settings = &AppState::get(cx).store.read(cx).state.settings;
    SHORTCUTS
        .iter()
        .map(|shortcut| {
            let keys = shortcut.keystrokes(settings);
            Findable::shortcut(
                shortcut.label,
                shortcut.category.label(),
                Some(keys_label(keys, os).into()),
                entry(shortcut, keys, os),
            )
        })
        .collect()
}

/// Whether the row of `shortcut` passes the filter, by its name, category or current keys.
fn visible(
    shortcut: &Shortcut,
    settings: &Settings,
    query: Option<&Query>,
    os: OperatingSystem,
) -> bool {
    query.is_none_or(|query| entry(shortcut, shortcut.keystrokes(settings), os).matches(query))
}

/// What a shortcut can be found by: its name, its category and the keys it has now.
fn entry(shortcut: &Shortcut, keys: &str, os: OperatingSystem) -> Entry {
    let entry = Entry::default()
        .title(shortcut.label)
        .text(shortcut.category.label());
    match Keystroke::parse_with_os(keys, os) {
        Ok(keystroke) => entry.keys(&key_hint::label(&keystroke), &keystroke.unparse(os)),
        Err(_) => entry,
    }
}

/// Keys as the keymap shows them (`⌘⇧P`), or as stored when they do not parse.
pub(super) fn keys_label(keys: &str, os: OperatingSystem) -> String {
    if keys.is_empty() {
        return "Not set".to_owned();
    }
    // Only dictation's Hold is ever a modifier alone.
    if let Some(modifier) = crate::state::global_dictation::lone_modifier(keys) {
        return modifier.name().to_owned();
    }
    Keystroke::parse_with_os(keys, os)
        .map(|keystroke| key_hint::label(&keystroke))
        .unwrap_or_else(|_| keys.to_owned())
}

/// A shortcut's keys as a button: clicking records new keys, or cancels while recording.
///
/// The click also takes the keyboard from any text field. A button does not take focus, so
/// a filter or the search that had it would keep it while the recorder swallows every key,
/// and clicking back into it would not count as focusing it, which is what cancels the
/// recording.
pub(super) fn key_chip(
    id: impl Into<ElementId>,
    keys: SharedString,
    listening: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    let id = id.into();
    let hover = Hover::new(id.clone(), window, cx);
    Button::new(id)
        .cursor_pointer()
        .small()
        .min_w(CHIP_MIN_WIDTH)
        .label(keys)
        .tooltip(if listening {
            "Cancel recording"
        } else {
            "Record new keys"
        })
        .on_click(move |event, window, cx| {
            window.blur(cx);
            on_click(event, window, cx);
        })
        .smooth_hover(
            if listening {
                ButtonLook::Info
            } else {
                ButtonLook::Outline
            },
            &hover,
            cx,
        )
}

#[cfg(test)]
mod tests {
    use super::{Decision, decide, entry, key_chip, visible};
    use crate::ui::keymap::{Assignment, Rejection, SHORTCUTS};
    use crate::ui::settings::search::Query;
    use gpui_kit as gpui;
    use gpui_kit::component::input::{Input, InputEvent, InputState};
    use gpui_kit::prelude::*;
    use gpui_kit::{
        Context, Keystroke, Modifiers, OperatingSystem, TestAppContext, Window, div, point, px,
    };
    use hive_core::settings::Settings;
    use std::collections::BTreeMap;
    use std::{cell::Cell, rc::Rc};

    const MAC: OperatingSystem = OperatingSystem::Mac;

    fn keystroke(keys: &'static str) -> Keystroke {
        Keystroke::parse(keys).expect("valid keystroke")
    }

    #[test]
    fn escape_alone_cancels_and_other_keys_are_checked() {
        let none = BTreeMap::new();
        assert_eq!(
            decide(0, &keystroke("escape"), &none, &[], MAC),
            Decision::Cancel
        );
        assert_eq!(
            decide(0, &keystroke("j"), &none, &[], MAC),
            Decision::Reject(Rejection::NeedsModifier)
        );
        assert_eq!(
            decide(0, &keystroke(SHORTCUTS[0].default), &none, &[], MAC),
            Decision::Assign(Assignment::Default)
        );
        assert!(matches!(
            decide(0, &keystroke("cmd-alt-shift-escape"), &none, &[], MAC),
            Decision::Assign(Assignment::Custom(_))
        ));
    }

    #[test]
    fn a_shortcut_cannot_take_the_keys_of_dictation_anywhere() {
        let none = BTreeMap::new();
        assert_eq!(
            decide(
                0,
                &keystroke("cmd-alt-shift-escape"),
                &none,
                &[("Hold to dictate", "cmd-alt-shift-escape")],
                MAC
            ),
            Decision::Reject(Rejection::TakenBy("Hold to dictate"))
        );
    }

    #[test]
    fn a_rebound_shortcut_is_found_by_its_current_keys() {
        let palette = &SHORTCUTS[0];
        let mut settings = Settings::default();
        settings.set_keybinding(palette.name(), "ctrl-alt-p");
        let query = |text| Query::parse(text, MAC).expect("a query");
        assert!(visible(palette, &settings, Some(&query("ctrl-alt-p")), MAC));
        assert!(visible(palette, &settings, Some(&query("⌃⌥p")), MAC));
        assert!(!visible(
            palette,
            &settings,
            Some(&query(palette.default)),
            MAC
        ));
        assert!(visible(palette, &settings, None, MAC));
    }

    #[test]
    fn a_shortcut_with_unparseable_keys_is_still_found_by_name() {
        let entry = entry(&SHORTCUTS[0], "not keys at all", MAC);
        assert!(entry.matches(&Query::parse(SHORTCUTS[0].label, MAC).expect("a query")));
    }

    struct Harness {
        clicks: Rc<Cell<u32>>,
    }

    impl Render for Harness {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let clicks = self.clicks.clone();
            div().child(key_chip(
                "chip",
                "⌘D".into(),
                false,
                move |_, _, _| clicks.set(clicks.get() + 1),
                window,
                cx,
            ))
        }
    }

    struct FocusHarness {
        filter: gpui::Entity<InputState>,
        _focus: gpui::Subscription,
    }

    impl Render for FocusHarness {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .child(div().h(px(40.)).w(px(200.)).child(Input::new(&self.filter)))
                .child(div().h(px(40.)).child(key_chip(
                    "chip",
                    "⌘D".into(),
                    false,
                    |_, _, _| {},
                    window,
                    cx,
                )))
        }
    }

    // A filter focused before the chip was clicked must report focus again when clicked
    // back into: that focus is what cancels the recording before the filter gets keys.
    #[gpui::test]
    fn clicking_a_key_chip_takes_the_keyboard_from_a_text_field(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let focused = Rc::new(Cell::new(0));
        let (_, cx) = cx.add_window_view(|window, cx| {
            let filter = cx.new(|cx| InputState::new(window, cx));
            let count = focused.clone();
            let focus = cx.subscribe(&filter, move |_, _, event: &InputEvent, _| {
                if matches!(event, InputEvent::Focus) {
                    count.set(count.get() + 1);
                }
            });
            FocusHarness {
                filter,
                _focus: focus,
            }
        });
        // Focus listeners run when a frame is drawn.
        let click = |cx: &mut gpui::VisualTestContext, y: f32| {
            cx.simulate_click(point(px(20.), px(y)), Modifiers::default());
            cx.run_until_parked();
            cx.update(|window, cx| window.draw(cx).clear(cx));
        };
        // Focus events reach only the active window.
        cx.update(|window, cx| {
            window.activate_window();
            window.draw(cx).clear(cx);
        });
        cx.run_until_parked();
        click(cx, 20.);
        assert_eq!(focused.get(), 1, "the filter took focus");
        click(cx, 52.);
        click(cx, 20.);
        assert_eq!(
            focused.get(),
            2,
            "clicking the filter again focused it again"
        );
    }

    #[gpui::test]
    fn clicking_a_key_chip_starts_recording_once(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let clicks = Rc::new(Cell::new(0));
        let (_, cx) = cx.add_window_view(|_, _| Harness {
            clicks: clicks.clone(),
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.simulate_click(point(px(10.), px(10.)), Modifiers::default());
        assert_eq!(clicks.get(), 1);
    }
}
