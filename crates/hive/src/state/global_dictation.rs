//! Dictation anywhere: the global shortcut or the menu bar records, and the text lands on the
//! focused field or the clipboard. One per app, in `AppState`; recording
//! and transcription are the same `Dictation` the Task field uses.

mod target;

pub(crate) use target::PasteTranscript;

use std::time::Duration;

use gpui_kit::*;

use super::dictation::{Dictation, Phase, Transcribed};
use super::store::Store;
use crate::hotkey::{self, Edge};
use crate::modifier_hold;
use hive_core::dictation::GlobalKey as Key;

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
    Formatting,
    Delivering,
}

impl Stage {
    pub(crate) fn of(phase: &Phase) -> Self {
        match phase {
            Phase::Idle | Phase::Blocked | Phase::Failed { .. } => Stage::Rest,
            Phase::Starting => Stage::Opening,
            Phase::Recording { .. } => Stage::Recording,
            Phase::Transcribing => Stage::Transcribing,
            Phase::Formatting => Stage::Formatting,
        }
    }
}

/// How the last dictation ended, shown for [`NOTICE_TIME`], or [`PROBLEM_TIME`] when it went
/// wrong.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Outcome {
    Pasted,
    Copied,
    PastedWithoutFormatting,
    CopiedWithoutFormatting,
    NothingHeard,
    Unbundled,
    /// macOS does not let Hive use the microphone.
    Blocked,
    Failed(SharedString),
}

impl Outcome {
    fn shown_for(&self) -> Duration {
        match self {
            Outcome::Pasted | Outcome::Copied | Outcome::NothingHeard => NOTICE_TIME,
            Outcome::Unbundled
            | Outcome::Blocked
            | Outcome::Failed(_)
            | Outcome::PastedWithoutFormatting
            | Outcome::CopiedWithoutFormatting => PROBLEM_TIME,
        }
    }
}

/// A global shortcut, as Settings shows it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Shortcut {
    Off,
    Registered,
    Refused(SharedString),
}

/// What an edge of a shortcut does in a stage.
#[derive(Debug, PartialEq)]
enum Action {
    Start,
    Release,
    Cancel,
    Refuse,
    Ignore,
}

/// Hold: press records, release transcribes. Toggle: press to start or stop. Cancel drops
/// what is under way. A press that would start while a dictation is under way does nothing,
/// so a second one never starts before the first has delivered.
fn action(key: Key, edge: Edge, stage: Stage, bundled: bool) -> Action {
    match (key, edge, stage) {
        (Key::Hold | Key::Toggle, Edge::Pressed, Stage::Rest) if bundled => Action::Start,
        (Key::Hold | Key::Toggle, Edge::Pressed, Stage::Rest) => Action::Refuse,
        (Key::Hold, Edge::Released, Stage::Opening | Stage::Recording) => Action::Release,
        (Key::Toggle, Edge::Pressed, Stage::Opening | Stage::Recording) => Action::Release,
        (
            Key::Cancel,
            Edge::Pressed,
            Stage::Opening
            | Stage::Recording
            | Stage::Transcribing
            | Stage::Formatting
            | Stage::Delivering,
        ) => Action::Cancel,
        _ => Action::Ignore,
    }
}

/// The id a shortcut is registered under with Carbon.
fn hotkey_id(key: Key) -> u32 {
    let position = Key::ALL
        .iter()
        .position(|other| *other == key)
        .expect("every key is in ALL");
    position as u32 + 1
}

fn key_of(id: u32) -> Option<Key> {
    Key::ALL.into_iter().find(|key| hotkey_id(*key) == id)
}

/// One global shortcut and what macOS made of it.
struct Slot {
    status: Shortcut,
    /// The keys last registered, or tried, so a refused shortcut is not retried on every save.
    attempted: Option<String>,
    registration: Option<Grab>,
}

/// How macOS is told about a shortcut; dropping it gives the keys back.
enum Grab {
    Combination {
        _registration: hotkey::Registration,
    },
    /// A modifier held alone, which Carbon cannot register.
    Modifier {
        _watch: modifier_hold::Watch,
        _signals: Task<()>,
    },
}

