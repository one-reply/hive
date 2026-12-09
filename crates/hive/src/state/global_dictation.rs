//! Dictation anywhere: the global shortcut or the menu bar records, and the text lands on the
//! clipboard and, when allowed, in the app in front. One per app, in `AppState`; recording
//! and transcription are the same `Dictation` the Task field uses.

use std::time::Duration;

use gpui_kit::*;

use super::dictation::{Availability, Dictation, Phase, Transcribed};
use super::store::Store;
use crate::hotkey::{self, Edge};

/// How long the overlay shows how a dictation ended before it goes.
pub(crate) const NOTICE_TIME: Duration = Duration::from_millis(1600);
/// A problem stays longer: it may need reading, or Retry on the bar.
const PROBLEM_TIME: Duration = Duration::from_secs(6);

/// Where a dictation is, as the shortcut, the overlay and the menu bar see it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stage {
    Rest,
    /// macOS is asked for the microphone, or it is opening.
    Opening,
    Recording,
    Transcribing,
}

impl Stage {
    pub(crate) fn of(phase: &Phase) -> Self {
        match phase {
            Phase::Idle | Phase::Blocked | Phase::Failed { .. } => Stage::Rest,
            Phase::Starting => Stage::Opening,
            Phase::Recording { .. } => Stage::Recording,
            Phase::Transcribing => Stage::Transcribing,
        }
    }
}

/// How the last dictation ended, shown for [`NOTICE_TIME`], or [`PROBLEM_TIME`] when it went
/// wrong.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Outcome {
    Pasted,
    Copied,
    NothingHeard,
    /// It could not start; this is what to set up first.
    Unavailable(Availability),
    /// macOS does not let Hive use the microphone.
    Blocked,
    Failed(SharedString),
}

impl Outcome {
    fn shown_for(&self) -> Duration {
        match self {
            Outcome::Pasted | Outcome::Copied | Outcome::NothingHeard => NOTICE_TIME,
            Outcome::Unavailable(_) | Outcome::Blocked | Outcome::Failed(_) => PROBLEM_TIME,
        }
    }
}

/// The global shortcut, as Settings shows it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Shortcut {
    Off,
    Registered,
    Refused(SharedString),
}

/// What an edge of the shortcut does in a stage.
#[derive(Debug, PartialEq)]
enum Action {
    Start,
    Release,
    Refuse(Availability),
    Ignore,
}

/// Hold to record, release to send. A press while a dictation is under way does nothing,
/// so a second one never starts before the first has delivered.
fn action(edge: Edge, stage: Stage, availability: Availability) -> Action {
    match (edge, stage) {
        (Edge::Pressed, Stage::Rest) if availability == Availability::Ready => Action::Start,
        (Edge::Pressed, Stage::Rest) => Action::Refuse(availability),
        (Edge::Released, Stage::Opening | Stage::Recording) => Action::Release,
        _ => Action::Ignore,
    }
}

/// Where the text of a finished dictation goes.
#[derive(Debug, PartialEq)]
enum Delivery {
    /// Nothing was heard: the clipboard keeps what it had.
    Nothing,
    Copy,
    CopyAndPaste,
}

fn delivery(text: &str, paste: bool, allowed: bool) -> Delivery {
    if text.trim().is_empty() {
        Delivery::Nothing
    } else if paste && allowed {
        Delivery::CopyAndPaste
    } else {
        Delivery::Copy
    }
}

