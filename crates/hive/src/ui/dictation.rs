//! Dictating into a text field: the microphone button, and the panel that slides up over the
//! bottom of the field while a dictation is under way. The New run form and the agent draft
//! dialog each own a `Dictation` and put what it transcribes into their field with [`insert`].
use crate::state::dictation::{Dictation, LEVELS, Phase, Transcribed};
use crate::ui::hover::{ButtonLook, Hover, SmoothButton as _};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::base::input::{InputBaseState, InputModeKind};
use gpui_kit::base::motion::{Transition, transition};
use gpui_kit::component::button::Button;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, WindowExt as _, h_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use hive_core::dictation::MAX_RECORDING;
use std::time::Duration;

/// How long the panel takes to slide over the bottom of the field.
const PANEL_SLIDE: Duration = Duration::from_millis(180);
const PANEL_HEIGHT: Pixels = px(52.);
/// The waveform of a recording: one bar per reading, as tall as the voice was loud.
const WAVE_HEIGHT: Pixels = px(28.);
const BAR_WIDTH: Pixels = px(3.);
const BAR_GAP: Pixels = px(2.);
/// A bar of silence is a dot, so the waveform keeps its shape between words.
const BAR_MIN_HEIGHT: Pixels = px(3.);
/// How much of its color an old bar keeps, and over how many bars the newest fades to it:
/// about the number a panel of the form's width shows.
const OLDEST_BAR_OPACITY: f32 = 0.3;
const FADE_BARS: usize = 100;

/// What a microphone records into: names its element and says what it does.
pub(crate) struct Microphone {
    /// Unique among the microphones on screen at once.
    pub(crate) id: &'static str,
    pub(crate) label: &'static str,
    pub(crate) tooltip: &'static str,
}

