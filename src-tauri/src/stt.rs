//! Speech to text over any OpenAI-compatible transcription endpoint (Groq, a local
//! whisper server, ...) or an audio-capable OpenRouter chat model, plus the model
//! catalogue the settings picker reads.

use std::collections::HashMap;
use std::sync::Mutex;

use base64::Engine;

use crate::model::{ModelInfo, Providers};

/// Base urls up to and including the version segment; every call appends its path.
pub const GROQ_BASE: &str = "https://api.groq.com/openai/v1";
pub const OPENROUTER_BASE: &str = "https://openrouter.ai/api/v1";
const TIMEOUT_SECS: u64 = 25;
/// How long a fetched model list stays valid.
const MODEL_CACHE_MS: i64 = 10 * 60 * 1000;

const OPENROUTER_SYSTEM: &str = "You are a transcription engine. Output only the verbatim transcript, no quotes, no commentary. If the audio is silent output an empty string.";

pub struct SttRequest<'a> {
    pub wav: &'a [u8],
    /// The language the user speaks, or `None` for provider auto-detection.
    pub language: Option<&'a str>,
    /// Dictionary words handed to the model as a vocabulary hint.
    pub vocabulary: &'a [String],
    /// A few screen terms for clips shorter than PROMPT_MIN_AUDIO_SECS, where the
    /// whole vocabulary stays out of the prompt (`screen_context::short_terms`).
    pub short_vocabulary: &'a [String],
    /// Partial requests come from the live transcript while recording.
    pub partial: bool,
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout(std::time::Duration::from_secs(TIMEOUT_SECS))
        .build()
}

/// Glue a base url and a path together without doubling or losing the slash.
pub fn join_url(base: &str, path: &str) -> String {
    format!("{}/{}", base.trim().trim_end_matches('/'), path.trim_start_matches('/'))
}

/// Whisper reads at most 224 prompt tokens and silently drops the front of a
/// longer prompt. 600 characters stay below that for German and English text.
const PROMPT_MAX_CHARS: usize = 600;
/// How much of the previous transcript is carried over as context.
const CONTEXT_MAX_CHARS: usize = 200;

/// Below this much audio the vocabulary sentence stays out of the prompt.
/// Measured on Groq turbo with Remo's real prompt: on 1.6 to 8 s clips it made
/// Whisper drop or swap words ("bei jedem Projekt, was ich mache, ich will das
/// immer" came back as "Ich will das immer."), at 12 s it changed nothing.
const PROMPT_MIN_AUDIO_SECS: f32 = 10.0;

/// Length of one of our 16 kHz mono 16 bit WAVs.
fn wav_seconds(wav: &[u8]) -> f32 {
    wav.len().saturating_sub(44) as f32 / (16_000.0 * 2.0)
}

/// Dictionary words, trimmed, without blanks and duplicates, in their order.
/// An entry without a single letter or digit (a "." that maps a watermark away)
/// is a replacement rule, not a word: in the prompt Whisper copied it and
/// answered short clips with a bare ".".
fn clean_vocabulary(vocabulary: &[String]) -> Vec<&str> {
    let mut out: Vec<&str> = Vec::new();
    for word in vocabulary {
        let word = word.trim();
        if !word.chars().any(char::is_alphanumeric) || out.iter().any(|w| w.eq_ignore_ascii_case(word)) {
            continue;
        }
        out.push(word);
    }
    out
}

/// Vocabulary joined into a plain list, capped at `max_chars`.
fn vocabulary_list(vocabulary: &[String], max_chars: usize) -> String {
    let mut out = String::new();
    for word in clean_vocabulary(vocabulary) {
        if out.chars().count() + word.chars().count() + 2 > max_chars {
            break;
        }
        if !out.is_empty() {
            out.push_str(", ");
        }
        out.push_str(word);
    }
    out
}

/// The end of the previous transcript, at most CONTEXT_MAX_CHARS long and
/// starting on a word boundary.
fn context_tail(context: Option<&str>) -> String {
    let Some(context) = context else { return String::new() };
    let context = context.split_whitespace().collect::<Vec<_>>().join(" ");
    let count = context.chars().count();
    if count <= CONTEXT_MAX_CHARS {
        return context;
    }
    let tail: String = context.chars().skip(count - CONTEXT_MAX_CHARS).collect();
    // Drop the word the cut landed in.
    match tail.split_once(' ') {
        Some((_, rest)) if !rest.is_empty() => rest.to_string(),
        _ => tail,
    }
}

/// Whisper treats the prompt as the text spoken right before the audio: it
/// copies its language, spelling, casing and punctuation. A bare word list
/// therefore teaches it to write bare word lists, so the vocabulary goes into a
/// short natural sentence in the spoken language, and the end of the previous
/// transcript (hands-free segments) follows it, closest to the new audio.
const PROMPT_OPENING_DE: &str = "Hallo, heute geht es um ";
const PROMPT_OPENING_EN: &str = "Hello, today we talk about ";

