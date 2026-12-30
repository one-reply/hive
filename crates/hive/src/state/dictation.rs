//! Local dictation and optional AI formatting. Each form owns its own dictation so closing
//! the form cancels any pending work.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::*;
use hive_core::dictation::{Error, MAX_RECORDING, Recipe};

use super::store::Store;
use crate::app::AppState;
use crate::microphone::{self, Permission, Recording};

/// How often the level and the clock of a recording are read. Twenty times a second moves
/// the waveform with the voice without redrawing on every frame.
const LEVEL_TICK: Duration = Duration::from_millis(50);
/// How many readings are kept for the waveform: eight seconds, more bars than the widest
/// panel has room for, so the waveform fills whatever width it is given.
pub(crate) const LEVELS: usize = 160;
/// How long a held key keeps recording once it is let go. The key often comes up while the
/// last syllable still sounds, and a model given a cut word writes a different one.
const RELEASE_TAIL: Duration = Duration::from_millis(300);

pub(crate) enum Phase {
    Idle,
    /// macOS is being asked for the microphone, or the microphone is opening.
    Starting,
    Recording {
        recording: Recording,
        /// Loudness at each of the latest ticks, from 0 to 1, the newest last.
        levels: VecDeque<f32>,
        elapsed: Duration,
    },
    Transcribing,
    Formatting,
    /// macOS does not let Hive use the microphone.
    Blocked,
    Failed {
        message: SharedString,
        /// Kept only when retrying the same recording could help.
        audio: Option<Arc<[u8]>>,
    },
}

/// One result per recording, including when the formatter failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Transcribed {
    pub(crate) text: String,
    pub(crate) formatting_failed: bool,
}

/// Adds the newest reading, dropping the oldest once the waveform is full.
fn remember(levels: &mut VecDeque<f32>, level: f32) {
    if levels.len() == LEVELS {
        levels.pop_front();
    }
    levels.push_back(level);
}

pub(crate) struct Dictation {
    phase: Phase,
    /// Whether Hive runs from an app bundle; it cannot change while Hive runs.
    bundled: bool,
    /// Opens the microphone, then reads its level; dropping it stops both.
    recording: Option<Task<()>>,
    /// Reads the recording and waits for the text; dropping it discards a late reply.
    request: Option<Task<()>>,
}

impl EventEmitter<Transcribed> for Dictation {}

impl Dictation {
    pub(crate) fn new() -> Self {
        Self {
            phase: Phase::Idle,
            bundled: microphone::is_bundled(),
            recording: None,
            request: None,
        }
    }

    pub(crate) fn phase(&self) -> &Phase {
        &self.phase
    }

    pub(crate) fn is_bundled(&self) -> bool {
        self.bundled
    }

    /// Whether the panel of a dictation is on screen: anything but rest.
    pub(crate) fn is_active(&self) -> bool {
        !matches!(self.phase, Phase::Idle)
    }

    /// Asks macOS for the microphone when it has not been asked yet, then records.
    pub(crate) fn start(&mut self, cx: &mut Context<Self>) {
        if !matches!(
            self.phase,
            Phase::Idle | Phase::Blocked | Phase::Failed { .. }
        ) {
            return;
        }
        self.phase = Phase::Starting;
        self.request = None;
        self.recording = Some(cx.spawn(async move |this, cx| {
            let allowed = match microphone::permission() {
                Permission::Allowed => true,
                Permission::NotAsked => microphone::request_access().await,
                Permission::Blocked | Permission::Unavailable => false,
            };
            if !allowed {
                let _ = this.update(cx, |this, cx| this.enter(Phase::Blocked, cx));
                return;
            }
            // Opening the input device takes long enough to stall a frame.
            let opened = cx
                .background_executor()
                .spawn(async { Recording::start(MAX_RECORDING) })
                .await;
            let started = this.update(cx, |this, cx| match opened {
                Ok(recording) => {
                    let phase = Phase::Recording {
                        recording,
                        levels: VecDeque::with_capacity(LEVELS),
                        elapsed: Duration::ZERO,
                    };
                    this.enter(phase, cx);
                    true
                }
                Err(message) => {
                    this.fail(message, None, cx);
                    false
                }
            });
            if !matches!(started, Ok(true)) {
                return;
            }
            loop {
                cx.background_executor().timer(LEVEL_TICK).await;
                if !matches!(this.update(cx, |this, cx| this.tick(cx)), Ok(true)) {
                    return;
                }
            }
        }));
        cx.notify();
    }

