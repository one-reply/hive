//! Decode the recorder's WAV once for the silence check and local recognition.

/// Shortest recording that can hold a word.
const MIN_SECONDS: f32 = 0.3;
/// Loudness is measured in windows this long: a key click or a pop fills one or two of them,
/// a spoken syllable several.
const WINDOW_SECONDS: f32 = 0.02;
/// RMS level of a window that holds speech: -42 dBFS. Room noise on a laptop microphone sits
/// near -60 dBFS, and speech at arm's length well above -35 dBFS.
const SPEECH_LEVEL: f32 = 0.008;
/// At least one short word. A key click, a pop or a breath is louder
/// than speech, but for a few windows only.
const MIN_SPEECH_SECONDS: f32 = 0.2;
/// Most characters a transcription holds per second of recording: fast speech is about 20,
/// and the markup a model adds (punctuation, backticks) stays under 30.
const MAX_CHARACTERS_PER_SECOND: f32 = 30.;
/// Characters allowed on top of the rate, so a short phrase with a long identifier passes.
const CHARACTER_ALLOWANCE: f32 = 40.;
/// `WAVE_FORMAT_PCM`: integer samples.
const PCM: u16 = 1;

/// The audio of a WAV file.
#[derive(Debug, PartialEq)]
pub(super) struct Audio {
    pub(super) samples: Vec<f32>,
    pub(super) seconds: f32,
    pub(super) peak: f32,
    pub(super) speech_seconds: f32,
}

impl Audio {
    /// Whether this recording could have held `text`. A model given little or no speech does
    /// not stay silent: it writes paragraphs nobody said, far more than the recording lasts.
    pub(super) fn holds(&self, text: &str) -> bool {
        let limit = self.seconds * MAX_CHARACTERS_PER_SECOND + CHARACTER_ALLOWANCE;
        text.chars().count() as f32 <= limit
    }
}

/// Reads the format and the samples of a WAV file, skipping the chunks around them: Apple's
/// recorders pad the header with a `FLLR` chunk. `None` for anything that is not a WAV with
/// samples in it.
fn inspect(wav: &[u8]) -> Option<Audio> {
    let mut rest = wav.strip_prefix(b"RIFF")?.get(4..)?.strip_prefix(b"WAVE")?;
    let mut supported = false;
    while let (Some(id), Some(size)) = (rest.get(..4), rest.get(4..8)) {
        let size = u32::from_le_bytes(size.try_into().ok()?) as usize;
        let content = &rest[8..];
        if id == b"data" {
            // A recorder cut short leaves a size that runs past the end of the file.
            let samples = &content[..size.min(content.len())];
            return supported.then(|| audio(samples));
        }
        let chunk = content.get(..size)?;
        if id == b"fmt " {
            let word =
                |at: usize| Some(u16::from_le_bytes(chunk.get(at..at + 2)?.try_into().ok()?));
            let rate = u32::from_le_bytes(chunk.get(4..8)?.try_into().ok()?);
            supported = word(0)? == PCM
                && word(2)? == 1
                && rate == tinyasr::SAMPLE_RATE
                && word(12)? == 2
                && word(14)? == 16;
        }
        // Chunks are aligned to two bytes.
        rest = content.get(size + size % 2..).unwrap_or_default();
    }
    None
}

/// A window is speech when its RMS reaches [`SPEECH_LEVEL`]. The peak alone cannot
/// tell a word from a key click.
fn audio(bytes: &[u8]) -> Audio {
    let samples: Vec<_> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| f32::from(i16::from_le_bytes(*pair)) / 32_768.)
        .collect();
    let rate = tinyasr::SAMPLE_RATE as f32;
    let window = (rate * WINDOW_SECONDS) as usize;
    let mut peak = 0_f32;
    let mut spoken = 0;
    for window in samples.chunks(window) {
        let mut sum_of_squares = 0_f32;
        for &sample in window {
            peak = peak.max(sample.abs());
            sum_of_squares += sample * sample;
        }
        if sum_of_squares / window.len() as f32 >= SPEECH_LEVEL * SPEECH_LEVEL {
            spoken += window.len();
        }
    }
    Audio {
        seconds: samples.len() as f32 / rate,
        samples,
        peak,
        speech_seconds: spoken as f32 / rate,
    }
}

/// Reject silence and malformed recordings before loading the models.
pub(super) fn usable(wav: &[u8]) -> Result<Audio, &'static str> {
    let audio = inspect(wav).ok_or("The recording could not be read. Record again.")?;
    if audio.seconds < MIN_SECONDS {
        return Err("The recording is too short. Record again.");
    }
    if audio.speech_seconds < MIN_SPEECH_SECONDS {
        return Err(
            "No speech was heard in the recording. Check the input device in System Settings → Sound.",
        );
    }
    Ok(audio)
}

#[cfg(test)]
pub(super) mod tests {
    use super::{inspect, usable};

