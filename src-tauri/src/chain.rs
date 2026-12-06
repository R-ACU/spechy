//! Ordered provider chains for transcription and cleanup.
//!
//! A chain is the main provider followed by the user's fallbacks. Each provider is
//! tried in order; a failure moves on to the next one. A provider that answered with
//! a rate limit or a used-up quota is skipped until its reset time (RAM only, gone
//! after a restart), read from `retry-after` and `x-ratelimit-*` headers. Successful
//! answers that report zero requests left block the provider the same way, so the
//! next dictation does not spend a request just to learn that it is out.

use std::sync::Mutex;
use std::time::Duration;

use serde::Serialize;

/// Transcription or cleanup: Groq and Cloudflare count the two separately per model,
/// so a rate limit on one never pauses the other (Cloudflare's daily neuron quota
/// does, see `Failure::shared_quota`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Stt,
    Polish,
}

impl Stage {
    fn id(self) -> &'static str {
        match self {
            Stage::Stt => "stt",
            Stage::Polish => "polish",
        }
    }
}

/// Without a usable header a 429 pauses the provider this long.
const DEFAULT_LIMIT_PAUSE: Duration = Duration::from_secs(60);
/// "Out of credits" (HTTP 402) pauses the provider this long.
const CREDITS_PAUSE: Duration = Duration::from_secs(60 * 60);
/// Never trust a header further than a day.
const MAX_PAUSE: Duration = Duration::from_secs(24 * 60 * 60);

/// One failed attempt at a provider.
#[derive(Debug, Clone, PartialEq)]
pub struct Failure {
    /// Shown to the user when the whole chain fails.
    pub message: String,
    /// Rate limit, used-up quota or no credits: pause the provider.
    pub limited: bool,
    /// How long to pause; `None` falls back to DEFAULT_LIMIT_PAUSE.
    pub pause: Option<Duration>,
    /// The quota is shared by transcription and cleanup (Cloudflare's neurons).
    pub shared_quota: bool,
}

impl Failure {
    pub fn plain(message: impl Into<String>) -> Self {
        Self { message: message.into(), limited: false, pause: None, shared_quota: false }
    }
}

impl From<String> for Failure {
    fn from(message: String) -> Self {
        Failure::plain(message)
    }
}

#[derive(Debug, Clone)]
struct Block {
    stage: Stage,
    provider: String,
    until_ms: i64,
}

static BLOCKED: Mutex<Vec<Block>> = Mutex::new(Vec::new());

fn now_ms() -> i64 {
    crate::model::now_ms()
}

/// Pause `provider` for `stage` until `until_ms`. A later block never shortens an
/// earlier, longer one.
pub fn block(stage: Stage, provider: &str, until_ms: i64) {
    let Ok(mut list) = BLOCKED.lock() else { return };
    let now = now_ms();
    list.retain(|b| b.until_ms > now);
    match list.iter_mut().find(|b| b.stage == stage && b.provider == provider) {
        Some(existing) => existing.until_ms = existing.until_ms.max(until_ms),
        None => list.push(Block { stage, provider: provider.to_string(), until_ms }),
    }
}

/// Until when `provider` is paused for `stage`, if it is.
pub fn blocked_until(stage: Stage, provider: &str) -> Option<i64> {
    let list = BLOCKED.lock().ok()?;
    let now = now_ms();
    list.iter()
        .find(|b| b.stage == stage && b.provider == provider && b.until_ms > now)
        .map(|b| b.until_ms)
}

#[cfg(test)]
pub fn clear_blocks() {
    if let Ok(mut list) = BLOCKED.lock() {
        list.clear();
    }
}

fn pause_ms(pause: Option<Duration>) -> i64 {
    pause.unwrap_or(DEFAULT_LIMIT_PAUSE).min(MAX_PAUSE).as_millis() as i64
}

