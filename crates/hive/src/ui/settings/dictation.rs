//! The Dictation page: how Hive turns your voice into text.

mod transcription;

pub(super) use transcription::TranscriptionCard;

use super::page::Page;
use super::search::Findable;

/// The Dictation settings for the settings search.
pub(super) fn findables() -> Vec<Findable> {
    vec![Findable::setting(
        Page::Dictation,
        &transcription::TRANSCRIPTION,
    )]
}