pub(crate) struct GlobalDictation {
    store: Entity<Store>,
    dictation: Entity<Dictation>,
    shortcut: Shortcut,
    /// The keys last registered, or tried, so a refused shortcut is not retried on every save.
    attempted: Option<String>,
    registration: Option<hotkey::Registration>,
    /// Settings is recording a new shortcut, which must reach it rather than start a dictation.
    paused: bool,
    /// Whether macOS lets Hive press ⌘V; read again before each dictation.
    can_paste: bool,
    stage: Stage,
    notice: Option<Outcome>,
    notice_timer: Option<Task<()>>,
    edges: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl GlobalDictation {
    /// Ready for the menu bar; the shortcut waits for [`Self::listen`].
    pub(crate) fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        let dictation = cx.new(|_| Dictation::new());
        let subscriptions = vec![
            cx.observe(&dictation, |this, _, cx| this.follow(cx)),
            cx.subscribe(&dictation, |this, _, text: &Transcribed, cx| {
                this.deliver(&text.0, cx)
            }),
        ];
        Self {
            store,
            dictation,
            shortcut: Shortcut::Off,
            attempted: None,
            registration: None,
            paused: false,
            can_paste: false,
            stage: Stage::Rest,
            notice: None,
            notice_timer: None,
            edges: None,
            _subscriptions: subscriptions,
        }
    }

    /// Starts answering the global shortcut saved in Settings, and keeps it in step with them.
    pub(crate) fn listen(&mut self, cx: &mut Context<Self>) {
        match hotkey::listen() {
            Ok(edges) => {
                self.edges = Some(cx.spawn(async move |this, cx| {
                    while let Ok(edge) = edges.recv().await {
                        if this.update(cx, |this, cx| this.on_edge(edge, cx)).is_err() {
                            break;
                        }
                    }
                }));
            }
            Err(error) => {
                tracing::error!(error, "global shortcut unavailable");
                self.shortcut = Shortcut::Refused(error.into());
                return;
            }
        }
        let store = self.store.clone();
        self._subscriptions
            .push(cx.observe(&store, |this, _, cx| this.sync_shortcut(cx)));
        self.refresh_paste_access(cx);
        self.sync_shortcut(cx);
    }

    pub(crate) fn dictation(&self) -> &Entity<Dictation> {
        &self.dictation
    }

    pub(crate) fn stage(&self) -> Stage {
        self.stage
    }

    pub(crate) fn notice(&self) -> Option<&Outcome> {
        self.notice.as_ref()
    }

    pub(crate) fn shortcut(&self) -> &Shortcut {
        &self.shortcut
    }

    /// Whether the last request failed with its recording kept, so it can be sent again.
    pub(crate) fn can_retry(&self, cx: &App) -> bool {
        self.stage == Stage::Rest
            && matches!(
                self.dictation.read(cx).phase(),
                Phase::Failed { audio: Some(_), .. }
            )
    }

    /// The loudness of the latest reading while recording, from 0 to 1.
    pub(crate) fn level(&self, cx: &App) -> Option<f32> {
        match self.dictation.read(cx).phase() {
            Phase::Recording { levels, .. } => Some(levels.back().copied().unwrap_or(0.)),
            _ => None,
        }
    }

    pub(crate) fn can_paste(&self) -> bool {
        self.can_paste
    }

    /// The menu bar's Start / Stop.
    pub(crate) fn toggle(&mut self, cx: &mut Context<Self>) {
        match self.stage {
            Stage::Rest => self.on_edge(Edge::Pressed, cx),
            Stage::Opening | Stage::Recording => self.on_edge(Edge::Released, cx),
            Stage::Transcribing => {}
        }
    }

    /// Sends the recording of a failed request again.
    pub(crate) fn retry(&mut self, cx: &mut Context<Self>) {
        self.clear_notice();
        self.dictation.update(cx, Dictation::retry);
    }

    /// Drops whatever is under way, its recording included.
    pub(crate) fn cancel(&mut self, cx: &mut Context<Self>) {
        self.clear_notice();
        self.dictation.update(cx, Dictation::cancel);
        cx.notify();
    }

    /// Lets go of the shortcut while Settings records a new one, and takes it back after.
    pub(crate) fn pause_shortcut(&mut self, paused: bool, cx: &mut Context<Self>) {
        self.paused = paused;
        self.sync_shortcut(cx);
    }