/// Remember what a failure says about the provider's limits.
fn note_failure(stage: Stage, provider: &str, failure: &Failure) {
    if !failure.limited {
        return;
    }
    let until = now_ms() + pause_ms(failure.pause);
    block(stage, provider, until);
    if failure.shared_quota {
        let other = if stage == Stage::Stt { Stage::Polish } else { Stage::Stt };
        block(other, provider, until);
    }
    log::warn!(
        "{} {provider} is paused for {} s ({})",
        stage.id(),
        (until - now_ms()) / 1000,
        if failure.shared_quota { "daily quota" } else { "rate limit" }
    );
}

// ---------- Headers ----------

/// Parse a duration like Groq's "2m59.56s", "7.66s", "1h2m3s", "120ms" or a bare
/// number of seconds ("30", "1.5").
pub fn parse_duration(text: &str) -> Option<Duration> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    if let Ok(secs) = text.parse::<f64>() {
        return (secs.is_finite() && secs >= 0.0).then(|| Duration::from_secs_f64(secs));
    }
    let mut total = 0.0f64;
    let mut number = String::new();
    let mut chars = text.chars().peekable();
    let mut any = false;
    while let Some(c) = chars.next() {
        if c.is_ascii_digit() || c == '.' {
            number.push(c);
            continue;
        }
        let value: f64 = number.parse().ok()?;
        number.clear();
        let factor = match c {
            'h' => 3600.0,
            'm' if chars.peek() == Some(&'s') => {
                chars.next();
                0.001
            }
            'm' => 60.0,
            's' => 1.0,
            _ => return None,
        };
        total += value * factor;
        any = true;
    }
    if !number.is_empty() || !any {
        return None;
    }
    Some(Duration::from_secs_f64(total))
}

/// `retry-after` as seconds or HTTP date is rare; seconds is what Groq, OpenRouter and
/// the Spechy Worker send. OpenRouter's `x-ratelimit-reset` is an epoch timestamp in ms.
fn reset_value(value: &str) -> Option<Duration> {
    let trimmed = value.trim();
    if let Ok(n) = trimmed.parse::<i64>() {
        let now = now_ms();
        if n > 1_000_000_000_000 {
            return Some(Duration::from_millis((n - now).max(0) as u64));
        }
        if n > 1_000_000_000 {
            return Some(Duration::from_millis((n * 1000 - now).max(0) as u64));
        }
    }
    parse_duration(trimmed)
}

/// How long a provider asks us to wait, from the headers of a 429 (or a success
/// with nothing left). `header` looks up one header by lowercase name.
pub fn pause_from_headers(header: impl Fn(&str) -> Option<String>) -> Option<Duration> {
    if let Some(d) = header("retry-after").and_then(|v| reset_value(&v)) {
        return Some(d);
    }
    // Requests run out before tokens for dictation-sized texts; take the later reset
    // of whichever counter is at zero.
    let mut pause: Option<Duration> = None;
    for (remaining, reset) in [
        ("x-ratelimit-remaining-requests", "x-ratelimit-reset-requests"),
        ("x-ratelimit-remaining-tokens", "x-ratelimit-reset-tokens"),
        ("x-ratelimit-remaining", "x-ratelimit-reset"),
    ] {
        let empty = header(remaining).map(|v| v.trim() == "0").unwrap_or(true);
        if empty {
            if let Some(d) = header(reset).and_then(|v| reset_value(&v)) {
                pause = Some(pause.map_or(d, |p| p.max(d)));
            }
        }
    }
    pause
}

/// A successful answer that says no requests are left pauses the provider until
/// the reset, so the next dictation goes straight to the fallback.
pub fn note_success(stage: Stage, provider: &str, header: impl Fn(&str) -> Option<String>) {
    let empty = header("x-ratelimit-remaining-requests").map(|v| v.trim() == "0").unwrap_or(false);
    if !empty {
        return;
    }
    if let Some(reset) = header("x-ratelimit-reset-requests").and_then(|v| reset_value(&v)) {
        let until = now_ms() + pause_ms(Some(reset));
        block(stage, provider, until);
        log::warn!("{} {provider} has no requests left, paused for {} s", stage.id(), (until - now_ms()) / 1000);
    }
}