#[cfg(test)]
fn whisper_prompt(language: Option<&str>, vocabulary: &[String], context: Option<&str>) -> String {
    prompt_parts(language, vocabulary, context).0
}

/// The whole prompt plus its vocabulary sentence alone (empty without
/// vocabulary), so the echo check knows exactly what Whisper might repeat.
fn prompt_parts(language: Option<&str>, vocabulary: &[String], context: Option<&str>) -> (String, String) {
    let german = language.map(|l| l.trim().to_ascii_lowercase().starts_with("de")).unwrap_or(false);
    let (opening, last_joiner) = if german {
        (PROMPT_OPENING_DE, " und ")
    } else {
        (PROMPT_OPENING_EN, " and ")
    };
    let context = context_tail(context);
    let budget = PROMPT_MAX_CHARS
        .saturating_sub(context.chars().count() + 1)
        .saturating_sub(opening.chars().count() + last_joiner.chars().count() + 1);

    let mut words: Vec<&str> = Vec::new();
    let mut used = 0;
    for word in clean_vocabulary(vocabulary) {
        let cost = word.chars().count() + 2;
        if used + cost > budget {
            break;
        }
        used += cost;
        words.push(word);
    }

    let mut sentence = String::new();
    if let Some((last, rest)) = words.split_last() {
        sentence.push_str(opening);
        if !rest.is_empty() {
            sentence.push_str(&rest.join(", "));
            sentence.push_str(last_joiner);
        }
        sentence.push_str(last);
        sentence.push('.');
    }
    let full = match (sentence.is_empty(), context.is_empty()) {
        (_, true) => sentence.clone(),
        (true, false) => context,
        (false, false) => format!("{sentence} {context}"),
    };
    (full, sentence)
}

/// The vocabulary that goes into a Whisper prompt for this audio: for short clips
/// (see PROMPT_MIN_AUDIO_SECS) only the few screen terms of `short_vocabulary`.
fn prompt_vocabulary<'a>(req: &SttRequest<'a>) -> &'a [String] {
    if wav_seconds(req.wav) >= PROMPT_MIN_AUDIO_SECS {
        req.vocabulary
    } else {
        req.short_vocabulary
    }
}

/// Which provider handles this request.
fn pick_provider(p: &Providers) -> Result<&'static str, String> {
    let groq = !p.groq_api_key.trim().is_empty();
    let openrouter = !p.openrouter_api_key.trim().is_empty();
    match p.stt_provider.as_str() {
        "groq" => {
            if groq {
                Ok("groq")
            } else {
                Err("No Groq API key is set. Add one in Settings.".into())
            }
        }
        "openrouter" => {
            if openrouter {
                Ok("openrouter")
            } else {
                Err("No OpenRouter API key is set. Add one in Settings.".into())
            }
        }
        "custom" => {
            if p.custom_stt_base_url.trim().is_empty() {
                Err("No address is set for your transcription server. Add one in Settings.".into())
            } else if p.custom_stt_model.trim().is_empty() {
                Err("No model is selected for your transcription server. Pick one in Settings.".into())
            } else {
                Ok("custom")
            }
        }
        // "auto" never reaches for a custom server: that stays a deliberate choice.
        _ => {
            if groq {
                Ok("groq")
            } else if openrouter {
                Ok("openrouter")
            } else {
                Err("No API key is set. Add a Groq or OpenRouter key in Settings.".into())
            }
        }
    }
}

pub fn transcribe(providers: &Providers, req: SttRequest) -> Result<String, String> {
    transcribe_with_context(providers, req, None)
}

/// Like `transcribe`, plus the text spoken right before this audio (the
/// transcript of the previous hands-free segment or everything so far). Its
/// last ~200 characters are handed to the model so a sentence that crosses a
/// segment border keeps its casing, punctuation and spelling. `None` or an
/// empty string behaves exactly like `transcribe`.
pub fn transcribe_with_context(
    providers: &Providers,
    req: SttRequest,
    context: Option<&str>,
) -> Result<String, String> {
    let text = transcribe_once(providers, &req, context)?;
    if req.partial {
        return Ok(text);
    }
    let foreign = foreign_letters(&text);
    if foreign == 0 {
        return Ok(text);
    }
    // Groq answered short, mumbled German with Icelandic about once in 160
    // dictations although `language=de` was sent ("Öfni mér þín link." for
    // "Öffne mir den Link"). One more try without prompt and context, on Groq
    // with the full large-v3 model, and the cleaner answer wins.
    let mut retry_providers = providers.clone();
    if retry_providers.groq_model.trim() != GROQ_RETRY_MODEL {
        retry_providers.groq_model = GROQ_RETRY_MODEL.to_string();
    }
    log::warn!(
        "transcript has {foreign} letters that are neither German nor English (language {:?}, provider {}), retrying",
        req.language,
        providers.stt_provider
    );
    let retry_req = SttRequest { wav: req.wav, language: req.language, vocabulary: &[], short_vocabulary: &[], partial: false };
    match transcribe_once(&retry_providers, &retry_req, None) {
        Ok(retry) => {
            let left = foreign_letters(&retry);
            if left < foreign && !retry.trim().is_empty() {
                log::info!("the retry came back with {left} foreign letters, using it");
                Ok(retry)
            } else {
                log::warn!("the retry did not help ({left} foreign letters), keeping the first transcript");
                Ok(text)
            }
        }
        Err(error) => {
            log::warn!("the retry failed ({error}), keeping the first transcript");
            Ok(text)
        }
    }
}