    /// A 16 kHz mono 16-bit WAV of `samples`, with the header padding Apple's recorder writes.
    pub(in crate::dictation) fn wav(samples: &[i16]) -> Vec<u8> {
        let data: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        let mut wav = b"RIFF\0\0\0\0WAVE".to_vec();
        wav.extend(b"fmt \x10\0\0\0\x01\0\x01\0");
        wav.extend(16_000_u32.to_le_bytes());
        wav.extend(32_000_u32.to_le_bytes());
        wav.extend(b"\x02\0\x10\0");
        // An odd-sized chunk, so the reader must skip its padding byte too.
        wav.extend(b"FLLR\x03\0\0\0\0\0\0\0");
        wav.extend(b"data");
        wav.extend((data.len() as u32).to_le_bytes());
        wav.extend(data);
        wav
    }

    /// A second of a tone loud enough to be speech.
    pub(in crate::dictation) fn speech() -> Vec<u8> {
        wav(&[8_000; 16_000])
    }

    #[test]
    fn a_recording_is_described_past_the_filler_chunk_of_its_header() {
        let audio = inspect(&wav(&[0, -16_384, 8_192, 0].repeat(4_000))).unwrap();
        assert_eq!(&audio.samples[..4], &[0., -0.5, 0.25, 0.]);
        assert_eq!(audio.seconds, 1.);
        let peak = audio.peak;
        assert!((peak - 0.5).abs() < 0.001, "{peak}");
    }

    #[test]
    fn only_mono_16_bit_pcm_at_16_khz_is_passed_to_the_recognizer() {
        for (offset, value) in [(20, 3), (22, 2), (24, 0), (32, 4), (34, 8)] {
            let mut other = speech();
            other[offset] = value;
            assert!(
                usable(&other).is_err(),
                "accepted invalid format at byte {offset}"
            );
        }
        let audio = inspect(&wav(&[i16::MIN, i16::MAX])).unwrap();
        assert_eq!(audio.samples, [-1., 32767. / 32768.]);
    }

    #[test]
    fn a_data_size_running_past_the_file_is_read_up_to_its_end() {
        let mut cut = speech();
        cut.truncate(cut.len() - 16_000);
        assert_eq!(inspect(&cut).unwrap().seconds, 0.5);
    }

    #[test]
    fn what_is_not_a_wav_with_samples_is_not_described() {
        let whole = speech();
        for broken in [
            &b""[..],
            b"RIFF",
            b"RIFF\0\0\0\0WAVEdata",
            b"not a recording at all, just bytes",
            // The header alone, cut before its data chunk.
            &whole[..40],
        ] {
            assert_eq!(inspect(broken), None, "{broken:?}");
        }
        // Samples without a format before them say nothing about their rate.
        assert_eq!(inspect(b"RIFF\0\0\0\0WAVEdata\x02\0\0\0\x01\x02"), None);
    }

    #[test]
    fn only_a_recording_with_speech_in_it_is_usable() {
        assert!(usable(&speech()).is_ok());
        assert!(
            usable(b"garbage")
                .unwrap_err()
                .contains("could not be read")
        );
        assert!(
            usable(&wav(&[8_000; 1_600]))
                .unwrap_err()
                .contains("too short")
        );
        // A dead input records exact zeros; a quiet room and a steady hum at -45 dBFS stay
        // under the speech level.
        for quiet in [0, 40, 184] {
            let message = usable(&wav(&[quiet; 16_000])).unwrap_err();
            assert!(message.contains("No speech"), "{quiet}: {message}");
        }
    }

    /// One second of room noise with `loud` samples of speech-level sound in the middle.
    fn noise_with(loud: usize) -> Vec<u8> {
        let mut samples = [40_i16, -40].repeat(8_000);
        for sample in &mut samples[4_000..4_000 + loud] {
            *sample = if *sample > 0 { 8_000 } else { -8_000 };
        }
        wav(&samples)
    }

    #[test]
    fn a_click_or_a_breath_in_silence_is_not_speech() {
        // 10 ms and 150 ms: louder than any speech, but too brief to be a word.
        for loud in [160, 2_400] {
            let audio = inspect(&noise_with(loud)).unwrap();
            assert!(audio.peak > 0.2, "{loud}");
            let message = usable(&noise_with(loud)).unwrap_err();
            assert!(message.contains("No speech"), "{loud}: {message}");
        }
        // A quarter of a second is a short word.
        let word = usable(&noise_with(4_000)).unwrap();
        let speech = word.speech_seconds;
        assert!((speech - 0.25).abs() < 0.03, "{speech}");
    }

    #[test]
    fn a_recording_holds_text_in_proportion_to_its_length() {
        let audio =
            |seconds: f32| inspect(&wav(&vec![8_000; (seconds * 16_000.) as usize])).unwrap();
        // What a model invented for a second and a half of near silence.
        let invented = "Також не забудь прогнати `npm test`, щоб переконатися, що всі тести проходять. \
            Це важливо перед тим, як робити коміт.\n\nНу і, звісно, якщо щось буде не так, \
            краще створити додатковий коміт із виправленнями, щоб усе було чисто.\n\n\
            Думаю, це все. Якщо з'являться питання — пиши.";
        assert!(!audio(1.4).holds(invented));
        assert!(!audio(3.8).holds(invented));
        assert!(
            audio(15.).holds(invented),
            "said slowly, it is a plausible transcription"
        );
        assert!(audio(0.5).holds("Запусти `cargo test --workspace`."));
    }
}