/// Turn a ureq error into a `Failure`, reading the limit headers of a 429/402.
pub fn failure_from(label: &str, err: ureq::Error) -> Failure {
    match err {
        ureq::Error::Status(code, response) => {
            let pause = pause_from_headers(|name| response.header(name).map(str::to_string));
            let body = response.into_string().unwrap_or_default();
            let parsed = serde_json::from_str::<serde_json::Value>(&body).ok();
            let error = parsed.as_ref().and_then(|v| v.get("error"));
            let detail = error
                .and_then(|e| e.get("message").and_then(|m| m.as_str()).or_else(|| e.as_str()))
                .unwrap_or_default()
                .to_string();
            let code_name = error.and_then(|e| e.get("code")).and_then(|c| c.as_str()).unwrap_or_default();
            if let Some(failure) = parsed.as_ref().and_then(|v| cloudflare_failure(label, code, v, pause)) {
                return failure;
            }
            let message = match code {
                401 | 403 => format!("{label}: invalid API key"),
                402 => format!("{label}: out of credits"),
                413 => format!("{label}: the recording is too long"),
                429 if code_name == "daily_quota" => format!("{label}: the free daily quota is used up"),
                429 => format!("{label}: rate limited, try again"),
                500..=599 => format!("{label}: the service is having trouble, try again"),
                _ if !detail.is_empty() => format!("{label}: {detail}"),
                _ => format!("{label}: request failed ({code})"),
            };
            Failure {
                message,
                limited: code == 429 || code == 402,
                pause: if code == 402 { Some(pause.unwrap_or(CREDITS_PAUSE)) } else { pause },
                shared_quota: code_name == "daily_quota",
            }
        }
        ureq::Error::Transport(t) if timed_out(&t) => Failure::plain(format!("{label}: took too long ({t})")),
        ureq::Error::Transport(t) => Failure::plain(format!("{label}: no connection ({t})")),
    }
}

/// Milliseconds until the next 00:00 UTC, when Workers AI's free allocation resets.
fn until_utc_midnight() -> Duration {
    const DAY: i64 = 86_400_000;
    let now = now_ms();
    Duration::from_millis(((now / DAY + 1) * DAY - now).max(1_000) as u64)
}

/// The Cloudflare API's own error format, `{"success": false, "errors": [{"code",
/// "message"}]}` (direct Workers AI calls). `None` for any other body.
fn cloudflare_failure(label: &str, status: u16, body: &serde_json::Value, pause: Option<Duration>) -> Option<Failure> {
    let first = body.get("errors")?.as_array()?.first()?;
    let message = first.get("message").and_then(|m| m.as_str()).unwrap_or_default();
    let code = first.get("code").and_then(|c| c.as_i64()).unwrap_or(0);
    let has = |needle: &str| message.to_ascii_lowercase().contains(needle);
    let failure = |text: &str| Failure::plain(format!("{label}: {text}"));
    Some(if code == 4006 || has("daily free allocation") {
        Failure {
            message: format!("{label}: the free daily quota is used up"),
            limited: true,
            pause: Some(until_utc_midnight()),
            shared_quota: true,
        }
    } else if matches!(code, 3036 | 3007 | 971) || status == 429 || has("rate limit") {
        Failure { message: format!("{label}: rate limited, try again"), limited: true, pause, shared_quota: false }
    } else if matches!(code, 10000 | 9109 | 9106 | 10001) || status == 401 || status == 403 {
        failure("the API token is invalid or has no Workers AI access")
    } else if matches!(code, 7003 | 7000) || has("could not route") {
        failure("the account ID was not found")
    } else if code == 3040 || has("capacity") {
        failure("out of capacity right now, try again")
    } else if matches!(code, 5007 | 5035) || has("no such model") {
        failure("this model is not available on your account")
    } else if status >= 500 {
        failure("the service is having trouble, try again")
    } else if !message.is_empty() {
        failure(message)
    } else {
        failure(&format!("request failed ({status})"))
    })
}