    /// Reads again whether macOS lets Hive paste; the user may have just allowed it.
    pub(crate) fn refresh_paste_access(&mut self, cx: &mut Context<Self>) {
        let allowed = crate::paste::is_allowed();
        if allowed != self.can_paste {
            self.can_paste = allowed;
            cx.notify();
        }
    }

    fn on_edge(&mut self, edge: Edge, cx: &mut Context<Self>) {
        let availability = self.dictation.read(cx).availability(cx);
        match action(edge, self.stage, availability) {
            Action::Start => {
                self.clear_notice();
                self.refresh_paste_access(cx);
                self.dictation.update(cx, Dictation::start);
            }
            Action::Release => self.dictation.update(cx, Dictation::release),
            Action::Refuse(availability) => self.show(Outcome::Unavailable(availability), cx),
            Action::Ignore => {}
        }
    }

    /// Follows the dictation: its levels for the overlay, and how it ended when it ended
    /// without text.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let phase = self.dictation.read(cx).phase();
        let stage = Stage::of(phase);
        let outcome = match phase {
            _ if self.stage == Stage::Rest || stage != Stage::Rest => None,
            Phase::Blocked => Some(Outcome::Blocked),
            Phase::Failed { message, .. } => Some(Outcome::Failed(message.clone())),
            _ => None,
        };
        self.stage = stage;
        match outcome {
            Some(outcome) => self.show(outcome, cx),
            None => cx.notify(),
        }
    }

    fn deliver(&mut self, text: &str, cx: &mut Context<Self>) {
        let paste = self.store.read(cx).state.settings.global_dictation.paste;
        let outcome = match delivery(text, paste, self.can_paste) {
            Delivery::Nothing => Outcome::NothingHeard,
            Delivery::Copy => {
                cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned()));
                Outcome::Copied
            }
            Delivery::CopyAndPaste => {
                cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned()));
                crate::paste::command_v();
                Outcome::Pasted
            }
        };
        self.show(outcome, cx);
    }

    fn show(&mut self, outcome: Outcome, cx: &mut Context<Self>) {
        let time = outcome.shown_for();
        self.notice = Some(outcome);
        self.notice_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(time).await;
            this.update(cx, |this, cx| {
                this.notice = None;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn clear_notice(&mut self) {
        self.notice = None;
        self.notice_timer = None;
    }

    fn sync_shortcut(&mut self, cx: &mut Context<Self>) {
        if self.paused {
            self.registration = None;
            self.attempted = None;
            return;
        }
        let wanted = self
            .store
            .read(cx)
            .state
            .settings
            .global_dictation
            .shortcut()
            .map(str::to_owned);
        if wanted == self.attempted {
            return;
        }
        // The old combination goes back to other apps before the new one is taken.
        self.registration = None;
        self.shortcut = match &wanted {
            None => Shortcut::Off,
            Some(keys) => match register(keys) {
                Ok(registration) => {
                    self.registration = Some(registration);
                    Shortcut::Registered
                }
                Err(reason) => Shortcut::Refused(reason.into()),
            },
        };
        self.attempted = wanted;
        cx.notify();
    }
}

fn register(keys: &str) -> Result<hotkey::Registration, &'static str> {
    let keystroke = Keystroke::parse_with_os(keys, OperatingSystem::Mac).ok();
    match keystroke.as_ref().and_then(hotkey::chord) {
        Some(chord) => hotkey::register(chord),
        None => Err("This shortcut cannot be used outside Hive."),
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: the `gpui_kit::*` glob brings in GPUI's own `test` macro.
    use super::{
        Action, Availability, Delivery, Edge, GlobalDictation, NOTICE_TIME, Outcome, Stage,
        Transcribed, action, delivery,
    };
    use crate::state::store::Store;
    use gpui_kit as gpui;
    use gpui_kit::{AppContext as _, ClipboardItem, Entity, TestAppContext};

    #[test]
    fn a_press_at_rest_starts_and_a_release_sends_what_was_recorded() {
        let ready = Availability::Ready;
        assert_eq!(action(Edge::Pressed, Stage::Rest, ready), Action::Start);
        assert_eq!(
            action(Edge::Released, Stage::Recording, ready),
            Action::Release
        );
        // Let go while the microphone opens: `release` drops the dictation.
        assert_eq!(
            action(Edge::Released, Stage::Opening, ready),
            Action::Release
        );
    }

    #[test]
    fn a_press_while_a_dictation_is_under_way_is_ignored() {
        let ready = Availability::Ready;
        for stage in [Stage::Opening, Stage::Recording, Stage::Transcribing] {
            assert_eq!(action(Edge::Pressed, stage, ready), Action::Ignore);
        }
        assert_eq!(action(Edge::Released, Stage::Rest, ready), Action::Ignore);
        assert_eq!(
            action(Edge::Released, Stage::Transcribing, ready),
            Action::Ignore
        );
    }

    #[test]
    fn a_press_without_a_ready_dictation_says_what_to_set_up() {
        assert_eq!(
            action(Edge::Pressed, Stage::Rest, Availability::Unconfigured),
            Action::Refuse(Availability::Unconfigured)
        );
    }

    #[test]
    fn a_problem_stays_on_the_bar_longer_than_a_success() {
        assert_eq!(Outcome::Pasted.shown_for(), NOTICE_TIME);
        assert!(Outcome::Failed("Timed out".into()).shown_for() > NOTICE_TIME);
        assert!(Outcome::Blocked.shown_for() > NOTICE_TIME);
    }

    #[test]
    fn text_is_pasted_only_when_the_setting_and_macos_allow_it() {
        assert_eq!(delivery("hi", true, true), Delivery::CopyAndPaste);
        assert_eq!(delivery("hi", true, false), Delivery::Copy);
        assert_eq!(delivery("hi", false, true), Delivery::Copy);
        assert_eq!(delivery(" \n", true, true), Delivery::Nothing);
    }

    fn global(cx: &mut TestAppContext) -> Entity<GlobalDictation> {
        let store = cx.new(Store::with_held_recovery);
        cx.new(|cx| GlobalDictation::new(store, cx))
    }

    fn transcribe(global: &Entity<GlobalDictation>, text: &str, cx: &mut TestAppContext) {
        let dictation = global.read_with(cx, |global, _| global.dictation().clone());
        dictation.update(cx, |_, cx| cx.emit(Transcribed(text.to_owned())));
        cx.run_until_parked();
    }

    #[gpui::test]
    fn a_transcript_is_copied_and_its_notice_goes_after_a_moment(cx: &mut TestAppContext) {
        let global = global(cx);
        transcribe(&global, "Ship it.", cx);
        assert_eq!(
            cx.read_from_clipboard().and_then(|item| item.text()),
            Some("Ship it.".into())
        );
        global.read_with(cx, |global, _| {
            assert_eq!(global.notice(), Some(&Outcome::Copied))
        });
        cx.executor().advance_clock(NOTICE_TIME);
        cx.run_until_parked();
        global.read_with(cx, |global, _| assert_eq!(global.notice(), None));
    }

    #[gpui::test]
    fn an_empty_transcript_leaves_the_clipboard_alone(cx: &mut TestAppContext) {
        let global = global(cx);
        cx.write_to_clipboard(ClipboardItem::new_string("kept".into()));
        transcribe(&global, "", cx);
        assert_eq!(
            cx.read_from_clipboard().and_then(|item| item.text()),
            Some("kept".into())
        );
        global.read_with(cx, |global, _| {
            assert_eq!(global.notice(), Some(&Outcome::NothingHeard))
        });
    }

    #[gpui::test]
    fn cancelling_drops_the_notice_at_once(cx: &mut TestAppContext) {
        let global = global(cx);
        transcribe(&global, "Ship it.", cx);
        global.update(cx, |global, cx| global.cancel(cx));
        global.read_with(cx, |global, _| {
            assert_eq!(global.notice(), None);
            assert_eq!(global.stage(), Stage::Rest);
        });
    }
}