    /// Reads the meter; `false` once there is nothing left to read. The recorder closes the
    /// microphone itself at the limit, which ends the dictation as Done would.
    fn tick(&mut self, cx: &mut Context<Self>) -> bool {
        let Phase::Recording {
            recording,
            levels,
            elapsed,
        } = &mut self.phase
        else {
            return false;
        };
        if !recording.is_recording() {
            self.finish(cx);
            return false;
        }
        remember(levels, recording.level());
        *elapsed = recording.elapsed();
        cx.notify();
        true
    }

    /// Closes the microphone before local recognition starts.
    pub(crate) fn finish(&mut self, cx: &mut Context<Self>) {
        let previous = std::mem::replace(&mut self.phase, Phase::Transcribing);
        let Phase::Recording { recording, .. } = previous else {
            self.phase = previous;
            return;
        };
        self.request = Some(cx.spawn(async move |this, cx| {
            let audio = cx
                .background_executor()
                .spawn(async move { recording.finish() })
                .await;
            let _ = this.update(cx, |this, cx| match audio {
                Ok(audio) => this.transcribe(audio.into(), cx),
                Err(error) => {
                    tracing::warn!(%error, "could not read the dictation recording");
                    this.fail("Could not read the recording.", None, cx);
                }
            });
        }));
        cx.notify();
    }

