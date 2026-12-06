//! Cloudflare Workers AI for transcription and cleanup. Two routes:
//!
//! - Direct (the normal way): the user's account ID plus an API token from the
//!   "Workers AI" template. Transcription is `POST /accounts/{id}/ai/run/{model}`
//!   with the audio as base64 JSON, cleanup the OpenAI-compatible
//!   `/accounts/{id}/ai/v1/chat/completions`.
//! - Worker (legacy): Spechy's own Worker from `server/stt` at `cloudflareBaseUrl`,
//!   OpenAI-compatible, used only while no account ID is set.
//!
//! Both run on the account's free daily allocation (10,000 neurons, reset 00:00 UTC).

use base64::Engine;

use crate::chain::{Failure, Stage};
use crate::model::{ModelInfo, Providers};

/// The Cloudflare REST API up to the version segment.
pub const API_BASE: &str = "https://api.cloudflare.com/client/v4";
pub const DEFAULT_STT_MODEL: &str = "@cf/openai/whisper-large-v3-turbo";
pub const DEFAULT_POLISH_MODEL: &str = "@cf/mistralai/mistral-small-3.1-24b-instruct";
/// Workers AI answers short by default (256 tokens for many models): a long
/// dictation's cleanup would be cut off without this.
pub const CHAT_MAX_TOKENS: u32 = 2048;
const TIMEOUT_SECS: u64 = 25;
/// Whisper reads at most 224 prompt tokens; the Worker cut the prompt here too.
const MAX_PROMPT_CHARS: usize = 1000;

/// How Spechy reaches Cloudflare with the current settings.
#[derive(Debug, Clone, PartialEq)]
pub enum Route {
    /// Account ID and token against the Cloudflare API.
    Direct { account: String },
    /// The old way: Spechy's own Worker at this base url (up to /v1).
    Worker { base: String },
}

/// The route for these settings, or what is missing. An account ID always wins;
/// the Worker url only counts while none is set.
pub fn route(p: &Providers) -> Result<Route, String> {
    let account = p.cloudflare_account_id.trim();
    let base = p.cloudflare_base_url.trim();
    let token = p.cloudflare_api_key.trim();
    if account.is_empty() && base.is_empty() {
        return Err(if token.is_empty() {
            "No Cloudflare account ID and API token are set. Add them in Settings.".into()
        } else {
            "No Cloudflare account ID is set. Add it in Settings.".into()
        });
    }
    if token.is_empty() {
        return Err("No Cloudflare API token is set. Add it in Settings.".into());
    }
    Ok(if account.is_empty() { Route::Worker { base: base.into() } } else { Route::Direct { account: account.into() } })
}

/// Base url of the OpenAI-compatible endpoints of one account (`chat/completions`).
pub fn chat_base(api: &str, account: &str) -> String {
    format!("{}/accounts/{}/ai/v1", api.trim_end_matches('/'), account.trim())
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new().timeout(std::time::Duration::from_secs(TIMEOUT_SECS)).build()
}

/// A Workers AI model id; anything that is not one (an OpenAI or Groq style name
/// from the Worker days) falls back to Whisper turbo.
fn stt_model(model: &str) -> &str {
    let model = model.trim();
    if model.starts_with("@cf/") || model.starts_with("@hf/") { model } else { DEFAULT_STT_MODEL }
}

/// One transcription straight against Workers AI. `language` is a two or three
/// letter code, `prompt` the vocabulary and context prompt (may be empty).
pub fn transcribe(
    api: &str,
    account: &str,
    token: &str,
    model: &str,
    wav: &[u8],
    language: Option<&str>,
    prompt: &str,
) -> Result<String, Failure> {
    let mut input = serde_json::json!({ "audio": base64::engine::general_purpose::STANDARD.encode(wav) });
    if let Some(language) = language.map(|l| l.trim().to_ascii_lowercase()) {
        if (2..=3).contains(&language.len()) && language.chars().all(|c| c.is_ascii_lowercase()) {
            input["language"] = serde_json::json!(language);
        }
    }
    let prompt = prompt.trim();
    if !prompt.is_empty() {
        let cut: String = prompt.chars().take(MAX_PROMPT_CHARS).collect();
        input["initial_prompt"] = serde_json::json!(cut);
    }
    let url = format!("{}/accounts/{}/ai/run/{}", api.trim_end_matches('/'), account.trim(), stt_model(model));
    let response = agent()
        .post(&url)
        .set("Authorization", &format!("Bearer {}", token.trim()))
        .set("Content-Type", "application/json")
        .send_json(input);
    let json: serde_json::Value = match response {
        Ok(r) => {
            crate::chain::note_success(Stage::Stt, "cloudflare", |name| r.header(name).map(str::to_string));
            r.into_json().map_err(|e| format!("Cloudflare sent an unreadable answer: {e}"))?
        }
        Err(e) => return Err(crate::chain::failure_from("Cloudflare", e)),
    };
    if json.get("success").and_then(|s| s.as_bool()) == Some(false) {
        return Err(Failure::plain(format!("Cloudflare: {}", first_error(&json).unwrap_or("request failed"))));
    }
    Ok(json
        .get("result")
        .and_then(|r| r.get("text"))
        .and_then(|t| t.as_str())
        .unwrap_or_default()
        .trim()
        .to_string())
}

