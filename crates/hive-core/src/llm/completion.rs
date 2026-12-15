use super::{AUDIO_PROVIDERS, Provider, RequestError, request::Client};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::Deserialize;
use serde_json::json;
use std::time::Duration;
use ureq::unversioned::multipart::{Form, Part};

/// A recording is uploaded whole and read in one pass, which is slower than a text prompt.
const TRANSCRIBE_TIMEOUT: Duration = Duration::from_secs(180);
/// Output limit of a transcription; the longest recording is a few thousand tokens of text.
const TRANSCRIPT_TOKENS: u32 = 8192;
/// What the user turn says beside the recording. The instructions go in the system role:
/// a model that finds them in the same turn as the audio takes them for a writing brief,
/// and one given audio alone answers what was said instead of writing it down.
const TRANSCRIBE_REQUEST: &str = "Transcribe this recording.";

/// Reply envelopes of the provider APIs. OpenAI answers `generate` through Responses and
/// chat audio models through Chat Completions.
#[derive(Clone, Copy)]
enum Reply {
    Responses,
    Messages,
    ChatCompletion,
    GenerateContent,
}

impl Reply {
    /// The envelope each provider answers `generate` with.
    fn for_text(provider: Provider) -> Self {
        match provider {
            Provider::OpenAi => Self::Responses,
            Provider::Anthropic => Self::Messages,
            Provider::OpenRouter => Self::ChatCompletion,
            Provider::GoogleAi => Self::GenerateContent,
        }
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Response {
    status: String,
    output: Vec<Output>,
    content: Vec<Block>,
    stop_reason: Option<String>,
    choices: Vec<Choice>,
    candidates: Vec<Candidate>,
}
#[derive(Default, Deserialize)]
#[serde(default)]
struct Output {
    #[serde(rename = "type")]
    kind: String,
    content: Vec<Block>,
}
#[derive(Default, Deserialize)]
#[serde(default)]
struct Block {
    #[serde(rename = "type")]
    kind: String,
    text: String,
    thought: bool,
}
#[derive(Default, Deserialize)]
#[serde(default)]
struct Choice {
    message: ChatMessage,
    finish_reason: Option<String>,
}
#[derive(Default, Deserialize)]
#[serde(default)]
struct ChatMessage {
    content: Option<String>,
}
#[derive(Default, Deserialize)]
#[serde(default)]
struct Candidate {
    content: Content,
    #[serde(rename = "finishReason")]
    finish_reason: Option<String>,
}
#[derive(Default, Deserialize)]
#[serde(default)]
struct Content {
    parts: Vec<Block>,
}

/// Blocking: generates a single text response without tools, streaming or conversation history.
pub fn generate(provider: Provider, model: &str, prompt: &str) -> Result<String, RequestError> {
    let client = Client::new(provider, Duration::from_secs(120))?;
    let (url, body) = request(provider, model, prompt)?;
    let response: Response = client.post(&url, &body)?;
    extract(provider, Reply::for_text(provider), response)
}

/// Blocking: turns a WAV recording into text in one request with automatic language detection.
pub fn transcribe(
    provider: Provider,
    model: &str,
    prompt: &str,
    wav: &[u8],
) -> Result<String, RequestError> {
    transcribe_in_language(provider, model, prompt, &[], wav)
}

/// `languages` are the display names and ISO 639-1 codes of what the speaker talks; empty
/// leaves them to the model.
pub(crate) fn transcribe_in_language(
    provider: Provider,
    model: &str,
    prompt: &str,
    languages: &[(&str, &str)],
    wav: &[u8],
) -> Result<String, RequestError> {
    // Built before the key is read: a provider or model that cannot answer costs no Keychain
    // access and no request.
    let (url, request) = audio_request(provider, model, prompt, languages, wav)?;
    let client = Client::new(provider, TRANSCRIBE_TIMEOUT)?;
    request.send(&client, &url)
}

enum AudioRequest<'a> {
    File(Form<'a>),
    Chat(serde_json::Value, Reply),
}

impl AudioRequest<'_> {
    fn send(self, client: &Client, url: &str) -> Result<String, RequestError> {
        let no_transcript = || {
            client
                .invalid("No transcription was returned. Check the selected model or record again.")
        };
        match self {
            Self::File(form) => {
                #[derive(Deserialize)]
                struct Transcript {
                    #[serde(default)]
                    text: String,
                }
                let reply: Transcript = client.post_form(url, form)?;
                let text = reply.text.trim();
                if text.is_empty() {
                    return Err(no_transcript());
                }
                Ok(text.to_owned())
            }
            Self::Chat(body, reply) => {
                let response = client.post(url, &body)?;
                extract(client.provider, reply, response).map_err(|_| no_transcript())
            }
        }
    }
}

fn audio_request<'a>(
    provider: Provider,
    model: &'a str,
    prompt: &'a str,
    languages: &[(&str, &'a str)],
    wav: &'a [u8],
) -> Result<(String, AudioRequest<'a>), RequestError> {
    if !AUDIO_PROVIDERS.contains(&provider) {
        return Err(RequestError::Response {
            provider,
            message: "This provider does not accept audio.",
        });
    }
    if provider.uses_file_transcription(model) {
        let file = Part::bytes(wav)
            .file_name("dictation.wav")
            .mime_str("audio/wav")
            .expect("audio/wav is a valid MIME type");
        let mut form = Form::new()
            .part("file", file)
            .text("model", model)
            .text("prompt", prompt);
        for (_, code) in languages {
            form = form.text("languages[]", code);
        }
        return Ok((
            "https://api.openai.com/v1/audio/transcriptions".into(),
            AudioRequest::File(form),
        ));
    }
    let instructions;
    let prompt = if languages.is_empty() {
        prompt
    } else {
        let names: Vec<&str> = languages.iter().map(|(name, _)| *name).collect();
        instructions = format!("{prompt}\n\n{}", language_rule(&names));
        &instructions
    };
    let audio = STANDARD.encode(wav);
    if provider == Provider::GoogleAi {
        return Ok((
            google_url(model)?,
            AudioRequest::Chat(
                json!({
                    "systemInstruction":{"parts":[{"text":prompt}]},
                    "contents":[{"role":"user","parts":[
                        {"text":TRANSCRIBE_REQUEST},
                        {"inlineData":{"mimeType":"audio/wav","data":audio}},
                    ]}],
                    "generationConfig":{"maxOutputTokens":TRANSCRIPT_TOKENS},
                }),
                Reply::GenerateContent,
            ),
        ));
    }
    let messages = json!([
        {"role":"system","content":prompt},
        {"role":"user","content":[
            {"type":"text","text":TRANSCRIBE_REQUEST},
            {"type":"input_audio","input_audio":{"data":audio,"format":"wav"}},
        ]},
    ]);
    let (url, body) = if provider == Provider::OpenAi {
        (
            "https://api.openai.com/v1/chat/completions",
            // Audio models can also speak; only the text is wanted. Recordings are not kept
            // for OpenAI's distillation or evals.
            json!({"model":model,"messages":messages,"modalities":["text"],"store":false,"max_completion_tokens":TRANSCRIPT_TOKENS}),
        )
    } else {
        (
            "https://openrouter.ai/api/v1/chat/completions",
            json!({"model":model,"messages":messages,"max_tokens":TRANSCRIPT_TOKENS}),
        )
    };
    Ok((url.into(), AudioRequest::Chat(body, Reply::ChatCompletion)))
}

/// What a chat model is told about the chosen languages. A chat model left to guess writes
/// a close language (Russian for Ukrainian) or transliterates English terms into Cyrillic.
fn language_rule(names: &[&str]) -> String {
    let list = match names {
        [] => String::new(),
        [only] => (*only).to_owned(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    };
    format!(
        "The speaker talks {list}. Write every word in the language it is spoken in, with that language's own spelling and script, and never in a related language that is not named here. Keep words of any other language, such as English technical terms, in their original spelling and script. Do not translate or transliterate."
    )
}

/// The id becomes a path segment, so anything that could alter the path or query is refused.
fn google_url(model: &str) -> Result<String, RequestError> {
    if model.is_empty()
        || !model
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    {
        return Err(invalid(Provider::GoogleAi));
    }
    Ok(format!(
        "https://generativelanguage.googleapis.com/v1beta/models/{model}:generateContent"
    ))
}

fn request(
    provider: Provider,
    model: &str,
    prompt: &str,
) -> Result<(String, serde_json::Value), RequestError> {
    let messages = json!([{"role":"user","content":prompt}]);
    let (url, body) = match provider {
        Provider::OpenAi => (
            "https://api.openai.com/v1/responses".into(),
            json!({"model":model,"input":prompt,"store":false,"max_output_tokens":4096}),
        ),
        Provider::Anthropic => (
            "https://api.anthropic.com/v1/messages".into(),
            json!({"model":model,"messages":messages,"max_tokens":4096}),
        ),
        Provider::OpenRouter => (
            "https://openrouter.ai/api/v1/chat/completions".into(),
            json!({"model":model,"messages":messages,"max_tokens":4096}),
        ),
        Provider::GoogleAi => (
            google_url(model)?,
            json!({"contents":[{"role":"user","parts":[{"text":prompt}]}],"generationConfig":{"maxOutputTokens":4096}}),
        ),
    };
    Ok((url, body))
}

fn invalid(provider: Provider) -> RequestError {
    RequestError::Response {
        provider,
        message: "No complete text response was returned. Check the selected model or shorten the prompt and try again.",
    }
}

fn extract(provider: Provider, reply: Reply, response: Response) -> Result<String, RequestError> {
    let text = match reply {
        Reply::Responses if response.status == "completed" => response
            .output
            .into_iter()
            .filter(|o| o.kind == "message")
            .flat_map(|o| o.content)
            .filter(|c| c.kind == "output_text")
            .map(|c| c.text)
            .collect::<Vec<_>>()
            .join("\n"),
        Reply::Messages if response.stop_reason.as_deref() == Some("end_turn") => response
            .content
            .into_iter()
            .filter(|c| c.kind == "text")
            .map(|c| c.text)
            .collect::<Vec<_>>()
            .join("\n"),
        Reply::ChatCompletion => {
            let choice = response
                .choices
                .into_iter()
                .next()
                .ok_or_else(|| invalid(provider))?;
            if choice.finish_reason.as_deref() != Some("stop") {
                return Err(invalid(provider));
            }
            choice.message.content.unwrap_or_default()
        }
        Reply::GenerateContent => {
            let candidate = response
                .candidates
                .into_iter()
                .next()
                .ok_or_else(|| invalid(provider))?;
            if candidate.finish_reason.as_deref() != Some("STOP") {
                return Err(invalid(provider));
            }
            candidate
                .content
                .parts
                .into_iter()
                .filter(|p| !p.thought)
                .map(|p| p.text)
                .collect::<Vec<_>>()
                .join("")
        }
        _ => return Err(invalid(provider)),
    };
    if text.trim().is_empty() {
        return Err(invalid(provider));
    }
    Ok(text)
}

#[cfg(test)]
mod tests;