/// Groq model for the retry of a transcript in the wrong language.
const GROQ_RETRY_MODEL: &str = "whisper-large-v3";

/// Letters a German or English dictation never contains: Nordic and Icelandic
/// (also the acute vowels), Turkish, Polish, Czech and other Latin extras, plus
/// any letter outside the Latin script. A count above zero means the
/// transcriber slipped into another language. Checked against Remo's 3965
/// dictations: 21 flagged, all Icelandic gibberish, no false alarm (é, è, à, ç
/// and ñ stay allowed for loanwords like Café).
pub fn foreign_letters(text: &str) -> usize {
    const FOREIGN_LATIN: &str = "þÞðÐæÆøØåÅáÁíÍóÓúÚýÝğĞşŞıİłŁőŐűŰřŘěĚůŮąĄęĘćĆńŃśŚźŹżŻțȚșȘăĂ";
    text.chars()
        .filter(|&c| {
            c.is_alphabetic() && (FOREIGN_LATIN.contains(c) || !matches!(c, '\u{0}'..='\u{024F}' | '\u{1E00}'..='\u{1EFF}'))
        })
        .count()
}

/// One transcription without the wrong-language check.
fn transcribe_once(providers: &Providers, req: &SttRequest, context: Option<&str>) -> Result<String, String> {
    if req.wav.len() < 1024 {
        return Ok(String::new());
    }
    let context = context.map(str::trim).filter(|c| !c.is_empty());
    // No level normalization here: an A/B test with speech at -24 dB gave the
    // exact same Groq transcripts with and without an 8x lift.
    match pick_provider(providers)? {
        "groq" => match transcribe_openai_compatible(
            GROQ_BASE,
            &providers.groq_api_key,
            &providers.groq_model,
            req,
            context,
            "Groq",
        ) {
            // Groq's free tier allows about 20 requests per minute. When it pushes back,
            // fall back to OpenRouter for this request instead of losing the dictation.
            Err(message) if message.contains("rate limited") && !providers.openrouter_api_key.trim().is_empty() => {
                log::warn!("groq rate limited, falling back to openrouter for this request");
                transcribe_openrouter(providers, req, context)
            }
            other => other,
        },
        "custom" => {
            if providers.custom_stt_api == "whisper_cpp" {
                transcribe_whisper_cpp(&providers.custom_stt_base_url, req, context)
            } else {
                transcribe_openai_compatible(
                    &providers.custom_stt_base_url,
                    &providers.custom_stt_api_key,
                    &providers.custom_stt_model,
                    req,
                    context,
                    "Your server",
                )
            }
        }
        _ => transcribe_openrouter(providers, req, context),
    }
}

// ---------- OpenAI-compatible transcription (Groq, whisper.cpp server, Speaches, ...) ----------