/// Message of the first entry of a Cloudflare `errors` list.
fn first_error(json: &serde_json::Value) -> Option<&str> {
    json.get("errors")?.get(0)?.get("message")?.as_str()
}

/// Check an account ID and token without spending neurons: one page of the
/// account's model catalogue.
pub fn test(api: &str, account: &str, token: &str) -> Result<String, String> {
    if account.trim().is_empty() {
        return Err("Enter your account ID first".into());
    }
    if token.trim().is_empty() {
        return Err("Enter your API token first".into());
    }
    let url = format!("{}/accounts/{}/ai/models/search?per_page=1", api.trim_end_matches('/'), account.trim());
    match agent().get(&url).set("Authorization", &format!("Bearer {}", token.trim())).call() {
        Ok(r) => {
            let json: serde_json::Value = r.into_json().map_err(|e| format!("Cloudflare sent an unreadable answer: {e}"))?;
            if json.get("success").and_then(|s| s.as_bool()) == Some(false) {
                return Err(format!("Cloudflare: {}", first_error(&json).unwrap_or("request failed")));
            }
            Ok("Connected".into())
        }
        Err(e) => Err(crate::chain::failure_from("Cloudflare", e).message),
    }
}

/// The models offered in the pickers for the direct route: free-plan models that
/// were measured with Spechy (see `server/stt/src/models.ts`), no network needed.
pub fn models(stt: bool) -> Vec<ModelInfo> {
    let list: &[(&str, &str)] = if stt {
        &[(DEFAULT_STT_MODEL, "Whisper Large v3 Turbo"), ("@cf/openai/whisper", "Whisper")]
    } else {
        &[
            (DEFAULT_POLISH_MODEL, "Mistral Small 3.1 24B"),
            ("@cf/meta/llama-3.1-8b-instruct-fp8-fast", "Llama 3.1 8B (fast)"),
            ("@cf/openai/gpt-oss-20b", "gpt-oss 20B"),
        ]
    };
    list.iter()
        .map(|(id, name)| ModelInfo { id: (*id).into(), name: (*name).into(), audio: stt, free: true })
        .collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::{Read, Write};

    /// A fake Cloudflare API: answers each request with (status, body) from the script
    /// and hands the request line, headers and body to the test.
    pub fn fake_api(script: Vec<(u16, String)>) -> (String, std::sync::mpsc::Receiver<String>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for (status, body) in script {
                // Port probes ("HEAD /" from Zeron's port detection on every new
                // localhost port) are dropped and never use up a scripted answer.
                let (mut stream, request) = loop {
                    let Some(Ok(mut stream)) = listener.incoming().next() else { return };
                    let _ = stream.set_read_timeout(Some(std::time::Duration::from_millis(500)));
                    let mut request = Vec::new();
                    let mut buffer = [0u8; 65536];
                    loop {
                        match stream.read(&mut buffer) {
                            Ok(0) | Err(_) => break,
                            Ok(n) => {
                                request.extend_from_slice(&buffer[..n]);
                                if request_complete(&request) || request.starts_with(b"HEAD ") {
                                    break;
                                }
                            }
                        }
                    }
                    if !request.starts_with(b"HEAD ") {
                        break (stream, request);
                    }
                };
                let _ = tx.send(String::from_utf8_lossy(&request).to_string());
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        (format!("http://{address}/client/v4"), rx)
    }

    fn request_complete(request: &[u8]) -> bool {
        let text = String::from_utf8_lossy(request);
        let Some(head_end) = text.find("\r\n\r\n") else { return false };
        let length = text[..head_end]
            .lines()
            .find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap_or(0)))
            .unwrap_or(0);
        request.len() >= head_end + 4 + length
    }

    fn ok(text: &str) -> String {
        serde_json::json!({ "result": { "text": text, "word_count": 2 }, "success": true, "errors": [], "messages": [] }).to_string()
    }

    fn cf_error(code: i64, message: &str) -> String {
        serde_json::json!({ "result": null, "success": false, "errors": [{ "code": code, "message": message }], "messages": [] }).to_string()
    }

    fn providers(account: &str, base: &str, token: &str) -> Providers {
        Providers {
            cloudflare_account_id: account.into(),
            cloudflare_base_url: base.into(),
            cloudflare_api_key: token.into(),
            ..Providers::default()
        }
    }

    #[test]
    fn the_account_id_wins_and_the_worker_url_is_the_old_way() {
        assert_eq!(route(&providers("abc", "", "t")).unwrap(), Route::Direct { account: "abc".into() });
        assert_eq!(route(&providers("abc", "https://w.test/v1", "t")).unwrap(), Route::Direct { account: "abc".into() });
        assert_eq!(route(&providers("", "https://w.test/v1", "t")).unwrap(), Route::Worker { base: "https://w.test/v1".into() });
        assert!(route(&providers("", "", "")).unwrap_err().contains("account ID and API token"));
        assert!(route(&providers("", "", "t")).unwrap_err().contains("account ID"));
        assert!(route(&providers("abc", "", " ")).unwrap_err().contains("API token"));
        assert_eq!(chat_base("https://api.test/client/v4/", " abc "), "https://api.test/client/v4/accounts/abc/ai/v1");
    }

    #[test]
    fn audio_goes_out_as_base64_json_with_language_and_prompt() {
        let (api, seen) = fake_api(vec![(200, ok(" Hallo Welt. "))]);
        let wav = vec![1u8, 2, 3, 4, 5];
        let text = transcribe(&api, "acc123", "tok", "@cf/openai/whisper-large-v3-turbo", &wav, Some("de"), "Spechy, Giovanni.").unwrap();
        assert_eq!(text, "Hallo Welt.");
        let request = seen.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        assert!(request.starts_with("POST /client/v4/accounts/acc123/ai/run/@cf/openai/whisper-large-v3-turbo "), "{request}");
        assert!(request.to_ascii_lowercase().contains("authorization: bearer tok"));
        let body: serde_json::Value = serde_json::from_str(&request[request.find("\r\n\r\n").unwrap() + 4..]).unwrap();
        assert_eq!(body["audio"], base64::engine::general_purpose::STANDARD.encode(&wav));
        assert_eq!(body["language"], "de");
        assert_eq!(body["initial_prompt"], "Spechy, Giovanni.");
    }

    #[test]
    fn worker_style_model_names_fall_back_to_turbo_and_no_prompt_is_sent_empty() {
        let (api, seen) = fake_api(vec![(200, ok("x"))]);
        transcribe(&api, "a", "t", "whisper-1", &[0u8; 4], None, "  ").unwrap();
        let request = seen.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        assert!(request.contains("/ai/run/@cf/openai/whisper-large-v3-turbo "));
        let body: serde_json::Value = serde_json::from_str(&request[request.find("\r\n\r\n").unwrap() + 4..]).unwrap();
        assert!(body.get("language").is_none() && body.get("initial_prompt").is_none());
    }

    #[test]
    fn a_used_up_daily_allocation_pauses_cloudflare_until_midnight_utc() {
        let body = cf_error(4006, "AiError: you have used up your daily free allocation of 10,000 neurons, please upgrade to Cloudflare's Workers Paid plan if you would like to continue usage. (4006)");
        for status in [429, 400] {
            let (api, _seen) = fake_api(vec![(status, body.clone())]);
            let failure = transcribe(&api, "a", "t", "", &[0u8; 4], None, "").unwrap_err();
            assert!(failure.limited && failure.shared_quota, "{failure:?}");
            assert_eq!(failure.message, "Cloudflare: the free daily quota is used up");
            let now = crate::model::now_ms();
            let midnight = (now / 86_400_000 + 1) * 86_400_000;
            let pause = failure.pause.unwrap().as_millis() as i64;
            assert!((now + pause - midnight).abs() < 2_000, "pause ends {} ms from midnight", now + pause - midnight);
        }
    }

    #[test]
    fn a_wrong_token_or_account_id_says_so() {
        let (api, _seen) = fake_api(vec![(401, cf_error(10000, "Authentication error"))]);
        let failure = transcribe(&api, "a", "bad", "", &[0u8; 4], None, "").unwrap_err();
        assert!(!failure.limited);
        assert_eq!(failure.message, "Cloudflare: the API token is invalid or has no Workers AI access");

        let (api, _seen) = fake_api(vec![(400, cf_error(7003, "Could not route to /client/v4/accounts/nope/ai/run, perhaps your object identifier is invalid?"))]);
        let failure = transcribe(&api, "nope", "t", "", &[0u8; 4], None, "").unwrap_err();
        assert_eq!(failure.message, "Cloudflare: the account ID was not found");

        let (api, _seen) = fake_api(vec![(403, cf_error(9109, "Unauthorized to access requested resource"))]);
        assert_eq!(test(&api, "other", "t").unwrap_err(), "Cloudflare: the API token is invalid or has no Workers AI access");
    }

    #[test]
    fn rate_limits_and_capacity_are_told_apart() {
        let (api, _seen) = fake_api(vec![(429, cf_error(3036, "Rate limited"))]);
        let failure = transcribe(&api, "a", "t", "", &[0u8; 4], None, "").unwrap_err();
        assert!(failure.limited && !failure.shared_quota);
        let (api, _seen) = fake_api(vec![(503, cf_error(3040, "Capacity temporarily exceeded"))]);
        let failure = transcribe(&api, "a", "t", "", &[0u8; 4], None, "").unwrap_err();
        assert!(!failure.limited);
        assert_eq!(failure.message, "Cloudflare: out of capacity right now, try again");
    }

    #[test]
    fn the_connection_test_reads_one_catalogue_page() {
        let body = serde_json::json!({ "result": [{ "id": "x", "name": "@cf/openai/whisper" }], "success": true, "errors": [] }).to_string();
        let (api, seen) = fake_api(vec![(200, body)]);
        assert_eq!(test(&api, "acc", "tok").unwrap(), "Connected");
        let request = seen.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        assert!(request.starts_with("GET /client/v4/accounts/acc/ai/models/search?per_page=1 "), "{request}");
        assert!(test(&api, "", "tok").is_err() && test(&api, "acc", "").is_err());
    }

    /// Live check against the real API with the account in
    /// `D:\AI-OS\context\secrets\spechy-cloudflare-direkt.md` (lines `Account ID: ...`
    /// and `API Token: ...`). Sends one short, silently made TTS clip. Never prints
    /// the account or the token.
    #[test]
    #[ignore]
    fn live_cloudflare_direct() {
        let secrets = std::fs::read_to_string(r"D:\AI-OS\context\secrets\spechy-cloudflare-direkt.md").expect("no secrets file");
        let value = |label: &str| {
            secrets
                .lines()
                .find_map(|l| {
                    let l = l.trim().trim_start_matches(['-', '*', ' ']);
                    let (key, value) = l.split_once(':')?;
                    key.trim().trim_matches('*').eq_ignore_ascii_case(label).then(|| value.trim().trim_matches('`').to_string())
                })
                .unwrap_or_else(|| panic!("{label} missing in the secrets file"))
        };
        let (account, token) = (value("Account ID"), value("API Token"));
        assert_eq!(test(API_BASE, &account, &token).unwrap(), "Connected");

        let wav_path = std::env::temp_dir().join("spechy-cf-live.wav");
        let script = format!(
            "Add-Type -AssemblyName System.Speech; $s = New-Object System.Speech.Synthesis.SpeechSynthesizer; $s.SetOutputToWaveFile('{}'); $s.Speak('Hello, this is a test of the Cloudflare transcription.'); $s.Dispose()",
            wav_path.display()
        );
        let status = std::process::Command::new("powershell").args(["-NoProfile", "-Command", &script]).status().unwrap();
        assert!(status.success());
        let wav = std::fs::read(&wav_path).unwrap();
        let started = std::time::Instant::now();
        let text = transcribe(API_BASE, &account, &token, DEFAULT_STT_MODEL, &wav, Some("en"), "").map_err(|f| f.message).unwrap();
        println!("transcript ({} ms): {text}", started.elapsed().as_millis());
        assert!(text.to_lowercase().contains("cloudflare"), "{text}");
        let _ = std::fs::remove_file(&wav_path);
    }
}
