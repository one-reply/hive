//! One language per finished recording. Only the model weights outlive a dictation.

use super::{Error, Language, recording};
use flate2::read::GzDecoder;
use std::{fs::File, io::Read, path::Path, sync::OnceLock};
use tinyasr::{Files, Models, Transcription, Word, lid};

const MODEL_LIMIT: u64 = 48 * 1024 * 1024;
const NO_SPEECH: &str = "No speech was recognized. Record again.";

fn model(directory: &Path, name: &str) -> Result<Vec<u8>, Error> {
    let failed = |error| Error::Local(format!("Could not read the TinyASR file {name}: {error}"));
    let file = File::open(directory.join(name)).map_err(failed)?;
    let mut bytes = Vec::new();
    GzDecoder::new(file)
        .take(MODEL_LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(failed)?;
    if bytes.len() as u64 > MODEL_LIMIT {
        return Err(Error::Local(format!("TinyASR file {name} is too large.")));
    }
    Ok(bytes)
}

fn cached_model<T>(
    cache: &'static OnceLock<T>,
    name: &str,
    load: impl FnOnce(&[u8], &[u8]) -> Result<T, &'static str>,
) -> Result<&'static T, Error> {
    if let Some(ready) = cache.get() {
        return Ok(ready);
    }
    let executable = std::env::current_exe()
        .map_err(|error| Error::Local(format!("Could not locate Hive: {error}")))?;
    let contents = executable
        .parent()
        .and_then(Path::parent)
        .ok_or(Error::Invalid("Open Hive.app to use dictation."))?;
    let directory = contents.join("Resources/tinyasr");
    let bytes = model(&directory, name)?;
    let vad = model(&directory, "silero_vad.onnx.gz")?;
    let ready = load(&bytes, &vad)
        .map_err(|error| Error::Local(format!("Could not load TinyASR file {name}: {error}")))?;
    Ok(cache.get_or_init(|| ready))
}

fn detect(samples: &[f32]) -> Result<String, Error> {
    static DETECTOR: OnceLock<lid::Model> = OnceLock::new();
    let detector = cached_model(&DETECTOR, "tinylid.bin.gz", |bytes, vad| {
        let mut detector = lid::Model::from_bytes(bytes)?;
        detector.set_vad(vad)?;
        Ok(detector)
    })?;
    let candidates: Vec<_> = Language::ALL
        .into_iter()
        .filter_map(Language::code)
        .collect();
    detector
        .detect(samples, &candidates)
        .map(|(code, _)| code)
        .ok_or(Error::Invalid(NO_SPEECH))
}

pub(super) fn transcribe(
    wav: &[u8],
    language: Language,
    vocabulary: &[String],
) -> Result<String, Error> {
    static RECOGNIZER: OnceLock<Models> = OnceLock::new();
    let audio = recording::usable(wav).map_err(Error::Invalid)?;
    let code = match language.code() {
        Some(code) => code.to_owned(),
        None => detect(&audio.samples)?,
    };
    let models = cached_model(&RECOGNIZER, "en-ru-uk.tzf.gz", |asr, vad| {
        let mut models = Models::load(Files { asr, vad })?;
        models.set_threads(4);
        Ok(models)
    })?;
    tracing::info!(
        language = code,
        seconds = audio.seconds,
        peak = audio.peak,
        speech_seconds = audio.speech_seconds,
        "transcribing a dictation locally"
    );
    let mut transcription =
        Transcription::new(models, &code, tinyasr::DEFAULT_BEAM).map_err(Error::Local)?;
    let phrases: Vec<_> = vocabulary.iter().map(String::as_str).collect();
    transcription.set_context_phrases(&phrases, tinyasr::DEFAULT_CONTEXT_SCORE);
    transcription.push(&audio.samples);
    transcription.finish();
    let text = transcript(transcription.flatten());
    if text.is_empty() {
        return Err(Error::Invalid(NO_SPEECH));
    }
    if !audio.holds(&text) {
        return Err(Error::Invalid(
            "The transcript is too long for this recording. Record again.",
        ));
    }
    Ok(text)
}

fn transcript(words: impl Iterator<Item = Word>) -> String {
    let mut text = String::new();
    for word in words {
        if !word.join && !text.is_empty() {
            text.push(' ');
        }
        text.push_str(&word.text);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_punctuation_and_joins_subwords_across_pieces() {
        let word = |text: &str, join| Word {
            text: text.into(),
            start: 0.,
            end: 0.,
            join,
        };
        let pieces = [
            vec![word("Привіт,", false), word("GP", false)],
            vec![word("UI!", true), word("Hello.", false)],
        ];
        assert_eq!(
            transcript(pieces.into_iter().flatten()),
            "Привіт, GPUI! Hello."
        );
        assert_eq!(transcript(std::iter::empty()), "");
    }

    #[test]
    fn missing_and_damaged_model_files_report_which_file_failed() {
        let root = std::env::temp_dir().join(format!("hive-asr-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let name = "broken.tzf.gz";
        assert!(model(&root, name).unwrap_err().to_string().contains(name));
        std::fs::write(root.join(name), b"\x1f\x8b").unwrap();
        assert!(model(&root, name).unwrap_err().to_string().contains(name));
        std::fs::remove_dir_all(root).unwrap();
    }
}