/// A transport error that is a timeout (the server is there but did not answer
/// in time, e.g. a local CPU server on a long recording), not a missing connection.
fn timed_out(transport: &ureq::Transport) -> bool {
    let mut source = std::error::Error::source(transport);
    while let Some(error) = source {
        if let Some(io) = error.downcast_ref::<std::io::Error>() {
            if matches!(io.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock) {
                return true;
            }
        }
        source = error.source();
    }
    false
}

// ---------- Running a chain ----------

/// One entry of a chain.
#[derive(Debug, Clone, PartialEq)]
pub struct Link {
    pub provider: &'static str,
    /// The old implicit Groq to OpenRouter hop: only taken on a rate limit.
    pub only_on_limit: bool,
}

impl Link {
    pub fn new(provider: &'static str) -> Self {
        Self { provider, only_on_limit: false }
    }
}

/// Map a stored provider name onto its static id.
pub fn provider_id(name: &str) -> Option<&'static str> {
    match name.trim() {
        "groq" => Some("groq"),
        "openrouter" => Some("openrouter"),
        "custom" => Some("custom"),
        "cloudflare" => Some("cloudflare"),
        "local" => Some("local"),
        _ => None,
    }
}

/// Try `links` in order until one succeeds. Paused providers are skipped; when every
/// provider is paused, the one that comes back first is tried anyway, so the
/// bookkeeping alone never fails a dictation.
pub fn run<T>(stage: Stage, links: &[Link], mut attempt: impl FnMut(&'static str) -> Result<T, Failure>) -> Result<T, String> {
    let mut last: Option<Failure> = None;
    let mut tried = 0;
    for link in links {
        if link.only_on_limit && !last.as_ref().map(|f| f.limited).unwrap_or(false) {
            continue;
        }
        if let Some(until) = blocked_until(stage, link.provider) {
            log::info!("{} {} skipped, paused for {} s more", stage.id(), link.provider, (until - now_ms()) / 1000);
            continue;
        }
        tried += 1;
        match attempt(link.provider) {
            Ok(value) => {
                if tried > 1 {
                    log::info!("{} answered by fallback {}", stage.id(), link.provider);
                }
                return Ok(value);
            }
            Err(failure) => {
                log::warn!("{} {} failed: {}", stage.id(), link.provider, failure.message);
                note_failure(stage, link.provider, &failure);
                last = Some(failure);
            }
        }
    }
    if tried == 0 {
        // Everything paused: try the provider whose pause ends first.
        let soonest = links
            .iter()
            .filter(|l| !l.only_on_limit)
            .min_by_key(|l| blocked_until(stage, l.provider).unwrap_or(0));
        if let Some(link) = soonest {
            log::warn!("{} every provider is paused, trying {} anyway", stage.id(), link.provider);
            return attempt(link.provider).map_err(|failure| {
                note_failure(stage, link.provider, &failure);
                failure.message
            });
        }
    }
    Err(last.map(|f| f.message).unwrap_or_else(|| "No provider is set up. Add one in Settings.".into()))
}

// ---------- Status for the settings page ----------

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BlockedProvider {
    pub provider: String,
    pub stage: String,
    pub until_ms: i64,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ChainStatus {
    pub blocked: Vec<BlockedProvider>,
    pub local_running: bool,
    pub local_started_by_chain: bool,
}

pub fn status() -> ChainStatus {
    let now = now_ms();
    let blocked = BLOCKED
        .lock()
        .map(|list| {
            list.iter()
                .filter(|b| b.until_ms > now)
                .map(|b| BlockedProvider { provider: b.provider.clone(), stage: b.stage.id().into(), until_ms: b.until_ms })
                .collect()
        })
        .unwrap_or_default();
    let server = crate::local_server::status();
    ChainStatus { blocked, local_running: server.running, local_started_by_chain: server.running && crate::local_server::started_by_chain() }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::collections::HashMap;

    /// The block list is global; tests that touch it run one at a time.
    pub static SERIAL: Mutex<()> = Mutex::new(());

    fn headers(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: HashMap<String, String> = pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        move |name: &str| map.get(name).cloned()
    }

    fn limited(secs: u64) -> Failure {
        Failure { message: "rate limited".into(), limited: true, pause: Some(Duration::from_secs(secs)), shared_quota: false }
    }

    #[test]
    fn durations_in_groq_and_plain_formats() {
        assert_eq!(parse_duration("7.66s"), Some(Duration::from_secs_f64(7.66)));
        assert_eq!(parse_duration("2m59.56s"), Some(Duration::from_secs_f64(179.56)));
        assert_eq!(parse_duration("1h2m3s"), Some(Duration::from_secs(3723)));
        assert_eq!(parse_duration("120ms"), Some(Duration::from_millis(120)));
        assert_eq!(parse_duration("30"), Some(Duration::from_secs(30)));
        assert_eq!(parse_duration(""), None);
        assert_eq!(parse_duration("soon"), None);
        assert_eq!(parse_duration("5x"), None);
    }

    #[test]
    fn retry_after_wins_then_the_empty_counter_resets() {
        assert_eq!(pause_from_headers(headers(&[("retry-after", "12"), ("x-ratelimit-reset-requests", "1h")])), Some(Duration::from_secs(12)));
        // Requests at zero: their reset counts, the token reset of a non-empty counter does not.
        let h = headers(&[
            ("x-ratelimit-remaining-requests", "0"),
            ("x-ratelimit-reset-requests", "2m"),
            ("x-ratelimit-remaining-tokens", "5000"),
            ("x-ratelimit-reset-tokens", "1h"),
        ]);
        assert_eq!(pause_from_headers(h), Some(Duration::from_secs(120)));
        assert_eq!(pause_from_headers(headers(&[])), None);
        // OpenRouter sends an epoch timestamp in ms.
        let later = (now_ms() + 30_000).to_string();
        let pause = pause_from_headers(headers(&[("x-ratelimit-remaining", "0"), ("x-ratelimit-reset", &later)])).unwrap();
        assert!(pause.as_secs() >= 28 && pause.as_secs() <= 30, "{pause:?}");
    }

    #[test]
    fn a_rate_limit_moves_on_and_pauses_the_provider() {
        let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        clear_blocks();
        let links = [Link::new("cloudflare"), Link::new("local"), Link::new("groq")];
        let mut calls = Vec::new();
        let result = run(Stage::Stt, &links, |p| {
            calls.push(p);
            if p == "cloudflare" { Err(limited(600)) } else { Ok(p.to_string()) }
        });
        assert_eq!(result.unwrap(), "local");
        assert_eq!(calls, ["cloudflare", "local"]);
        assert!(blocked_until(Stage::Stt, "cloudflare").is_some());
        // Cleanup has its own counter.
        assert!(blocked_until(Stage::Polish, "cloudflare").is_none());

        // The next request skips the paused provider without asking it.
        let mut calls = Vec::new();
        let result = run(Stage::Stt, &links, |p| {
            calls.push(p);
            Ok(p.to_string())
        });
        assert_eq!(result.unwrap(), "local");
        assert_eq!(calls, ["local"]);
        clear_blocks();
    }

    #[test]
    fn plain_errors_move_on_without_pausing() {
        let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        clear_blocks();
        let links = [Link::new("cloudflare"), Link::new("groq")];
        let result = run(Stage::Stt, &links, |p| if p == "cloudflare" { Err(Failure::plain("no connection")) } else { Ok(1) });
        assert_eq!(result, Ok(1));
        assert!(blocked_until(Stage::Stt, "cloudflare").is_none());
    }

    #[test]
    fn a_shared_quota_pauses_both_stages() {
        let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        clear_blocks();
        let quota = Failure { message: "daily quota".into(), limited: true, pause: Some(Duration::from_secs(3600)), shared_quota: true };
        let _ = run(Stage::Polish, &[Link::new("cloudflare"), Link::new("groq")], |p| if p == "cloudflare" { Err(quota.clone()) } else { Ok(()) });
        assert!(blocked_until(Stage::Polish, "cloudflare").is_some());
        assert!(blocked_until(Stage::Stt, "cloudflare").is_some());
        clear_blocks();
    }

    #[test]
    fn when_every_provider_fails_the_last_message_comes_back() {
        let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        clear_blocks();
        let links = [Link::new("cloudflare"), Link::new("local"), Link::new("groq")];
        let mut calls = 0;
        let result: Result<(), String> = run(Stage::Stt, &links, |p| {
            calls += 1;
            Err(Failure::plain(format!("{p} is down")))
        });
        assert_eq!(calls, 3);
        assert_eq!(result.unwrap_err(), "groq is down");
    }

    #[test]
    fn with_everything_paused_the_soonest_is_tried_anyway() {
        let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        clear_blocks();
        block(Stage::Stt, "cloudflare", now_ms() + 3_600_000);
        block(Stage::Stt, "groq", now_ms() + 30_000);
        let mut calls = Vec::new();
        let result = run(Stage::Stt, &[Link::new("cloudflare"), Link::new("groq")], |p| {
            calls.push(p);
            Ok(p)
        });
        assert_eq!(result, Ok("groq"));
        assert_eq!(calls, ["groq"]);
        clear_blocks();
    }

    #[test]
    fn the_legacy_hop_only_follows_a_rate_limit() {
        let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        clear_blocks();
        let links = [Link::new("groq"), Link { provider: "openrouter", only_on_limit: true }];
        let result: Result<&str, String> = run(Stage::Stt, &links, |p| if p == "groq" { Err(Failure::plain("Groq: invalid API key")) } else { Ok(p) });
        assert_eq!(result.unwrap_err(), "Groq: invalid API key");
        let result = run(Stage::Stt, &links, |p| if p == "groq" { Err(limited(5)) } else { Ok(p) });
        assert_eq!(result, Ok("openrouter"));
        clear_blocks();
    }

    #[test]
    fn a_success_with_no_requests_left_pauses_until_the_reset() {
        let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        clear_blocks();
        note_success(Stage::Stt, "groq", headers(&[("x-ratelimit-remaining-requests", "3"), ("x-ratelimit-reset-requests", "1h")]));
        assert!(blocked_until(Stage::Stt, "groq").is_none());
        note_success(Stage::Stt, "groq", headers(&[("x-ratelimit-remaining-requests", "0"), ("x-ratelimit-reset-requests", "10m")]));
        let until = blocked_until(Stage::Stt, "groq").unwrap();
        assert!((until - now_ms() - 600_000).abs() < 2_000);
        clear_blocks();
    }

    #[test]
    fn a_server_that_does_not_answer_in_time_is_too_slow_not_offline() {
        // Accepts the connection but never answers, like a local CPU server on a long recording.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
        std::thread::spawn(move || {
            let held = listener.accept();
            let _ = done_rx.recv_timeout(Duration::from_secs(5));
            drop(held);
        });
        let agent = ureq::AgentBuilder::new().timeout_read(Duration::from_millis(200)).build();
        let err = agent.get(&format!("http://{address}/inference")).call().unwrap_err();
        let _ = done_tx.send(());
        let failure = failure_from("Your server", err);
        assert!(failure.message.starts_with("Your server: took too long"), "{}", failure.message);

        // Nobody listening at all stays "no connection".
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let err = ureq::get(&format!("http://{closed}/inference")).call().unwrap_err();
        assert!(failure_from("Your server", err).message.starts_with("Your server: no connection"));
    }
}