impl Default for Slot {
    fn default() -> Self {
        Self {
            status: Shortcut::Off,
            attempted: None,
            registration: None,
        }
    }
}

pub(crate) struct GlobalDictation {
    store: Entity<Store>,
    dictation: Entity<Dictation>,
    /// By `Key::ALL` order.
    slots: [Slot; 3],
    /// Settings is recording a new shortcut, which must reach it rather than start a dictation.
    paused: bool,
    /// Whether macOS lets Hive edit a field in another app; read again before each dictation.
    can_paste: bool,
    delivery: Option<Task<()>>,
    stage: Stage,
    notice: Option<Outcome>,
    notice_timer: Option<Task<()>>,
    edges: Option<Task<()>>,
    /// Hold to dictate when it is a modifier alone.
    held: modifier_hold::Tracker,
    hold_delay: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl GlobalDictation {
    /// Ready for the menu bar; the shortcut waits for [`Self::listen`].
    pub(crate) fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        let dictation = cx.new(|_| Dictation::new());
        let subscriptions = vec![
            cx.observe(&dictation, |this, _, cx| this.follow(cx)),
            cx.subscribe(&dictation, |this, _, text: &Transcribed, cx| {
                this.deliver(text, cx)
            }),
        ];
        Self {
            store,
            dictation,
            slots: Default::default(),
            paused: false,
            can_paste: false,
            delivery: None,
            stage: Stage::Rest,
            notice: None,
            notice_timer: None,
            edges: None,
            held: modifier_hold::Tracker::default(),
            hold_delay: None,
            _subscriptions: subscriptions,
        }
    }

    /// Starts answering the global shortcut saved in Settings, and keeps it in step with them.
    pub(crate) fn listen(&mut self, cx: &mut Context<Self>) {
        match hotkey::listen() {
            Ok(edges) => {
                self.edges = Some(cx.spawn(async move |this, cx| {
                    while let Ok((id, edge)) = edges.recv().await {
                        let Some(key) = key_of(id) else {
                            continue;
                        };
                        if this
                            .update(cx, |this, cx| this.on_edge(key, edge, cx))
                            .is_err()
                        {
                            break;
                        }
                    }
                }));
            }
            Err(error) => {
                tracing::error!(error, "global shortcuts unavailable");
                for slot in &mut self.slots {
                    slot.status = Shortcut::Refused(error.into());
                }
                return;
            }
        }
        let store = self.store.clone();
        self._subscriptions
            .push(cx.observe(&store, |this, _, cx| this.sync_shortcuts(cx)));
        self.refresh_access(cx);
        self.sync_shortcuts(cx);
    }

    pub(crate) fn dictation(&self) -> &Entity<Dictation> {
        &self.dictation
    }

    pub(crate) fn stage(&self) -> Stage {
        if self.delivery.is_some() {
            Stage::Delivering
        } else {
            self.stage
        }
    }

    pub(crate) fn notice(&self) -> Option<&Outcome> {
        self.notice.as_ref()
    }

    /// What macOS made of the shortcut of `key`. Cancel is registered only while a dictation
    /// is under way, so its refusal shows from then on.
    pub(crate) fn shortcut(&self, key: Key) -> &Shortcut {
        &self.slot(key).status
    }

    /// Whether the last recognition failure kept the recording for a retry.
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

    /// The menu bar's Start / Stop, and the bar's ✓.
    pub(crate) fn toggle(&mut self, cx: &mut Context<Self>) {
        self.on_edge(Key::Toggle, Edge::Pressed, cx);
    }

    /// Retries local recognition with the same recording.
    pub(crate) fn retry(&mut self, cx: &mut Context<Self>) {
        self.clear_notice();
        self.dictation.update(cx, Dictation::retry);
    }

    /// Drops whatever is under way, its recording included.
    pub(crate) fn cancel(&mut self, cx: &mut Context<Self>) {
        self.clear_notice();
        if self.delivery.take().is_some() {
            self.sync_shortcuts(cx);
        }
        self.dictation.update(cx, Dictation::cancel);
        cx.notify();
    }