/// Build a multipart/form-data body by hand: text fields plus the WAV file.
fn multipart_body(boundary: &str, fields: &[(&str, &str)], wav: &[u8]) -> Vec<u8> {
    let mut body: Vec<u8> = Vec::with_capacity(wav.len() + 1024);
    for (name, value) in fields {
        body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        body.extend_from_slice(
            format!("Content-Disposition: form-data; name=\"{name}\"\r\n\r\n").as_bytes(),
        );
        body.extend_from_slice(value.as_bytes());
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    body.extend_from_slice(
        b"Content-Disposition: form-data; name=\"file\"; filename=\"audio.wav\"\r\nContent-Type: audio/wav\r\n\r\n",
    );
    body.extend_from_slice(wav);
    body.extend_from_slice(b"\r\n");
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    body
}

/// POST {base_url}/audio/transcriptions as multipart. Works with Groq and with every
/// local OpenAI-compatible server (whisper.cpp server, faster-whisper-server, Speaches,
/// LM Studio, LocalAI). An empty key means the endpoint gets no Authorization header.
fn transcribe_openai_compatible(
    base_url: &str,
    api_key: &str,
    model: &str,
    req: &SttRequest,
    context: Option<&str>,
    label: &str,
) -> Result<String, String> {
    let boundary = format!("----spechy{}", crate::model::now_ms());
    let (prompt, sentence) = prompt_parts(req.language, prompt_vocabulary(req), context);
    let model = model.trim();
    let mut fields: Vec<(&str, &str)> = vec![
        ("model", model),
        ("response_format", "json"),
        ("temperature", "0"),
    ];
    if let Some(language) = req.language {
        fields.push(("language", language));
    }
    if !prompt.is_empty() {
        fields.push(("prompt", prompt.as_str()));
    }
    let body = multipart_body(&boundary, &fields, req.wav);

    let mut request = agent()
        .post(&join_url(base_url, "audio/transcriptions"))
        .set("Content-Type", &format!("multipart/form-data; boundary={boundary}"));
    if !api_key.trim().is_empty() {
        request = request.set("Authorization", &format!("Bearer {}", api_key.trim()));
    }

    let json: serde_json::Value = match request.send_bytes(&body) {
        Ok(r) => r.into_json().map_err(|e| format!("{label} sent an unreadable answer: {e}"))?,
        Err(e) => return Err(map_error(label, e)),
    };
    let text = json.get("text").and_then(|v| v.as_str()).unwrap_or_default().trim().to_string();
    Ok(strip_prompt_echo(&text, &sentence))
}

/// On noise without speech Whisper often answers with its own prompt, word for word
/// (measured with Groq: four seconds of noise came back as "Hallo, heute geht es um
/// Spechy, Hermes und Claude."). Such an echo is removed; Groq reports no usable
/// no-speech probability for it, so the text itself is the only signal.
/// `sentence` is the vocabulary sentence of the prompt alone: the context tail after
/// it is real earlier speech and may legitimately repeat. Without vocabulary
/// nothing is stripped.
fn strip_prompt_echo(text: &str, sentence: &str) -> String {
    let mut out = text.to_string();
    let sentence = sentence.trim();
    if sentence.is_empty() {
        return out;
    }
    let lower_sentence = sentence.to_lowercase();
    let lower = out.to_lowercase();
    // Byte offsets of the lowercase copy match the original only while lowercasing
    // keeps the length; otherwise leave the text alone.
    let Some(at) = lower.find(&lower_sentence).filter(|_| lower.len() == out.len()) else {
        return out;
    };
    out.replace_range(at..at + lower_sentence.len(), "");
    log::info!("removed an echo of the transcription prompt");
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

// ---------- whisper.cpp server ----------

/// whisper.cpp is not OpenAI compatible: it serves `POST /inference` and answers
/// with `{"text": ...}`. The model is the one the server was started with, so no
/// model field is sent.
fn transcribe_whisper_cpp(base_url: &str, req: &SttRequest, context: Option<&str>) -> Result<String, String> {
    let label = "Your server";
    let boundary = format!("----spechy{}", crate::model::now_ms());
    let (prompt, sentence) = prompt_parts(req.language, prompt_vocabulary(req), context);
    let mut fields: Vec<(&str, &str)> = vec![("response_format", "json"), ("temperature", "0")];
    if let Some(language) = req.language {
        fields.push(("language", language));
    }
    if !prompt.is_empty() {
        fields.push(("prompt", prompt.as_str()));
    }
    let body = multipart_body(&boundary, &fields, req.wav);

    let json: serde_json::Value = match agent()
        .post(&join_url(base_url, "inference"))
        .set("Content-Type", &format!("multipart/form-data; boundary={boundary}"))
        .send_bytes(&body)
    {
        Ok(r) => r.into_json().map_err(|e| format!("{label} sent an unreadable answer: {e}"))?,
        Err(e) => return Err(map_error(label, e)),
    };
    let text = json.get("text").and_then(|v| v.as_str()).unwrap_or_default().trim().to_string();
    Ok(strip_prompt_echo(&text, &sentence))
}

// ---------- OpenRouter ----------

/// The text instruction that goes next to the audio for a chat model.
fn openrouter_instruction(req: &SttRequest, context: Option<&str>) -> String {
    let mut instruction = String::from(
        "Transcribe this audio verbatim, with normal capitalization and punctuation.",
    );
    if let Some(language) = req.language {
        instruction.push_str(&format!(" The language is {language}. Transcribe in that language, never translate."));
    }
    let vocabulary = vocabulary_list(req.vocabulary, PROMPT_MAX_CHARS);
    if !vocabulary.is_empty() {
        instruction.push_str(&format!(" Expected terms, spell them exactly like this: {vocabulary}."));
    }
    let context = context_tail(context);
    if !context.is_empty() {
        instruction.push_str(&format!(
            " Previous text, only for context, do not repeat it: \"{context}\""
        ));
    }
    if req.partial {
        instruction.push_str(" The recording may end mid sentence, transcribe what is there.");
    }
    instruction
}

fn transcribe_openrouter(p: &Providers, req: &SttRequest, context: Option<&str>) -> Result<String, String> {
    let audio = base64::engine::general_purpose::STANDARD.encode(req.wav);
    let instruction = openrouter_instruction(req, context);

    let payload = serde_json::json!({
        "model": p.openrouter_stt_model,
        "temperature": 0,
        "messages": [
            { "role": "system", "content": OPENROUTER_SYSTEM },
            { "role": "user", "content": [
                { "type": "input_audio", "input_audio": { "data": audio, "format": "wav" } },
                { "type": "text", "text": instruction }
            ]}
        ]
    });

    let response = agent()
        .post(&join_url(OPENROUTER_BASE, "chat/completions"))
        .set("Authorization", &format!("Bearer {}", p.openrouter_api_key.trim()))
        .set("Content-Type", "application/json")
        .set("HTTP-Referer", "https://remos.systems")
        .set("X-Title", "Spechy")
        .send_json(payload);

    let json: serde_json::Value = match response {
        Ok(r) => r.into_json().map_err(|e| format!("OpenRouter sent an unreadable answer: {e}"))?,
        Err(e) => return Err(map_error("OpenRouter", e)),
    };
    Ok(chat_content(&json).trim().to_string())
}

/// First choice message content of an OpenAI-style chat completion.
pub fn chat_content(json: &serde_json::Value) -> String {
    json.get("choices")
        .and_then(|c| c.get(0))
        .and_then(|c| c.get("message"))
        .and_then(|m| m.get("content"))
        .and_then(|c| c.as_str())
        .unwrap_or_default()
        .to_string()
}

// ---------- Errors and key test ----------

/// Turn a ureq error into something a person can act on.
pub fn map_error(provider: &str, err: ureq::Error) -> String {
    match err {
        ureq::Error::Status(code, response) => {
            let detail = response
                .into_string()
                .ok()
                .and_then(|body| {
                    serde_json::from_str::<serde_json::Value>(&body)
                        .ok()
                        .and_then(|v| {
                            v.get("error")
                                .and_then(|e| e.get("message"))
                                .and_then(|m| m.as_str())
                                .map(|s| s.to_string())
                        })
                })
                .unwrap_or_default();
            match code {
                401 | 403 => format!("{provider}: invalid API key"),
                402 => format!("{provider}: out of credits"),
                413 => format!("{provider}: the recording is too long"),
                429 => format!("{provider}: rate limited, try again"),
                500..=599 => format!("{provider}: the service is having trouble, try again"),
                _ if !detail.is_empty() => format!("{provider}: {detail}"),
                _ => format!("{provider}: request failed ({code})"),
            }
        }
        ureq::Error::Transport(t) => format!("{provider}: no connection ({t})"),
    }
}

/// GET {base_url}/models as JSON. Only OpenRouter gets its extra courtesy headers.
fn fetch_models_json(base_url: &str, key: &str, label: &str, openrouter: bool) -> Result<serde_json::Value, String> {
    let mut request = agent().get(&join_url(base_url, "models"));
    if !key.trim().is_empty() {
        request = request.set("Authorization", &format!("Bearer {}", key.trim()));
    }
    if openrouter {
        request = request.set("HTTP-Referer", "https://remos.systems").set("X-Title", "Spechy");
    }
    match request.call() {
        Ok(r) => r
            .into_json()
            .map_err(|e| format!("{label} sent an unreadable answer: {e}")),
        Err(e) => Err(map_error(label, e)),
    }
}

/// Lightweight check against the models endpoint of a provider.
pub fn test_key(provider: &str, key: &str) -> Result<String, String> {
    // whisper.cpp lists no models; its health endpoint is the honest check.
    if provider == "custom_stt" {
        let p = crate::settings::current().providers;
        if p.custom_stt_api == "whisper_cpp" {
            if p.custom_stt_base_url.trim().is_empty() {
                return Err("Enter the server address first".into());
            }
            return match agent().get(&join_url(&p.custom_stt_base_url, "health")).call() {
                Ok(response) if response.status() == 200 => Ok("OK (whisper.cpp server)".into()),
                Ok(response) => Err(format!("Your server answered with {}.", response.status())),
                Err(e) => Err(map_error("Your server", e)),
            };
        }
    }

    let (base, key, label, openrouter) = match provider {
        "groq" => (GROQ_BASE.to_string(), key.trim().to_string(), "Groq", false),
        "openrouter" => (OPENROUTER_BASE.to_string(), key.trim().to_string(), "OpenRouter", true),
        "custom_stt" | "custom_polish" => {
            let p = crate::settings::current().providers;
            let base = if provider == "custom_stt" { p.custom_stt_base_url } else { p.custom_polish_base_url };
            if base.trim().is_empty() {
                return Err("Enter the server address first".into());
            }
            (base, key.trim().to_string(), "Your server", false)
        }
        other => return Err(format!("Unknown provider: {other}")),
    };
    if key.is_empty() && !provider.starts_with("custom") {
        return Err("The key is empty".into());
    }

    match fetch_models_json(&base, &key, label, openrouter) {
        Ok(json) => {
            let count = json.get("data").and_then(|d| d.as_array()).map(|a| a.len()).unwrap_or(0);
            Ok(format!("OK ({count} models)"))
        }
        // A local server may not list models at all; a reachable base url is good enough.
        Err(e) if provider.starts_with("custom") => match agent().request("HEAD", base.trim()).call() {
            Ok(_) => Ok("OK (server answers, but it lists no models)".into()),
            Err(_) => Err(e),
        },
        Err(e) => Err(e),
    }
}

// ---------- Model catalogue ----------

/// provider key -> (fetched at, models). Kept for MODEL_CACHE_MS so opening the
/// picker a second time does not hit the network again.
static MODEL_CACHE: Mutex<Option<HashMap<String, (i64, Vec<ModelInfo>)>>> = Mutex::new(None);

fn cached_models(provider: &str) -> Option<Vec<ModelInfo>> {
    let guard = MODEL_CACHE.lock().ok()?;
    let (at, models) = guard.as_ref()?.get(provider)?;
    if crate::model::now_ms() - at > MODEL_CACHE_MS {
        return None;
    }
    Some(models.clone())
}

fn cache_models(provider: &str, models: &[ModelInfo]) {
    if let Ok(mut guard) = MODEL_CACHE.lock() {
        guard
            .get_or_insert_with(HashMap::new)
            .insert(provider.to_string(), (crate::model::now_ms(), models.to_vec()));
    }
}

/// Turn one provider's models payload into our flat list.
fn parse_models(json: &serde_json::Value, kind: &str) -> Vec<ModelInfo> {
    let empty = vec![];
    let data = json.get("data").and_then(|d| d.as_array()).unwrap_or(&empty);
    let mut out: Vec<ModelInfo> = data
        .iter()
        .filter_map(|m| {
            let id = m.get("id").and_then(|v| v.as_str())?.to_string();
            if id.is_empty() {
                return None;
            }
            let name = m
                .get("name")
                .and_then(|v| v.as_str())
                .filter(|n| !n.is_empty())
                .unwrap_or(&id)
                .to_string();
            let (audio, free) = match kind {
                "openrouter" => {
                    let audio = m
                        .get("architecture")
                        .and_then(|a| a.get("input_modalities"))
                        .and_then(|v| v.as_array())
                        .map(|list| list.iter().any(|v| v.as_str() == Some("audio")))
                        .unwrap_or(false);
                    let free = m
                        .get("pricing")
                        .and_then(|p| p.get("prompt"))
                        .and_then(|v| v.as_str())
                        .map(|p| p == "0")
                        .unwrap_or(false);
                    (audio, free)
                }
                "groq" => (id.contains("whisper"), false),
                // A local server tells us nothing about modalities or price.
                _ => (false, false),
            };
            Some(ModelInfo { id, name, audio, free })
        })
        .collect();
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

/// Every model a provider offers. `provider` is "groq", "openrouter", "custom_stt"
/// or "custom_polish"; the custom ones read their base url from the settings.
pub fn list_models(provider: &str, refresh: bool) -> Result<Vec<ModelInfo>, String> {
    // whisper.cpp cannot list its models, so offer the downloaded ones instead.
    if provider == "custom_stt" && crate::settings::current().providers.custom_stt_api == "whisper_cpp" {
        return Ok(crate::local_models::installed_models());
    }
    if !refresh {
        if let Some(hit) = cached_models(provider) {
            return Ok(hit);
        }
    }
    let p = crate::settings::current().providers;
    let (base, key, label, kind) = match provider {
        "groq" => (GROQ_BASE.to_string(), p.groq_api_key, "Groq", "groq"),
        "openrouter" => (OPENROUTER_BASE.to_string(), p.openrouter_api_key, "OpenRouter", "openrouter"),
        "custom_stt" => (p.custom_stt_base_url, p.custom_stt_api_key, "Your server", "custom"),
        "custom_polish" => (p.custom_polish_base_url, p.custom_polish_api_key, "Your server", "custom"),
        other => return Err(format!("Unknown provider: {other}")),
    };
    if base.trim().is_empty() {
        return Err("No server address is set yet".into());
    }
    if key.trim().is_empty() && kind != "custom" {
        return Err(format!("No {label} API key is set yet"));
    }
    let json = fetch_models_json(&base, &key, label, kind == "openrouter")?;
    let models = parse_models(&json, kind);
    cache_models(provider, &models);
    Ok(models)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(list: &[&str]) -> Vec<String> {
        list.iter().map(|w| w.to_string()).collect()
    }

    #[test]
    fn vocabulary_list_joins_dedupes_and_caps() {
        let list = words(&["Spechy", "", "AI-OS", " spechy "]);
        assert_eq!(vocabulary_list(&list, PROMPT_MAX_CHARS), "Spechy, AI-OS");
        let many: Vec<String> = (0..500).map(|i| format!("word{i}")).collect();
        assert!(vocabulary_list(&many, PROMPT_MAX_CHARS).chars().count() <= PROMPT_MAX_CHARS);
    }

    #[test]
    fn whisper_prompt_is_a_sentence_in_the_spoken_language() {
        let list = words(&["Spechy", "AI-OS", "Groq"]);
        assert_eq!(
            whisper_prompt(Some("de"), &list, None),
            "Hallo, heute geht es um Spechy, AI-OS und Groq."
        );
        assert_eq!(
            whisper_prompt(Some("en"), &list, None),
            "Hello, today we talk about Spechy, AI-OS and Groq."
        );
        assert_eq!(
            whisper_prompt(None, &words(&["Tauri"]), None),
            "Hello, today we talk about Tauri."
        );
        // Nothing to say: no prompt at all, so the model is not nudged.
        assert_eq!(whisper_prompt(Some("de"), &[], None), "");
        assert_eq!(whisper_prompt(Some("de"), &[], Some("   ")), "");
    }

    #[test]
    fn an_echo_of_the_prompt_is_removed() {
        let (_, sentence) = prompt_parts(Some("de"), &words(&["Spechy", "Hermes", "Claude"]), Some("Davor gesagt."));
        // Measured with Groq: noise alone came back as the vocabulary sentence.
        assert_eq!(strip_prompt_echo("Hallo, heute geht es um Spechy, Hermes und Claude.", &sentence), "");
        assert_eq!(strip_prompt_echo("Das passt so. hallo, heute geht es um spechy, hermes und claude.", &sentence), "Das passt so.");
        // Real speech that only starts the same way stays.
        assert_eq!(strip_prompt_echo("Hallo, heute geht es um das Meeting.", &sentence), "Hallo, heute geht es um das Meeting.");
        // Without vocabulary the prompt is only earlier speech: nothing is stripped.
        let (_, none) = prompt_parts(Some("de"), &[], Some("Davor gesagt."));
        assert_eq!(strip_prompt_echo("Davor gesagt. Weiter.", &none), "Davor gesagt. Weiter.");
    }

    #[test]
    fn an_echo_is_found_even_with_a_dotted_word_in_the_vocabulary() {
        // The old check cut the sentence at its first period, inside "Node.js".
        let (_, sentence) = prompt_parts(Some("de"), &words(&["Node.js", "Spechy"]), None);
        assert_eq!(strip_prompt_echo("Hallo, heute geht es um Node.js und Spechy.", &sentence), "");
    }

    #[test]
    fn vocabulary_without_letters_stays_out_of_the_prompt() {
        // Remo's dictionary maps a watermark to "."; in the prompt Whisper
        // answered short clips with a bare ".".
        let prompt = whisper_prompt(Some("de"), &words(&["zeron", ".", "-", "hoot"]), None);
        assert_eq!(prompt, "Hallo, heute geht es um zeron und hoot.");
    }

    #[test]
    fn short_audio_gets_no_vocabulary_prompt() {
        let vocabulary = words(&["Spechy"]);
        let short = vec![0u8; 44 + 32_000 * 3];
        let long = vec![0u8; 44 + 32_000 * 11];
        let short_req = SttRequest { wav: &short, language: Some("de"), vocabulary: &vocabulary, short_vocabulary: &[], partial: false };
        let long_req = SttRequest { wav: &long, language: Some("de"), vocabulary: &vocabulary, short_vocabulary: &[], partial: false };
        assert!(prompt_vocabulary(&short_req).is_empty());
        assert_eq!(prompt_vocabulary(&long_req), vocabulary.as_slice());
        // Short clips get only the few screen terms, long ones the whole vocabulary.
        let few = words(&["Kowalczyk"]);
        let short_req = SttRequest { wav: &short, language: Some("de"), vocabulary: &vocabulary, short_vocabulary: &few, partial: false };
        let long_req = SttRequest { wav: &long, language: Some("de"), vocabulary: &vocabulary, short_vocabulary: &few, partial: false };
        assert_eq!(prompt_vocabulary(&short_req), few.as_slice());
        assert_eq!(prompt_vocabulary(&long_req), vocabulary.as_slice());
    }

    #[test]
    fn foreign_letters_catch_the_icelandic_slips_only() {
        // Real transcripts from Remo's history.
        for slip in ["Öfni mér þín link.", "Ja, innan tíasta.", "Þið tilði huffna of um kopp.", "Ok, ja, kanntu að sýkja?"] {
            assert!(foreign_letters(slip) > 0, "{slip}");
        }
        for fine in [
            "Öffne mir den Link, ich schicke die Datei später.",
            "Das Café hat à la carte, Señor, und die Façade ist neu.",
            "Check the build again, it's fine.",
            "Größe, Straße, Übung, Äpfel",
        ] {
            assert_eq!(foreign_letters(fine), 0, "{fine}");
        }
        assert!(foreign_letters("Привет") > 0);
    }

    #[test]
    fn whisper_prompt_appends_the_tail_of_the_previous_text() {
        let list = words(&["Spechy"]);
        assert_eq!(
            whisper_prompt(Some("de"), &list, Some("Das war der erste Teil.")),
            "Hallo, heute geht es um Spechy. Das war der erste Teil."
        );
        assert_eq!(whisper_prompt(Some("de"), &[], Some("Nur Kontext.")), "Nur Kontext.");

        let long = "eins zwei drei vier fünf ".repeat(40);
        let prompt = whisper_prompt(Some("de"), &list, Some(&long));
        let tail = prompt.strip_prefix("Hallo, heute geht es um Spechy. ").unwrap();
        assert!(tail.chars().count() <= CONTEXT_MAX_CHARS);
        assert!(long.trim_end().ends_with(tail));
        // The cut never lands inside a word.
        assert!(["eins", "zwei", "drei", "vier", "fünf"].iter().any(|w| tail.starts_with(w)));
    }

    #[test]
    fn whisper_prompt_stays_under_the_token_limit() {
        let many: Vec<String> = (0..500).map(|i| format!("Fachwort{i}")).collect();
        let context = "ä".repeat(1000);
        for ctx in [None, Some(context.as_str())] {
            let prompt = whisper_prompt(Some("de"), &many, ctx);
            assert!(prompt.chars().count() <= PROMPT_MAX_CHARS, "{}", prompt.chars().count());
            assert!(prompt.starts_with("Hallo, heute geht es um Fachwort0, "));
        }
    }

    #[test]
    fn openrouter_instruction_carries_terms_and_context() {
        let list = words(&["Spechy"]);
        let req = SttRequest { wav: &[], language: Some("de"), vocabulary: &list, short_vocabulary: &[], partial: false };
        let text = openrouter_instruction(&req, Some("Vorher gesagt."));
        assert!(text.contains("The language is de."));
        assert!(text.contains("spell them exactly like this: Spechy."));
        assert!(text.contains("Previous text, only for context, do not repeat it: \"Vorher gesagt.\""));
        assert!(!openrouter_instruction(&req, None).contains("Previous text"));
    }

    #[test]
    fn join_url_handles_slashes() {
        assert_eq!(join_url("http://localhost:1234/v1", "models"), "http://localhost:1234/v1/models");
        assert_eq!(join_url("http://localhost:1234/v1/", "/models"), "http://localhost:1234/v1/models");
        assert_eq!(join_url("  https://api.groq.com/openai/v1  ", "audio/transcriptions"), "https://api.groq.com/openai/v1/audio/transcriptions");
    }

    #[test]
    fn custom_is_never_picked_automatically() {
        let mut p = Providers::default();
        p.custom_stt_base_url = "http://localhost:8000/v1".into();
        p.custom_stt_model = "whisper-1".into();
        p.groq_api_key = "gsk_test".into();
        assert_eq!(pick_provider(&p).unwrap(), "groq");
        p.stt_provider = "custom".into();
        assert_eq!(pick_provider(&p).unwrap(), "custom");
        p.custom_stt_model = String::new();
        assert!(pick_provider(&p).is_err());
    }

    #[test]
    fn parse_models_reads_openrouter_and_groq_shapes() {
        let openrouter = serde_json::json!({ "data": [
            { "id": "google/gemini-2.5-flash", "name": "Gemini 2.5 Flash",
              "architecture": { "input_modalities": ["text", "image", "audio"] },
              "pricing": { "prompt": "0.0000003" } },
            { "id": "free/model", "name": "", "pricing": { "prompt": "0" } }
        ]});
        let list = parse_models(&openrouter, "openrouter");
        assert_eq!(list.len(), 2);
        let gemini = list.iter().find(|m| m.id == "google/gemini-2.5-flash").unwrap();
        assert!(gemini.audio && !gemini.free);
        let free = list.iter().find(|m| m.id == "free/model").unwrap();
        assert!(free.free && !free.audio);
        // An empty name falls back to the id.
        assert_eq!(free.name, "free/model");

        let groq = serde_json::json!({ "data": [
            { "id": "whisper-large-v3-turbo" }, { "id": "llama-3.3-70b-versatile" }
        ]});
        let list = parse_models(&groq, "groq");
        assert!(list[1].audio);
        assert!(!list[0].audio);
    }

    #[test]
    fn multipart_body_contains_fields_and_file() {
        let body = multipart_body("BOUND", &[("model", "whisper")], b"RIFFdata");
        let text = String::from_utf8_lossy(&body);
        assert!(text.contains("name=\"model\""));
        assert!(text.contains("whisper"));
        assert!(text.contains("filename=\"audio.wav\""));
        assert!(text.ends_with("--BOUND--\r\n"));
    }
}
