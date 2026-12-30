//! The Dictation page: how Hive turns your voice into text.

mod anywhere;
pub(super) mod keys;
mod transcription;

pub(super) use anywhere::AnywhereCard;
pub(super) use transcription::TranscriptionCard;

use super::page::Page;
use super::search::Findable;

/// The Dictation settings for the settings search.
pub(super) fn findables() -> Vec<Findable> {
    [
        &transcription::TRANSCRIPTION,
        &transcription::FORMATTING,
        &anywhere::ANYWHERE,
        &keys::HOLD,
        &keys::TOGGLE,
        &keys::CANCEL,
        &anywhere::PASTE,
    ]
    .into_iter()
    .map(|item| Findable::setting(Page::Dictation, item))
    .collect()
}