    /// Lets go of the shortcut while Settings records a new one, and takes it back after.
    pub(crate) fn pause_shortcut(&mut self, paused: bool, cx: &mut Context<Self>) {
        self.paused = paused;
        self.sync_shortcuts(cx);
    }

    /// Reads again what macOS allows; the user may have just allowed Hive to paste or to
    /// watch the keyboard, so refused shortcuts are tried again too.
    pub(crate) fn refresh_access(&mut self, cx: &mut Context<Self>) {
        let allowed = crate::paste::is_allowed();
        if allowed != self.can_paste {
            self.can_paste = allowed;
            cx.notify();
        }
        let mut refused = false;
        for slot in &mut self.slots {
            if matches!(slot.status, Shortcut::Refused(_)) {
                slot.attempted = None;
                refused = true;
            }
        }
        if refused {
            self.sync_shortcuts(cx);
        }
    }

    fn on_edge(&mut self, key: Key, edge: Edge, cx: &mut Context<Self>) {
        let bundled = self.dictation.read(cx).is_bundled();
        match action(key, edge, self.stage(), bundled) {
            Action::Start => {
                self.clear_notice();
                self.refresh_access(cx);
                self.dictation.update(cx, Dictation::start);
            }
            Action::Release => self.dictation.update(cx, Dictation::release),
            Action::Cancel => self.cancel(cx),
            Action::Refuse => self.show(Outcome::Unbundled, cx),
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
        let moved = self.stage != stage;
        self.stage = stage;
        if moved {
            // Cancel holds its keys only while there is something to cancel.
            self.sync_shortcuts(cx);
        }
        match outcome {
            Some(outcome) => self.show(outcome, cx),
            None => cx.notify(),
        }
    }

    fn deliver(&mut self, transcript: &Transcribed, cx: &mut Context<Self>) {
        let text = &transcript.text;
        if text.trim().is_empty() {
            return self.show(Outcome::NothingHeard, cx);
        }
        if self.store.read(cx).state.settings.global_dictation.paste {
            if let Some(inserted) = target::insert_in_hive(text, cx) {
                return self.finish_delivery(transcript, inserted, cx);
            }
            if self.can_paste
                && let Some(pid) = crate::paste::frontmost_pid()
                && pid as u32 != std::process::id()
            {
                let transcript = transcript.clone();
                let target = cx
                    .background_executor()
                    .spawn(async move { crate::paste::has_focused_field(pid) });
                self.delivery = Some(cx.spawn(async move |this, cx| {
                    let editable = target.await;
                    let _ = this.update(cx, |this, cx| {
                        this.delivery = None;
                        let inserted = editable && crate::paste::insert(pid, &transcript.text);
                        this.finish_delivery(&transcript, inserted, cx);
                        this.sync_shortcuts(cx);
                    });
                }));
                self.sync_shortcuts(cx);
                cx.notify();
                return;
            }
        }
        self.finish_delivery(transcript, false, cx);
    }

    fn finish_delivery(
        &mut self,
        transcript: &Transcribed,
        inserted: bool,
        cx: &mut Context<Self>,
    ) {
        if !inserted {
            cx.write_to_clipboard(ClipboardItem::new_string(transcript.text.clone()));
        }
        let outcome = match (inserted, transcript.formatting_failed) {
            (true, false) => Outcome::Pasted,
            (false, false) => Outcome::Copied,
            (true, true) => Outcome::PastedWithoutFormatting,
            (false, true) => Outcome::CopiedWithoutFormatting,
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

    fn on_signal(&mut self, signal: modifier_hold::Signal, cx: &mut Context<Self>) {
        let step = self.held.on(signal);
        self.take_step(step, cx);
    }

    fn take_step(&mut self, step: modifier_hold::Step, cx: &mut Context<Self>) {
        use modifier_hold::Step;
        if step != Step::Wait {
            self.hold_delay = None;
        }
        match step {
            Step::Wait => {
                self.hold_delay = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(modifier_hold::HOLD_DELAY)
                        .await;
                    this.update(cx, |this, cx| {
                        let step = this.held.elapsed();
                        this.take_step(step, cx);
                    })
                    .ok();
                }));
            }
            Step::Start => self.on_edge(Key::Hold, Edge::Pressed, cx),
            Step::Send => self.on_edge(Key::Hold, Edge::Released, cx),
            Step::Drop => self.on_edge(Key::Cancel, Edge::Pressed, cx),
            Step::Nothing => {}
        }
    }

