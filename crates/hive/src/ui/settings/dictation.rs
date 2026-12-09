//! The Dictation page: how Hive turns your voice into text.

mod anywhere;
mod transcription;

pub(super) use anywhere::AnywhereCard;
pub(super) use transcription::TranscriptionCard;

use super::page::Page;
use super::search::Findable;

/// The Dictation settings for the settings search.
pub(super) fn findables() -> Vec<Findable> {
    [
        &transcription::TRANSCRIPTION,
        &anywhere::ANYWHERE,
        &anywhere::SHORTCUT,
        &anywhere::PASTE,
    ]
    .into_iter()
    .map(|item| Findable::setting(Page::Dictation, item))
    .collect()
}