/// Minutes and seconds of a recording, as a clock shows them.
pub(crate) fn clock(elapsed: Duration) -> String {
    let seconds = elapsed.as_secs();
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

/// What is put into the field for a dictated `text`: set apart from a word it would
/// otherwise run into.
fn dictated(text: &str, before: Option<char>) -> String {
    let text = text.trim();
    match before {
        Some(previous) if !previous.is_whitespace() => format!(" {text}"),
        _ => text.to_owned(),
    }
}

/// Puts a finished dictation where the caret of `field` is.
pub(crate) fn insert<M: InputModeKind>(
    field: &Entity<InputBaseState<M>>,
    transcript: &Transcribed,
    window: &mut Window,
    cx: &mut App,
) {
    if transcript.text.trim().is_empty() {
        return;
    }
    field.update(cx, |field, cx| {
        let before = field.value()[..field.selected_range().start]
            .chars()
            .next_back();
        field.replace(dictated(&transcript.text, before), window, cx);
    });
    if transcript.formatting_failed {
        window.push_notification(
            Notification::warning("AI formatting failed. Inserted the original transcript."),
            cx,
        );
    }
}

/// Height of the bar for a loudness between 0 and 1.
fn bar_height(level: f32) -> Pixels {
    BAR_MIN_HEIGHT + (WAVE_HEIGHT - BAR_MIN_HEIGHT) * level.clamp(0., 1.)
}

/// Opacity of a bar `age` readings old: the newest is solid and the bars fade as they near
/// the far end of the panel.
fn bar_opacity(age: usize) -> f32 {
    let faded = (age as f32 / FADE_BARS as f32).min(1.);
    1. - (1. - OLDEST_BAR_OPACITY) * faded
}

/// The recent loudness as bars centered on one line, filling the width it is given: the
/// newest bar is at the right edge and older ones run off the left. Readings not taken yet
/// are bars of silence, so the waveform is full from the start.
pub(crate) fn waveform(levels: &std::collections::VecDeque<f32>, color: Hsla) -> Div {
    let silent = LEVELS.saturating_sub(levels.len());
    let newest_first = levels
        .iter()
        .rev()
        .copied()
        .chain(std::iter::repeat_n(0., silent));
    h_flex()
        // Laid out from the right, so the bars that do not fit are the oldest ones.
        .flex_row_reverse()
        .flex_1()
        .min_w_0()
        .h(WAVE_HEIGHT)
        .gap(BAR_GAP)
        .overflow_hidden()
        .children(newest_first.enumerate().map(|(age, level)| {
            div()
                .flex_none()
                .w(BAR_WIDTH)
                .h(bar_height(level))
                .rounded_full()
                .bg(color.opacity(bar_opacity(age)))
        }))
}

/// The microphone button, shared by both Task fields.
pub(crate) fn button(
    microphone: &Microphone,
    dictation: &Entity<Dictation>,
    ready: bool,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let hover = Hover::new(microphone.id, window, cx).enabled(ready);
    let button = Button::new(microphone.id)
        .cursor_pointer()
        .small()
        .icon(Lucide::Mic)
        .accessibility_label(microphone.label)
        .disabled(!ready);
    let button = if dictation.read(cx).is_bundled() {
        let dictation = dictation.clone();
        button
            .tooltip(microphone.tooltip)
            .on_click(move |_, _, cx| dictation.update(cx, Dictation::start))
    } else {
        button.tooltip("Dictation records only in the Hive app, not under cargo run.")
    };
    button
        .smooth_hover(ButtonLook::Outline, &hover, cx)
        .into_any_element()
}

/// `field` with the dictation panel over its bottom edge while one is under way. `id` keys
/// the slide and is unique among the fields on screen at once.
pub(crate) fn with_panel(
    id: &'static str,
    field: impl IntoElement,
    dictation: &Entity<Dictation>,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let active = dictation.read(cx).is_active();
    let shown = transition(
        id,
        if active { 1.0_f32 } else { 0. },
        Transition::new(PANEL_SLIDE).ease(ease_in_out),
        window,
        cx,
    );
    let frame = div().relative().child(field);
    if !active && shown <= 0. {
        return frame;
    }
    let radius = cx.theme().radius;
    let panel = panel(dictation, window, cx)
        .absolute()
        .left_0()
        .right_0()
        .bottom(-PANEL_HEIGHT * (1. - shown));
    // Clips the panel to the field while it slides; the field's focus ring, drawn
    // outside the frame, stays whole.
    frame.child(
        div()
            .absolute()
            .inset_0()
            .rounded(radius)
            .overflow_hidden()
            .child(panel),
    )
}

fn panel(dictation: &Entity<Dictation>, window: &mut Window, cx: &mut App) -> Div {
    let act = |id: &'static str,
               label: &'static str,
               look: ButtonLook,
               window: &mut Window,
               cx: &mut App,
               act: fn(&mut Dictation, &mut Context<Dictation>)| {
        let dictation = dictation.clone();
        let hover = Hover::new(id, window, cx);
        Button::new(id)
            .cursor_pointer()
            .small()
            .label(label)
            .on_click(move |_, _, cx| dictation.update(cx, act))
            .smooth_hover(look, &hover, cx)
    };
    let cancel = |label, window: &mut Window, cx: &mut App| {
        act(
            "dictation-cancel",
            label,
            ButtonLook::Ghost,
            window,
            cx,
            Dictation::cancel,
        )
    };
    let theme = cx.theme();
    let (muted, danger) = (theme.muted_foreground, theme.danger);
    let bar = h_flex()
        .h(PANEL_HEIGHT)
        .px_3()
        .gap_3()
        .border_t_1()
        .border_color(theme.border)
        .bg(theme.popover)
        .text_sm();
    let status = |text: SharedString| div().flex_1().min_w_0().truncate().child(text);
    match dictation.read(cx).phase() {
        // Drawn only while the panel slides away.
        Phase::Idle => bar,
        Phase::Starting => bar
            .child(Spinner::new().small())
            .child(status("Opening the microphone…".into()).text_color(muted))
            .child(cancel("Cancel", window, cx)),
        Phase::Recording {
            levels, elapsed, ..
        } => {
            // Read before the buttons, which need the app the phase is borrowed from.
            let time = format!("{} / {}", clock(*elapsed), clock(MAX_RECORDING));
            let wave = waveform(levels, danger);
            bar.child(Icon::new(Lucide::Mic).small().text_color(danger))
                .child(wave)
                .child(div().flex_none().text_color(muted).child(time))
                .child(cancel("Cancel", window, cx))
                .child(act(
                    "dictation-done",
                    "Done",
                    ButtonLook::Primary,
                    window,
                    cx,
                    Dictation::finish,
                ))
        }
        Phase::Transcribing => bar
            .child(Spinner::new().small())
            .child(status("Turning the recording into text…".into()).text_color(muted))
            .child(cancel("Cancel", window, cx)),
        Phase::Formatting => bar
            .child(Spinner::new().small())
            .child(status("Formatting…".into()).text_color(muted))
            .child(cancel("Cancel", window, cx)),
        Phase::Blocked => {
            let hover = Hover::new("dictation-permission", window, cx);
            bar.child(status("macOS does not let Hive use the microphone.".into()))
                .child(
                    Button::new("dictation-permission")
                        .cursor_pointer()
                        .small()
                        .label("Open System Settings")
                        .on_click(|_, _, cx| cx.open_url(crate::microphone::settings_url()))
                        .smooth_hover(ButtonLook::Outline, &hover, cx),
                )
                .child(cancel("Close", window, cx))
        }
        Phase::Failed { message, audio } => {
            let (message, can_retry) = (message.clone(), audio.is_some());
            bar.child(status(message).text_color(danger))
                .when(can_retry, |bar| {
                    bar.child(act(
                        "dictation-retry",
                        "Retry",
                        ButtonLook::Outline,
                        window,
                        cx,
                        Dictation::retry,
                    ))
                })
                .child(cancel("Discard", window, cx))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        BAR_MIN_HEIGHT, FADE_BARS, LEVELS, OLDEST_BAR_OPACITY, WAVE_HEIGHT, bar_height,
        bar_opacity, clock, dictated,
    };
    use super::{Transcribed, insert};
    use gpui_kit as gpui;
    use gpui_kit::{
        AppContext as _, TestAppContext,
        component::{WindowExt as _, input::TextareaState},
    };
    use std::time::Duration;

    #[gpui::test]
    fn task_insert_preserves_selection_on_silence_and_warns_only_on_fallback(
        cx: &mut TestAppContext,
    ) {
        let cx = crate::ui::destructive::testing::window(cx);
        cx.update(|window, cx| {
            let field = cx.new(|cx| TextareaState::new(window, cx).default_value("old"));
            field.update(cx, |field, cx| field.set_selected_range(0..3, cx));
            let mut result = Transcribed {
                text: String::new(),
                formatting_failed: false,
            };
            insert(&field, &result, window, cx);
            assert_eq!(field.read(cx).value(), "old");
            result.text = "first".into();
            insert(&field, &result, window, cx);
            assert_eq!(field.read(cx).value(), "first");
            assert!(window.notifications(cx).is_empty());
            result.text = "second".into();
            result.formatting_failed = true;
            insert(&field, &result, window, cx);
            assert_eq!(field.read(cx).value(), "first second");
            assert_eq!(window.notifications(cx).len(), 1);
        });
    }

    #[test]
    fn a_recording_is_timed_in_minutes_and_two_digit_seconds() {
        assert_eq!(clock(Duration::ZERO), "0:00");
        assert_eq!(clock(Duration::from_millis(9_900)), "0:09");
        assert_eq!(clock(Duration::from_secs(75)), "1:15");
        assert_eq!(clock(Duration::from_secs(300)), "5:00");
    }

    #[test]
    fn a_bar_grows_from_a_dot_to_the_full_height_with_the_voice() {
        assert_eq!(bar_height(0.), BAR_MIN_HEIGHT);
        assert_eq!(bar_height(1.), WAVE_HEIGHT);
        assert!(bar_height(0.5) > BAR_MIN_HEIGHT && bar_height(0.5) < WAVE_HEIGHT);
        // A reading outside the scale never leaves the panel.
        assert_eq!(bar_height(7.), WAVE_HEIGHT);
        assert_eq!(bar_height(-1.), BAR_MIN_HEIGHT);
    }

    #[test]
    fn bars_fade_from_the_newest_to_the_oldest() {
        assert_eq!(bar_opacity(0), 1.);
        assert!(bar_opacity(FADE_BARS / 2) < 1.);
        assert!(bar_opacity(FADE_BARS / 2) > bar_opacity(FADE_BARS));
        // Every bar past the fade keeps the same faint color.
        for age in [FADE_BARS, LEVELS - 1] {
            assert!((bar_opacity(age) - OLDEST_BAR_OPACITY).abs() < f32::EPSILON);
        }
    }

    #[test]
    fn dictated_text_is_set_apart_from_the_word_before_the_caret() {
        assert_eq!(dictated(" Fix the login.\n", Some('.')), " Fix the login.");
        assert_eq!(dictated("Fix the login.", Some('\n')), "Fix the login.");
        assert_eq!(dictated("Fix the login.", Some(' ')), "Fix the login.");
        assert_eq!(dictated("Fix the login.", None), "Fix the login.");
    }
}