    fn slot(&self, key: Key) -> &Slot {
        &self.slots[hotkey_id(key) as usize - 1]
    }

    /// Registers each shortcut as Settings has it, taking the keys back from other apps only
    /// when they change; none while Settings records new keys.
    fn sync_shortcuts(&mut self, cx: &mut Context<Self>) {
        let saved = self.store.read(cx).state.settings.global_dictation.clone();
        let under_way = self.stage() != Stage::Rest;
        let mut changed = false;
        for key in Key::ALL {
            let wanted = saved
                .keys(key)
                .filter(|_| !self.paused && (key != Key::Cancel || under_way))
                .map(str::to_owned);
            let slot = &mut self.slots[hotkey_id(key) as usize - 1];
            if wanted == slot.attempted {
                continue;
            }
            changed = true;
            // The old combination goes back to other apps before the new one is taken.
            slot.registration = None;
            slot.attempted = wanted.clone();
            let Some(keys) = wanted else {
                // Settings shows what the Cancel keys did the last time they were armed.
                if key != Key::Cancel || saved.keys(key).is_none() {
                    slot.status = Shortcut::Off;
                }
                continue;
            };
            slot.status = match register(&keys, key, cx) {
                Ok(registration) => {
                    slot.registration = Some(registration);
                    Shortcut::Registered
                }
                Err(reason) => {
                    tracing::warn!(?key, keys, reason, "dictation shortcut refused");
                    Shortcut::Refused(reason.into())
                }
            };
        }
        if changed {
            cx.notify();
        }
    }
}

/// The modifier `keys` name when they are one modifier alone (`control`).
pub(crate) fn lone_modifier(keys: &str) -> Option<modifier_hold::Modifier> {
    let keystroke = Keystroke::parse_with_os(keys, OperatingSystem::Mac).ok()?;
    let alone = keystroke.modifiers == Modifiers::none();
    alone
        .then(|| modifier_hold::Modifier::from_key(&keystroke.key))
        .flatten()
}