    /// A held key records a short tail. Releasing it while the microphone opens cancels it.
    pub(crate) fn release(&mut self, cx: &mut Context<Self>) {
        match self.phase {
            // A tail already running is not restarted by a second release.
            Phase::Recording { .. } if self.request.is_none() => {
                self.request = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(RELEASE_TAIL).await;
                    let _ = this.update(cx, |this, cx| this.finish(cx));
                }));
            }
            Phase::Starting => self.cancel(cx),
            _ => {}
        }
    }

    /// Retries local recognition with the same recording.
    pub(crate) fn retry(&mut self, cx: &mut Context<Self>) {
        if let Phase::Failed {
            audio: Some(audio), ..
        } = &self.phase
        {
            let audio = audio.clone();
            self.transcribe(audio, cx);
        }
    }

    /// Back to rest: the microphone closes, the recording is deleted and a reply still on
    /// its way is dropped.
    pub(crate) fn cancel(&mut self, cx: &mut Context<Self>) {
        if !self.is_active() {
            return;
        }
        self.recording = None;
        self.request = None;
        self.enter(Phase::Idle, cx);
    }

    fn transcribe(&mut self, audio: Arc<[u8]>, cx: &mut Context<Self>) {
        self.transcribe_with(
            audio,
            AppState::get(cx).store.clone(),
            Recipe::transcribe,
            Recipe::format_text,
            cx,
        );
    }

    fn transcribe_with(
        &mut self,
        audio: Arc<[u8]>,
        store: Entity<Store>,
        transcribe: impl FnOnce(&Recipe, &[u8]) -> Result<String, Error> + Send + 'static,
        format: impl FnOnce(&Recipe, &str) -> Result<String, Error> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let recipe = store.read(cx).state.settings.dictation.clone();
        self.enter(Phase::Transcribing, cx);
        self.request = Some(cx.spawn(async move |this, cx| {
            let (reply, recipe, audio) = cx
                .background_executor()
                .spawn(async move { (transcribe(&recipe, &audio), recipe, audio) })
                .await;
            let _ = this.update(cx, |this, cx| match reply {
                // Return to the foreground before sharing text. Cancel drops this task and
                // changes to the chosen model or formatting switch revoke the old choice.
                Ok(text)
                    if !text.trim().is_empty()
                        && recipe.formatting_enabled()
                        && recipe == store.read(cx).state.settings.dictation =>
                {
                    this.format_with(text, move |text| format(&recipe, text), cx);
                }
                Ok(text) => this.complete(text, false, cx),
                Err(error) => {
                    tracing::warn!(%error, "dictation was not transcribed");
                    let retry = matches!(error, Error::Local(_)).then_some(audio);
                    this.fail(error.to_string(), retry, cx);
                }
            });
        }));
    }

    fn format_with(
        &mut self,
        text: String,
        format: impl FnOnce(&str) -> Result<String, Error> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        self.enter(Phase::Formatting, cx);
        self.request = Some(cx.spawn(async move |this, cx| {
            let (reply, original) = cx
                .background_executor()
                .spawn(async move { (format(&text), text) })
                .await;
            let _ = this.update(cx, |this, cx| match reply {
                Ok(formatted) => this.complete(formatted, false, cx),
                Err(error) => {
                    tracing::warn!(%error, "using local dictation without AI formatting");
                    this.complete(original, true, cx);
                }
            });
        }));
    }

    fn complete(&mut self, text: String, formatting_failed: bool, cx: &mut Context<Self>) {
        self.enter(Phase::Idle, cx);
        cx.emit(Transcribed {
            text,
            formatting_failed,
        });
    }

    fn fail(
        &mut self,
        message: impl Into<SharedString>,
        audio: Option<Arc<[u8]>>,
        cx: &mut Context<Self>,
    ) {
        let message = message.into();
        self.enter(Phase::Failed { message, audio }, cx);
    }

    fn enter(&mut self, phase: Phase, cx: &mut Context<Self>) {
        self.phase = phase;
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use gpui_kit as gpui;
    use gpui_kit::{AppContext as _, Entity, TestAppContext};
    use hive_core::dictation::{Error, Recipe};

    use super::{Dictation, LEVELS, Phase, Store, Transcribed, remember};

    fn settings(enabled: bool, cx: &mut TestAppContext) -> Entity<Store> {
        let store = cx.new(Store::with_held_recovery);
        store.update(cx, |store, cx| {
            store.edit_dictation(cx, |recipe| recipe.set_formatting_enabled(enabled));
        });
        store
    }

    fn unexpected_format(_: &Recipe, _: &str) -> Result<String, Error> {
        panic!("this transcript must stay local");
    }

    /// A dictation and the texts it has emitted.
    fn dictation(
        cx: &mut TestAppContext,
    ) -> (Entity<Dictation>, Arc<std::sync::Mutex<Vec<Transcribed>>>) {
        let dictation = cx.new(|_| Dictation::new());
        let texts = Arc::new(std::sync::Mutex::new(Vec::new()));
        let heard = texts.clone();
        cx.update(|cx| {
            cx.subscribe(&dictation, move |_, event: &Transcribed, _| {
                heard.lock().unwrap().push(event.clone());
            })
            .detach();
        });
        (dictation, texts)
    }

    fn audio() -> Arc<[u8]> {
        Arc::from(&b"RIFF-recording"[..])
    }

    #[test]
    fn the_waveform_keeps_only_its_newest_readings() {
        let mut levels = std::collections::VecDeque::new();
        for reading in 0..LEVELS + 3 {
            remember(&mut levels, reading as f32);
        }
        assert_eq!(levels.len(), LEVELS);
        assert_eq!(levels.front(), Some(&3.));
        assert_eq!(levels.back(), Some(&((LEVELS + 2) as f32)));
    }

    #[gpui::test]
    fn local_dictation_needs_no_provider_and_never_calls_the_formatter(cx: &mut TestAppContext) {
        let (dictation, texts) = dictation(cx);
        let store = settings(false, cx);
        dictation.update(cx, |dictation, cx| {
            dictation.transcribe_with(
                audio(),
                store,
                |_, wav| {
                    assert_eq!(wav, b"RIFF-recording");
                    Ok("Fix the login".into())
                },
                unexpected_format,
                cx,
            );
            assert!(matches!(dictation.phase(), Phase::Transcribing));
        });
        cx.run_until_parked();
        assert_eq!(
            *texts.lock().unwrap(),
            [Transcribed {
                text: "Fix the login".into(),
                formatting_failed: false
            }]
        );
        dictation.read_with(cx, |dictation, _| assert!(!dictation.is_active()));
    }

    #[gpui::test]
    fn only_the_final_formatted_text_is_delivered(cx: &mut TestAppContext) {
        let (dictation, texts) = dictation(cx);
        let store = settings(true, cx);
        dictation.update(cx, |dictation, cx| {
            dictation.transcribe_with(
                audio(),
                store,
                |_, _| Ok("fix login".into()),
                |_, text| {
                    assert_eq!(text, "fix login");
                    Ok("Fix login.".into())
                },
                cx,
            );
        });
        cx.run_until_parked();
        assert_eq!(
            *texts.lock().unwrap(),
            [Transcribed {
                text: "Fix login.".into(),
                formatting_failed: false
            }]
        );
    }

    #[gpui::test]
    fn a_formatter_failure_delivers_the_original_once_without_retry(cx: &mut TestAppContext) {
        let (dictation, texts) = dictation(cx);
        let store = settings(true, cx);
        dictation.update(cx, |dictation, cx| {
            dictation.transcribe_with(
                audio(),
                store,
                |_, _| Ok("original".into()),
                Recipe::format_text,
                cx,
            );
        });
        cx.run_until_parked();
        dictation.update(cx, |dictation, cx| {
            assert!(matches!(dictation.phase(), Phase::Idle));
            dictation.retry(cx);
        });
        assert_eq!(
            *texts.lock().unwrap(),
            [Transcribed {
                text: "original".into(),
                formatting_failed: true
            }]
        );
    }

    #[gpui::test]
    fn switching_formatting_off_during_recognition_keeps_the_text_local(cx: &mut TestAppContext) {
        let (dictation, texts) = dictation(cx);
        let store = settings(true, cx);
        dictation.update(cx, |dictation, cx| {
            dictation.transcribe_with(
                audio(),
                store.clone(),
                |_, _| Ok("original".into()),
                unexpected_format,
                cx,
            );
            store.update(cx, |store, cx| {
                store.edit_dictation(cx, |recipe| recipe.set_formatting_enabled(false));
            });
        });
        cx.run_until_parked();
        assert_eq!(
            *texts.lock().unwrap(),
            [Transcribed {
                text: "original".into(),
                formatting_failed: false
            }]
        );
    }

    #[gpui::test]
    fn cancelling_while_transcribing_never_starts_formatting(cx: &mut TestAppContext) {
        let (dictation, texts) = dictation(cx);
        let store = settings(true, cx);
        dictation.update(cx, |dictation, cx| {
            dictation.transcribe_with(
                audio(),
                store,
                |_, _| Ok("late".into()),
                unexpected_format,
                cx,
            );
            dictation.cancel(cx);
        });
        cx.run_until_parked();
        assert!(texts.lock().unwrap().is_empty());
        dictation.read_with(cx, |dictation, _| assert!(!dictation.is_active()));
    }

    #[gpui::test]
    fn cancelling_formatting_drops_the_result_and_the_original(cx: &mut TestAppContext) {
        let (dictation, texts) = dictation(cx);
        dictation.update(cx, |dictation, cx| {
            dictation.format_with("original".into(), |_| Ok("late".into()), cx);
            assert!(matches!(dictation.phase(), Phase::Formatting));
            dictation.cancel(cx);
        });
        cx.run_until_parked();
        assert!(texts.lock().unwrap().is_empty());
        dictation.read_with(cx, |dictation, _| assert!(!dictation.is_active()));
    }

    #[gpui::test]
    fn a_local_model_error_keeps_the_recording_for_another_try(cx: &mut TestAppContext) {
        let (dictation, texts) = dictation(cx);
        let store = settings(true, cx);
        dictation.update(cx, |dictation, cx| {
            dictation.transcribe_with(
                audio(),
                store,
                |_, _| Err(Error::Local("Model unavailable".into())),
                unexpected_format,
                cx,
            );
        });
        cx.run_until_parked();
        dictation.read_with(cx, |dictation, _| match dictation.phase() {
            Phase::Failed { message, audio } => {
                assert_eq!(message, "Model unavailable");
                assert_eq!(audio.as_deref(), Some(&b"RIFF-recording"[..]));
            }
            _ => panic!("the failure is shown"),
        });
        assert!(texts.lock().unwrap().is_empty());
    }

    #[gpui::test]
    fn a_recording_refused_as_it_is_offers_no_retry(cx: &mut TestAppContext) {
        let (dictation, _) = dictation(cx);
        let store = settings(true, cx);
        dictation.update(cx, |dictation, cx| {
            dictation.transcribe_with(
                audio(),
                store,
                |_, _| Err(Error::Invalid("No speech was heard.")),
                unexpected_format,
                cx,
            );
        });
        cx.run_until_parked();
        dictation.read_with(cx, |dictation, _| match dictation.phase() {
            Phase::Failed { message, audio } => {
                assert_eq!(message, "No speech was heard.");
                assert!(audio.is_none());
            }
            _ => panic!("the failure is shown"),
        });
    }

    #[gpui::test]
    fn a_dictation_at_rest_ignores_done_retry_and_cancel(cx: &mut TestAppContext) {
        let (dictation, texts) = dictation(cx);
        dictation.update(cx, |dictation, cx| {
            dictation.finish(cx);
            dictation.retry(cx);
            dictation.cancel(cx);
        });
        cx.run_until_parked();
        assert!(texts.lock().unwrap().is_empty());
        dictation.read_with(cx, |dictation, _| assert!(!dictation.is_active()));
    }

    #[gpui::test]
    fn releasing_the_key_while_the_microphone_opens_drops_the_dictation(cx: &mut TestAppContext) {
        let (dictation, texts) = dictation(cx);
        dictation.update(cx, |dictation, cx| {
            dictation.phase = Phase::Starting;
            dictation.release(cx);
            assert!(!dictation.is_active());
            // A failure stays on screen for Retry; a key coming up does not dismiss it.
            dictation.phase = Phase::Failed {
                message: "Timed out.".into(),
                audio: Some(audio()),
            };
            dictation.release(cx);
            assert!(matches!(dictation.phase(), Phase::Failed { .. }));
        });
        cx.run_until_parked();
        assert!(texts.lock().unwrap().is_empty());
    }
}