fn register(keys: &str, key: Key, cx: &mut Context<GlobalDictation>) -> Result<Grab, &'static str> {
    if let Some(modifier) = lone_modifier(keys).filter(|_| key == Key::Hold) {
        let (watch, signals) = modifier_hold::watch(modifier)?;
        let signals = cx.spawn(async move |this, cx| {
            while let Ok(signal) = signals.recv().await {
                if this
                    .update(cx, |this, cx| this.on_signal(signal, cx))
                    .is_err()
                {
                    break;
                }
            }
        });
        return Ok(Grab::Modifier {
            _watch: watch,
            _signals: signals,
        });
    }
    let keystroke = Keystroke::parse_with_os(keys, OperatingSystem::Mac).ok();
    match keystroke.as_ref().and_then(hotkey::chord) {
        Some(chord) => {
            hotkey::register(chord, hotkey_id(key)).map(|registration| Grab::Combination {
                _registration: registration,
            })
        }
        None => Err("This shortcut cannot be used outside Hive."),
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: the `gpui_kit::*` glob brings in GPUI's own `test` macro.
    use super::{
        Action, Edge, GlobalDictation, Key, NOTICE_TIME, Outcome, Stage, Transcribed, action,
        hotkey_id, key_of,
    };
    use crate::state::store::Store;
    use gpui_kit as gpui;
    use gpui_kit::{AppContext as _, ClipboardItem, Entity, TestAppContext};

    #[test]
    fn hold_starts_on_the_press_and_sends_on_the_release() {
        assert_eq!(
            action(Key::Hold, Edge::Pressed, Stage::Rest, true),
            Action::Start
        );
        assert_eq!(
            action(Key::Hold, Edge::Released, Stage::Recording, true),
            Action::Release
        );
        // Let go while the microphone opens: `release` drops the dictation.
        assert_eq!(
            action(Key::Hold, Edge::Released, Stage::Opening, true),
            Action::Release
        );
    }

    #[test]
    fn toggle_starts_on_one_press_sends_on_the_next_and_ignores_releases() {
        assert_eq!(
            action(Key::Toggle, Edge::Pressed, Stage::Rest, true),
            Action::Start
        );
        assert_eq!(
            action(Key::Toggle, Edge::Released, Stage::Recording, true),
            Action::Ignore
        );
        assert_eq!(
            action(Key::Toggle, Edge::Pressed, Stage::Recording, true),
            Action::Release
        );
        assert_eq!(
            action(Key::Toggle, Edge::Pressed, Stage::Transcribing, true),
            Action::Ignore
        );
    }

    #[test]
    fn cancel_drops_only_a_dictation_under_way() {
        for stage in [
            Stage::Opening,
            Stage::Recording,
            Stage::Transcribing,
            Stage::Formatting,
            Stage::Delivering,
        ] {
            assert_eq!(
                action(Key::Cancel, Edge::Pressed, stage, true),
                Action::Cancel
            );
        }
        assert_eq!(
            action(Key::Cancel, Edge::Pressed, Stage::Rest, true),
            Action::Ignore
        );
    }

    #[test]
    fn a_hold_press_while_a_dictation_is_under_way_is_ignored() {
        for stage in [
            Stage::Opening,
            Stage::Recording,
            Stage::Transcribing,
            Stage::Formatting,
            Stage::Delivering,
        ] {
            assert_eq!(
                action(Key::Hold, Edge::Pressed, stage, true),
                Action::Ignore
            );
        }
        assert_eq!(
            action(Key::Hold, Edge::Released, Stage::Rest, true),
            Action::Ignore
        );
        assert_eq!(
            action(Key::Hold, Edge::Released, Stage::Transcribing, true),
            Action::Ignore
        );
    }

    #[test]
    fn an_unbundled_app_refuses_to_record() {
        for key in [Key::Hold, Key::Toggle] {
            assert_eq!(
                action(key, Edge::Pressed, Stage::Rest, false),
                Action::Refuse
            );
        }
    }

    #[test]
    fn every_shortcut_has_its_own_carbon_id() {
        for key in Key::ALL {
            assert_eq!(key_of(hotkey_id(key)), Some(key));
        }
        assert_eq!(key_of(0), None);
    }

    #[test]
    fn a_problem_stays_on_the_bar_longer_than_a_success() {
        assert_eq!(Outcome::Pasted.shown_for(), NOTICE_TIME);
        assert!(Outcome::Failed("Timed out".into()).shown_for() > NOTICE_TIME);
        assert!(Outcome::Blocked.shown_for() > NOTICE_TIME);
    }

    fn global(cx: &mut TestAppContext) -> Entity<GlobalDictation> {
        let store = cx.new(Store::with_held_recovery);
        cx.new(|cx| GlobalDictation::new(store, cx))
    }

    fn transcribe(global: &Entity<GlobalDictation>, text: &str, cx: &mut TestAppContext) {
        let dictation = global.read_with(cx, |global, _| global.dictation().clone());
        dictation.update(cx, |_, cx| {
            cx.emit(Transcribed {
                text: text.to_owned(),
                formatting_failed: false,
            })
        });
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
    fn a_copied_original_warns_when_formatting_failed_and_offers_no_retry(cx: &mut TestAppContext) {
        let global = global(cx);
        let dictation = global.read_with(cx, |global, _| global.dictation().clone());
        dictation.update(cx, |_, cx| {
            cx.emit(Transcribed {
                text: "original".into(),
                formatting_failed: true,
            })
        });
        cx.run_until_parked();
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().as_deref(),
            Some("original")
        );
        global.read_with(cx, |global, cx| {
            assert_eq!(global.notice(), Some(&Outcome::CopiedWithoutFormatting));
            assert!(!global.can_retry(cx));
        });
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
