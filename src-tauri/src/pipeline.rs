//! The dictation orchestrator: one state machine, one dictation at a time.
//!
//! Hotkeys and the pill call in here, everything slow runs on its own thread so
//! the keyboard hook callback stays instant.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use tauri::{AppHandle, Emitter};

use crate::audio::Recorder;
use crate::failed::{Part, Pending};
use crate::model::{
    new_id, now_ms, DictationMode, DictationState, FailedDictation, HistoryEntry, Phase, Toast, EV_HISTORY_ADDED,
    EV_SCRATCHPAD, EV_STATE, EV_TOAST,
};
use crate::pill::{DoneTag, PillMode, PillState};
use crate::sound::SoundKind;

/// What the pill's tag says while recording in this mode.
fn pill_mode(mode: DictationMode) -> PillMode {
    match mode {
        DictationMode::Command => PillMode::Command,
        DictationMode::Prompt => PillMode::Forge,
        DictationMode::Scratchpad => PillMode::Scratchpad,
        DictationMode::PushToTalk | DictationMode::HandsFree => PillMode::Dictate,
    }
}

/// History, Insights and "Not transcribed" name a scratchpad dictation's target like an
/// app: Spechy's own process with the title "Scratchpad". Cleanup sees the same, so the
/// style rules of the app in front do not apply (a rule matching "scratchpad" does).
const SCRATCHPAD_APP: &str = "spechy.exe";
const SCRATCHPAD_TITLE: &str = "Scratchpad";

/// The app name and title a finished dictation is filed under: the scratchpad for its own
/// chord, otherwise the app it was recorded from.
fn target_label(mode: DictationMode, process: String, title: String) -> (String, String) {
    if mode == DictationMode::Scratchpad {
        (SCRATCHPAD_APP.to_string(), SCRATCHPAD_TITLE.to_string())
    } else {
        (process, title)
    }
}

/// Parts whose speech share falls below this are suspicious: mostly-silent
/// audio is where Whisper invents watermarks (bare links, subtitle credits).
const LOW_SPEECH: f32 = 0.5;
/// Interval for the live partial transcript.
/// 3.5 s keeps a long dictation under Groq's free-tier limit of 20 requests per minute.
const PARTIAL_INTERVAL: Duration = Duration::from_millis(3500);
/// The live transcript only sends the last this many seconds of audio: a long
/// push-to-talk or a full hands-free minute used to go out whole every tick.
const LIVE_WINDOW_SECS: u32 = 20;
/// Every recording (hands-free and held) is cut into segments of this length while
/// it runs, so a long dictation is mostly transcribed by the time it ends.
const SEGMENT_SECS: u64 = 60;
/// Segment length when the main transcriber is a whisper.cpp server: it always
/// computes a full 30 s window on the CPU, so longer segments only cost time.
const LOCAL_SEGMENT_SECS: u64 = 30;
/// How long the finish step waits for a segment that is still being transcribed
/// in the background before it sends that audio itself.
const SEGMENT_WAIT: Duration = Duration::from_secs(300);
/// Before a part goes to the transcriber, audio longer than `PIECE_SPLIT_ABOVE_SECS`
/// is cut into pieces of at most `PIECE_SECS` (failed dictations kept from before the
/// segment loop ran for held dictations, or a segment that came out long: whole, it
/// outlasted a local CPU server's timeout or Groq's 25 MB limit). The slack keeps a
/// segment that ran a few ms over its minute in one piece.
const PIECE_SECS: usize = 60;
const PIECE_SPLIT_ABOVE_SECS: usize = 62;
/// The cut between two pieces lands at the quietest spot in their last seconds.
const PIECE_CUT_SEARCH_SECS: usize = 10;
/// How long an error stays on the pill.
const ERROR_HOLD: Duration = Duration::from_millis(2500);
/// A failure the user can retry stays clickable on the pill a little longer.
const RETRY_HOLD: Duration = Duration::from_millis(7000);

static APP: OnceLock<AppHandle> = OnceLock::new();
static STATE: OnceLock<Mutex<PipelineState>> = OnceLock::new();
static PARTIAL_IN_FLIGHT: AtomicBool = AtomicBool::new(false);
/// Incremented on every start and retry: each dictation owns one generation.
/// A newer dictation never cancels an older one that is still transcribing;
/// the older one finishes in the background and only stays off the pill.
static GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Generations the user threw away with Escape (or the pill's cancel).
static CANCELLED: Mutex<Vec<u64>> = Mutex::new(Vec::new());
/// Failed dictation the error on the pill belongs to; a click on the pill retries it.
static PILL_RETRY: Mutex<Option<String>> = Mutex::new(None);
/// A held dictation (push-to-talk, command, prompt) ends when the hotkey module
/// reports its chord released for this many watchdog ticks in a row.
const HOLD_WATCHDOG_TICK: Duration = Duration::from_millis(250);
const HOLD_WATCHDOG_MISSES: u32 = 4;

fn mark_cancelled(generation: u64) {
    if let Ok(mut list) = CANCELLED.lock() {
        list.push(generation);
        let len = list.len();
        if len > 32 {
            list.drain(..len - 32);
        }
    }
}

fn is_cancelled(generation: u64) -> bool {
    CANCELLED.lock().map(|list| list.contains(&generation)).unwrap_or(false)
}

/// True while no newer dictation has started: only then may a background step
/// touch the shared state, the pill and the sounds.
fn is_current(generation: u64) -> bool {
    lock().generation == generation
}

#[derive(Default)]
struct PipelineState {
    public: DictationState,
    recorder: Option<Recorder>,
    /// Foreground window we recorded from; the text goes back there.
    target_hwnd: isize,
    target_process: String,
    target_title: String,
    /// Selection captured at the start of a command dictation.
    selection: String,
    /// Closed segments: their text, or their audio when the
    /// transcription failed (retried when the dictation is finished).
    parts: Vec<Part>,
    /// Live-transcript text of each closed segment at the moment it was cut,
    /// shown on the pill until the segment's real transcript arrives.
    previews: Vec<String>,
    /// Live-transcript text of the audio since the last segment cut.
    live_tail: String,
    generation: u64,
}

impl PipelineState {
    /// Forget everything that belongs to the parts of a dictation.
    fn clear_parts(&mut self) {
        self.parts.clear();
        self.previews.clear();
        self.live_tail.clear();
    }
}

/// The text of the parts that are already transcribed, in spoken order.
fn joined_text(parts: &[Part]) -> String {
    parts
        .iter()
        .filter_map(|part| match part {
            Part::Text(text) => Some(text.trim()),
            Part::Audio(_) => None,
        })
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// The text for the live transcript: transcribed parts as they are, parts still
/// in flight with the live text they had when they were cut.
fn preview_text(parts: &[Part], previews: &[String]) -> String {
    parts
        .iter()
        .enumerate()
        .map(|(index, part)| match part {
            Part::Text(text) => text.trim(),
            Part::Audio(_) => previews.get(index).map(|p| p.trim()).unwrap_or(""),
        })
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Normalized form of a word for overlap matching: lowercase letters and digits.
fn word_key(word: &str) -> String {
    word.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// Stitch the transcript of a sliding live window onto the live text so far.
/// `previous` covers the audio up to the last tick, `fresh` only the last
/// LIVE_WINDOW_SECS, so the two overlap. The first word of `fresh` may be cut
/// in half by the window, so the next up to three words anchor the join; the
/// latest place in `previous` where they appear is where `fresh` takes over.
/// Without a match the texts are joined with an ellipsis: the live transcript
/// is only a preview, the final text is transcribed from the full audio.
fn merge_live(previous: &str, fresh: &str) -> String {
    let fresh = fresh.trim();
    let previous = previous.trim();
    if previous.is_empty() {
        return fresh.to_string();
    }
    let fresh_words: Vec<&str> = fresh.split_whitespace().collect();
    // (index in fresh_words, key) of the words after the possibly clipped first one.
    let fresh_keys: Vec<(usize, String)> = fresh_words
        .iter()
        .enumerate()
        .skip(1)
        .map(|(i, w)| (i, word_key(w)))
        .filter(|(_, k)| !k.is_empty())
        .collect();
    if fresh_keys.is_empty() {
        return previous.to_string();
    }
    let anchor_len = fresh_keys.len().min(3);
    let anchor: Vec<&str> = fresh_keys[..anchor_len].iter().map(|(_, k)| k.as_str()).collect();

    let previous_words: Vec<&str> = previous.split_whitespace().collect();
    let previous_keys: Vec<(usize, String)> = previous_words
        .iter()
        .enumerate()
        .map(|(i, w)| (i, word_key(w)))
        .filter(|(_, k)| !k.is_empty())
        .collect();

    let found = (0..(previous_keys.len() + 1).saturating_sub(anchor_len))
        .rev()
        .find(|&start| (0..anchor_len).all(|j| previous_keys[start + j].1 == anchor[j]));
    let from_fresh = fresh_keys[0].0;
    match found {
        Some(start) => {
            let cut = previous_keys[start].0;
            let mut words: Vec<&str> = previous_words[..cut].to_vec();
            words.extend_from_slice(&fresh_words[from_fresh..]);
            words.join(" ")
        }
        None => format!("{previous} \u{2026} {}", fresh_words[from_fresh..].join(" ")),
    }
}

fn state_cell() -> &'static Mutex<PipelineState> {
    STATE.get_or_init(|| Mutex::new(PipelineState::default()))
}

fn lock() -> std::sync::MutexGuard<'static, PipelineState> {
    match state_cell().lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    }
}

/// `lock` without waiting: `None` while another thread holds the state.
fn try_lock() -> Option<std::sync::MutexGuard<'static, PipelineState>> {
    match state_cell().try_lock() {
        Ok(g) => Some(g),
        Err(std::sync::TryLockError::Poisoned(poisoned)) => Some(poisoned.into_inner()),
        Err(std::sync::TryLockError::WouldBlock) => None,
    }
}

pub(crate) fn app() -> Option<&'static AppHandle> {
    APP.get()
}

/// The app handle for modules that emit their own events (microphone preview).
pub fn app_handle() -> Option<&'static AppHandle> {
    APP.get()
}

pub fn is_recording() -> bool {
    matches!(lock().public.phase, Phase::Recording)
}

fn emit_state(snapshot: &DictationState) {
    if let Some(app) = app() {
        let _ = app.emit(EV_STATE, snapshot);
    }
}

fn toast(kind: &str, message: &str) {
    if let Some(app) = app() {
        let _ = app.emit(EV_TOAST, Toast { kind: kind.into(), message: message.into() });
    }
}

fn sound(kind: SoundKind) {
    if crate::settings::current().sounds {
        crate::sound::play(kind);
    }
}

/// The current public state for the UI.
pub fn state() -> DictationState {
    lock().public.clone()
}

/// Whether a dictation is still running, so installing an update (which restarts the app)
/// would lose it. Error counts as idle: after a failed dictation the phase stays Error until
/// the next one starts, although nothing runs any more.
pub fn dictation_running() -> bool {
    let s = lock();
    phase_is_busy(s.public.phase) || s.recorder.is_some()
}

fn phase_is_busy(phase: Phase) -> bool {
    !matches!(phase, Phase::Idle | Phase::Error)
}

fn set_phase(phase: Phase, message: &str) {
    let snapshot = {
        let mut s = lock();
        s.public.phase = phase;
        s.public.message = message.to_string();
        s.public.clone()
    };
    emit_state(&snapshot);
}

// ---------- Wiring ----------

/// Wire hotkeys, pill and the settings mirror. Called once from `lib.rs` setup.
pub fn init(handle: AppHandle) {
    let _ = APP.set(handle);
    let _ = state_cell();

    let settings = crate::settings::current();

    if let Err(e) = crate::pill::init(cancel, stop) {
        log::error!("the pill window could not be created: {e}");
    }
    crate::pill::set_retry_handler(retry_from_pill);
    crate::pill::set_always_visible(settings.show_pill_always);
    crate::economy::sync_pill_skin();
    // Prunes recordings past their retention.
    let _ = crate::failed::list();
    // Unmutes apps a crashed run left muted.
    crate::ducking::init();

    let config = crate::hotkey::HotkeyConfig::from_settings(&settings.hotkeys);
    if let Err(e) = crate::hotkey::start(config, on_hotkey) {
        log::error!("the keyboard hook could not be installed: {e}");
        #[cfg(target_os = "linux")]
        toast("error", &e);
        #[cfg(not(target_os = "linux"))]
        toast("error", "The keyboard hook could not be installed. Hotkeys will not work.");
    }
}

fn on_hotkey(event: crate::hotkey::HotkeyEvent) {
    use crate::hotkey::HotkeyEvent as E;
    match event {
        E::PasteLast => {
            if !matches!(state().phase, Phase::Idle) { return; }
            match crate::db::list_history(1, 0, "") {
                Ok(page) => {
                    if let Some(entry) = page.entries.first() {
                        if let Err(error) = crate::paste::paste_text(&entry.text) {
                            toast("error", &error);
                        }
                    } else {
                        toast("info", "No dictation to paste yet.");
                    }
                }
                Err(error) => toast("error", &error),
            }
        }
        E::PttDown => {
            // While a hands-free dictation runs, the push-to-talk chord submits it.
            if recording_mode() == Some(DictationMode::HandsFree) {
                stop();
            } else {
                start_held(DictationMode::PushToTalk);
            }
        }
        E::PttUp => stop_if(DictationMode::PushToTalk),
        E::CommandDown => begin_or_convert(DictationMode::Command),
        E::CommandUp => stop_if(DictationMode::Command),
        E::PromptDown => begin_or_convert(DictationMode::Prompt),
        E::PromptUp => stop_if(DictationMode::Prompt),
        E::ScratchpadDown => begin_or_convert(DictationMode::Scratchpad),
        E::ScratchpadUp => stop_if(DictationMode::Scratchpad),
        E::HandsFreeToggle => match recording_mode() {
            // Space added to a running push-to-talk press locks it into hands-free.
            Some(DictationMode::PushToTalk) => convert_to_hands_free(),
            Some(_) => stop(),
            None => {
                let _ = start(DictationMode::HandsFree);
            }
        },
        E::Escape => cancel(),
        E::Typed => crate::screen_context::user_typed(),
        E::UserPaste => clipboard_hint(),
    }
}

/// The pill suggests the spoken clipboard command this many times, then never again.
const CLIPBOARD_HINT_MAX: u32 = 5;

/// The first phrase of the spoken clipboard command, if it is on and the hint is still due.
fn clipboard_hint_phrase(settings: &crate::model::Settings) -> Option<String> {
    if settings.clipboard_hint_count >= CLIPBOARD_HINT_MAX {
        return None;
    }
    settings.clipboard_phrase.split(',').map(str::trim).find(|p| !p.is_empty()).map(str::to_string)
}

/// The user pasted by hand right after a dictation (links, references): next time the
/// spoken clipboard command does it. Shown at most `CLIPBOARD_HINT_MAX` times.
fn clipboard_hint() {
    if !matches!(state().phase, Phase::Idle) {
        return; // a new dictation is running
    }
    let mut settings = crate::settings::current();
    let Some(phrase) = clipboard_hint_phrase(&settings) else { return };
    settings.clipboard_hint_count += 1;
    if let Err(e) = crate::settings::save(&settings) {
        log::warn!("clipboard hint: could not count it: {e}");
    }
    if let Some(app) = app() {
        let _ = app.emit(crate::model::EV_SETTINGS_CHANGED, &settings);
    }
    log::info!("clipboard hint shown ({} of {CLIPBOARD_HINT_MAX})", settings.clipboard_hint_count);
    crate::pill::show_say_hint(&phrase);
}

/// The mode of the dictation that is recording right now.
fn recording_mode() -> Option<DictationMode> {
    let s = lock();
    matches!(s.public.phase, Phase::Recording).then_some(s.public.mode)
}

/// A key-up only ends the dictation its own chord started.
fn stop_if(mode: DictationMode) {
    if recording_mode() == Some(mode) {
        stop();
    }
}

/// Start a dictation that lives as long as its chord is held, and watch the
/// chord: a key-up Windows never delivered must not leave it recording.
fn start_held(mode: DictationMode) {
    if start(mode).is_ok() {
        let generation = lock().generation;
        spawn_hold_watchdog(generation);
    }
}

/// A longer chord (command, prompt, scratchpad) that grew out of a push-to-talk press takes
/// the running recording over instead of stopping it and opening the microphone
/// again: nothing said so far is lost and no second dictation races the first.
fn begin_or_convert(mode: DictationMode) {
    let converted = {
        let mut s = lock();
        if matches!(s.public.phase, Phase::Recording) && s.public.mode == DictationMode::PushToTalk {
            s.public.mode = mode;
            Some(s.generation)
        } else {
            None
        }
    };
    let Some(generation) = converted else {
        start_held(mode);
        return;
    };
    log::info!("push-to-talk press became {mode:?}");
    if mode == DictationMode::Command {
        let selection = crate::paste::copy_selection().unwrap_or_default();
        let mut s = lock();
        if s.generation == generation {
            s.selection = selection;
        }
    }
    emit_state(&state());
}

fn convert_to_hands_free() {
    let generation = {
        let mut s = lock();
        if !matches!(s.public.phase, Phase::Recording) || s.public.mode != DictationMode::PushToTalk {
            return;
        }
        s.public.mode = DictationMode::HandsFree;
        s.generation
    };
    log::info!("push-to-talk press became hands-free");
    crate::hotkey::set_hands_free_running(true);
    emit_state(&state());
    // The held press already runs its segment loop; this only starts one if not.
    spawn_segment_loop(generation, segment_secs(&crate::settings::current().providers));
}

fn spawn_hold_watchdog(generation: u64) {
    std::thread::spawn(move || {
        let mut misses = 0;
        loop {
            std::thread::sleep(HOLD_WATCHDOG_TICK);
            {
                let s = lock();
                if s.generation != generation
                    || !matches!(s.public.phase, Phase::Recording)
                    || s.public.mode == DictationMode::HandsFree
                {
                    return;
                }
            }
            if crate::hotkey::hold_active() {
                misses = 0;
                continue;
            }
            misses += 1;
            if misses >= HOLD_WATCHDOG_MISSES {
                log::warn!("the hotkey is no longer held but no key-up arrived, stopping the dictation");
                stop();
                return;
            }
        }
    });
}

/// A dictation could not start (microphone busy or missing, ...). Say so on the
/// pill instead of doing nothing; a dictation that is still transcribing keeps
/// the pill and only gets the toast.
fn report_start_failure(message: &str) {
    log::error!("a dictation could not start: {message}");
    let text = format!("Could not start. {message}");
    toast("error", &text);
    if matches!(lock().public.phase, Phase::Idle | Phase::Error) {
        crate::pill::set_state(PillState::Error { message: text, retry: false });
        sound(SoundKind::Error);
        let generation = GENERATION.load(Ordering::SeqCst);
        std::thread::spawn(move || {
            std::thread::sleep(ERROR_HOLD);
            if GENERATION.load(Ordering::SeqCst) == generation && matches!(state().phase, Phase::Idle | Phase::Error) {
                crate::pill::set_state(PillState::Done { tag: None });
            }
        });
    }
}

// ---------- Start ----------

/// Start a dictation. An older dictation that is still transcribing keeps going
/// in the background and still delivers its text.
pub fn start(mode: DictationMode) -> Result<(), String> {
    let result = start_inner(mode);
    if let Err(message) = &result {
        report_start_failure(message);
    }
    result
}

fn start_inner(mode: DictationMode) -> Result<(), String> {
    if matches!(lock().public.phase, Phase::Recording) {
        return Ok(());
    }

    // The microphone preview must let go of the device before a dictation opens it.
    crate::mictest::stop();

    let settings = crate::settings::current();
    let app_info = crate::winutil::foreground_app();

    // Command mode works on whatever is selected right now.
    let selection = if mode == DictationMode::Command {
        crate::paste::copy_selection().unwrap_or_default()
    } else {
        String::new()
    };

    let generation = GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
    // A manual Ctrl+V from now on belongs to this dictation, not the last paste.
    crate::hotkey::mark_delivered(false);

    let recorder = Recorder::start(&settings.microphone, move |level| {
        // This runs inside the audio callback: waiting for the pipeline lock
        // (held while the live loop or a segment cut encodes WAV) made the
        // driver drop audio mid-dictation. A skipped meter frame is invisible.
        let snapshot = {
            let Some(mut s) = try_lock() else { return };
            if s.generation != generation || !matches!(s.public.phase, Phase::Recording) {
                return;
            }
            s.public.level = level;
            s.public.clone()
        };
        crate::pill::set_state(PillState::Recording {
            level: snapshot.level,
            live_text: snapshot.live_text.clone(),
            mode: pill_mode(snapshot.mode),
        });
    })?;

    {
        let mut s = lock();
        s.public = DictationState {
            phase: Phase::Recording,
            mode,
            live_text: String::new(),
            level: 0.0,
            message: String::new(),
            started_at_ms: now_ms(),
        };
        s.recorder = Some(recorder);
        s.target_hwnd = app_info.hwnd;
        s.target_process = app_info.process_name.clone();
        s.target_title = app_info.title.clone();
        s.selection = selection;
        s.clear_parts();
        s.generation = generation;
    }
    set_pill_retry(None);
    log::info!("dictation {generation} started ({mode:?})");
    // Names from the target window as spelling hints; never waits, may find nothing.
    if mode != DictationMode::Command {
        crate::screen_context::capture(generation, app_info.hwnd, &app_info.process_name, &app_info.title);
    }

    crate::hotkey::set_active(true);
    // The push-to-talk chord alone submits a hands-free dictation, so the hook has
    // to know that one is running.
    crate::hotkey::set_hands_free_running(mode == DictationMode::HandsFree);
    sound(SoundKind::Start);
    crate::ducking::mute();
    crate::pill::set_state(PillState::Recording { level: 0.0, live_text: String::new(), mode: pill_mode(mode) });
    emit_state(&state());

    if settings.live_transcript && mode != DictationMode::Command {
        spawn_partial_loop(generation);
    }
    // Held dictations too: a long push-to-talk is transcribed while it is spoken,
    // and after the release only the last piece is left. A dictation shorter than
    // one segment is never cut and goes out as one request like before.
    spawn_segment_loop(generation, segment_secs(&settings.providers));
    Ok(())
}

/// Live transcript: every couple of seconds the last LIVE_WINDOW_SECS of audio
/// go through the STT provider and are stitched onto the text so far.
fn spawn_partial_loop(generation: u64) {
    std::thread::spawn(move || loop {
        std::thread::sleep(PARTIAL_INTERVAL);
        let (wav, clipped, segments) = {
            let s = lock();
            if s.generation != generation || !matches!(s.public.phase, Phase::Recording) {
                return;
            }
            match s.recorder.as_ref() {
                Some(r) => {
                    let (wav, clipped) = r.snapshot_tail_wav(LIVE_WINDOW_SECS);
                    (wav, clipped, s.parts.len())
                }
                None => return,
            }
        };
        // A silent tail or a pause between thoughts must not reach the
        // transcriber: that is where the hallucinated watermarks come from.
        let wav = crate::audio::trim_silence(&wav);
        if wav.is_empty() {
            continue;
        }
        if PARTIAL_IN_FLIGHT.swap(true, Ordering::SeqCst) {
            continue; // a request is already running, skip this tick
        }
        let settings = crate::settings::current();
        let dictionary = crate::db::list_dictionary().unwrap_or_default();
        let vocabulary = vocabulary_for(&dictionary, generation);
        // Context only when the window reaches back to the segment start:
        // otherwise the text before the window is not what precedes the audio.
        let context = if clipped { String::new() } else { joined_text(&lock().parts) };
        let result = crate::stt::transcribe_with_context(
            &settings.providers,
            crate::stt::SttRequest {
                wav: &wav,
                language: settings.spoken_language(),
                vocabulary: &vocabulary.words,
                short_vocabulary: &vocabulary.short,
                partial: true,
            },
            Some(&context),
        );
        PARTIAL_IN_FLIGHT.store(false, Ordering::SeqCst);

        let Ok(text) = result else { continue };
        let text = strip_artifacts(text.trim(), false);
        if text.is_empty() {
            continue;
        }
        let snapshot = {
            let mut s = lock();
            if s.generation != generation || !matches!(s.public.phase, Phase::Recording) {
                return;
            }
            // A segment was cut while the request ran: this text belongs to
            // audio that moved into it, the next tick starts fresh.
            if s.parts.len() != segments {
                continue;
            }
            let tail = if clipped { merge_live(&s.live_tail, &text) } else { text };
            s.live_tail = tail;
            let prefix = preview_text(&s.parts, &s.previews);
            s.public.live_text =
                if prefix.is_empty() { s.live_tail.clone() } else { format!("{prefix} {}", s.live_tail) };
            s.public.clone()
        };
        crate::pill::set_state(PillState::Recording {
            level: snapshot.level,
            live_text: snapshot.live_text.clone(),
            mode: pill_mode(snapshot.mode),
        });
        emit_state(&snapshot);
    });
}

/// Segment length for a dictation: whisper.cpp (the library's `local` server or a
/// custom server speaking the whisper.cpp API) gets 30 s, everything else 60 s.
fn segment_secs(providers: &crate::model::Providers) -> u64 {
    let whisper_cpp = match providers.stt_provider.as_str() {
        "local" => true,
        "custom" => providers.custom_stt_api == "whisper_cpp",
        _ => false,
    };
    if whisper_cpp { LOCAL_SEGMENT_SECS } else { SEGMENT_SECS }
}

/// Generation whose segment loop is running: a push-to-talk that turns into
/// hands-free keeps its loop instead of starting a second one.
static SEGMENT_LOOP: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// True for the first call per generation only.
fn claim_segment_loop(generation: u64) -> bool {
    SEGMENT_LOOP.swap(generation, Ordering::SeqCst) != generation
}

/// Close a segment every `secs` while the dictation records, so no single
/// request gets too large and a long dictation is transcribed while it is spoken.
/// The microphone keeps running: the recorder hands out everything up to a
/// quiet spot and keeps the rest, so no word falls into a gap between segments.
/// Cuts happen on a fixed clock; a worker thread transcribes them in order.
fn spawn_segment_loop(generation: u64, secs: u64) {
    if !claim_segment_loop(generation) {
        return;
    }
    let (tx, rx) = std::sync::mpsc::channel::<(usize, Vec<u8>)>();
    std::thread::spawn(move || transcribe_segments(generation, rx, crate::settings::current));
    std::thread::spawn(move || loop {
        for _ in 0..secs {
            std::thread::sleep(Duration::from_secs(1));
            let s = lock();
            if s.generation != generation || !matches!(s.public.phase, Phase::Recording) {
                return;
            }
        }
        // Cut and file the segment under one lock: a stop right after finds the
        // audio in `parts`, and its slot tells the finish step to wait for the
        // transcript already on its way. Nothing is lost and nothing sent twice.
        let (wav, index) = {
            let mut s = lock();
            if s.generation != generation || !matches!(s.public.phase, Phase::Recording) {
                return;
            }
            let Some(wav) = s.recorder.as_ref().map(|r| r.take_segment()) else { return };
            s.parts.push(Part::Audio(wav.clone()));
            let index = s.parts.len() - 1;
            // Keep the live text of this segment on the pill until its real
            // transcript arrives; the live tail starts over with the new audio.
            let preview = std::mem::take(&mut s.live_tail);
            s.previews.resize(index, String::new());
            s.previews.push(preview);
            open_segment(generation, index);
            (wav, index)
        };
        log::info!("dictation {generation}: segment {} cut after {secs} s", index + 1);
        if tx.send((index, wav)).is_err() {
            return;
        }
    });
}

/// Transcribes the cut segments of one dictation in spoken order. Each gets the
/// text of the segments before it as context, and each result lands in its slot
/// (for the finish step) and, while the dictation still records, in `parts`.
fn transcribe_segments(
    generation: u64,
    segments: std::sync::mpsc::Receiver<(usize, Vec<u8>)>,
    settings: impl Fn() -> crate::model::Settings,
) {
    let mut texts: Vec<String> = Vec::new();
    for (index, wav) in segments {
        // Closes the slot even if the transcription panics: the finish step never hangs.
        let mut slot = SlotGuard { generation, index, result: None };
        if is_cancelled(generation) {
            slot.result = Some(Err("cancelled".into()));
            continue;
        }
        let settings = settings();
        let dictionary = crate::db::list_dictionary().unwrap_or_default();
        let vocabulary = vocabulary_for(&dictionary, generation);
        let context = texts.iter().filter(|t| !t.is_empty()).cloned().collect::<Vec<_>>().join(" ");
        let result = transcribe_part(&wav, &settings, &vocabulary, &context);
        match &result {
            Ok(text) => {
                texts.push(text.clone());
                if let Some(mut s) = STATE.get().and_then(|m| m.lock().ok()) {
                    if s.generation == generation && matches!(s.parts.get(index), Some(Part::Audio(_))) {
                        s.parts[index] = Part::Text(text.clone());
                    }
                }
            }
            // The audio stays: the finish step tries it again, and a failure
            // there makes the whole dictation retryable.
            Err(e) => log::warn!("a segment could not be transcribed yet: {e}"),
        }
        slot.result = Some(result);
    }
}

/// A segment that is cut and on its way to the transcriber, or done.
struct SegmentSlot {
    generation: u64,
    index: usize,
    result: Option<Result<String, String>>,
}

static SEGMENT_SLOTS: Mutex<Vec<SegmentSlot>> = Mutex::new(Vec::new());
static SEGMENT_DONE: std::sync::Condvar = std::sync::Condvar::new();

fn open_segment(generation: u64, index: usize) {
    let mut slots = SEGMENT_SLOTS.lock().unwrap_or_else(|e| e.into_inner());
    slots.push(SegmentSlot { generation, index, result: None });
    // Dictations that were cancelled never collect their slots.
    let len = slots.len();
    if len > 64 {
        slots.drain(..len - 64);
    }
}

fn close_segment(generation: u64, index: usize, result: Result<String, String>) {
    let mut slots = SEGMENT_SLOTS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(slot) = slots.iter_mut().find(|s| s.generation == generation && s.index == index) {
        slot.result = Some(result);
    }
    SEGMENT_DONE.notify_all();
}

struct SlotGuard {
    generation: u64,
    index: usize,
    result: Option<Result<String, String>>,
}

impl Drop for SlotGuard {
    fn drop(&mut self) {
        let result = self.result.take().unwrap_or_else(|| Err("the segment worker stopped".into()));
        close_segment(self.generation, self.index, result);
    }
}

/// Take over the background transcripts of a dictation's segments: every part
/// that is still audio but whose segment is on its way waits for it (at most
/// `wait`) and becomes its text. A failed or late segment stays audio and is
/// sent again by `transcribe_parts`. Forgets the dictation's slots afterwards.
fn adopt_segments(generation: u64, parts: &mut [Part], wait: Duration) {
    let deadline = Instant::now() + wait;
    let mut slots = SEGMENT_SLOTS.lock().unwrap_or_else(|e| e.into_inner());
    for (index, part) in parts.iter_mut().enumerate() {
        if !matches!(part, Part::Audio(_)) {
            continue;
        }
        loop {
            let Some(slot) = slots.iter().find(|s| s.generation == generation && s.index == index) else { break };
            if let Some(result) = &slot.result {
                if let Ok(text) = result {
                    *part = Part::Text(text.clone());
                }
                break;
            }
            let now = Instant::now();
            if now >= deadline {
                log::warn!("segment {} of dictation {generation} took too long, sending it again", index + 1);
                break;
            }
            slots = SEGMENT_DONE.wait_timeout(slots, deadline - now).unwrap_or_else(|e| e.into_inner()).0;
        }
    }
    slots.retain(|s| s.generation != generation);
}

/// `context` is the text spoken right before this audio (earlier segments): it
/// seeds the transcriber so names and sentences carry across a cut.
fn transcribe_wav(
    settings: &crate::model::Settings,
    vocabulary: &Vocabulary,
    wav: &[u8],
    context: &str,
) -> Result<String, String> {
    crate::stt::transcribe_with_context(
        &settings.providers,
        crate::stt::SttRequest {
            wav,
            language: settings.spoken_language(),
            vocabulary: &vocabulary.words,
            short_vocabulary: &vocabulary.short,
            partial: false,
        },
        Some(context),
    )
}

/// Trim a part down to its audible content. `None` means it holds no speech
/// at all and must not reach the transcriber. The boolean marks parts whose
/// audio is mostly quiet: their transcripts get the watermark strip.
fn audible_part(wav: &[u8]) -> Option<(Vec<u8>, bool)> {
    let trimmed = crate::audio::trim_silence(wav);
    if trimmed.is_empty() {
        return None;
    }
    Some((trimmed, crate::audio::speech_fraction(wav) < LOW_SPEECH))
}

/// Transcribe one audio part. Silence never leaves the device, and a mostly
/// quiet part gets its transcript stripped of hallucinated watermarks.
fn transcribe_part(
    wav: &[u8],
    settings: &crate::model::Settings,
    vocabulary: &Vocabulary,
    context: &str,
) -> Result<String, String> {
    let Some((audible, suspicious)) = audible_part(wav) else {
        return Ok(String::new());
    };
    let text = transcribe_wav(settings, vocabulary, &audible, context)?;
    Ok(strip_artifacts(text.trim(), suspicious))
}

/// Cut one recorded part into pieces the transcriber can take (see `PIECE_SECS`).
/// A part up to `PIECE_SPLIT_ABOVE_SECS` comes back as the very same bytes.
fn split_long_audio(wav: Vec<u8>) -> Vec<Vec<u8>> {
    let rate = crate::audio::TARGET_RATE as usize;
    let whole_up_to = PIECE_SPLIT_ABOVE_SECS * rate;
    // 16 bit mono: two bytes per sample, so a short part is never even decoded.
    if wav.len() <= 44 + whole_up_to * 2 {
        return vec![wav];
    }
    let samples = crate::audio::decode_wav(&wav);
    if samples.len() <= whole_up_to {
        return vec![wav];
    }
    crate::audio::piece_ranges(&samples, PIECE_SECS * rate, whole_up_to, PIECE_CUT_SEARCH_SECS * rate)
        .into_iter()
        .map(|range| crate::audio::encode_wav(&samples[range]))
        .collect()
}

/// Replace every overlong audio part by its pieces, in spoken order. Runs on
/// every transcription of stored parts, so a long recording that failed before
/// this split existed also goes out in pieces on its retry.
fn split_long_parts(parts: &mut Vec<Part>) {
    if !parts.iter().any(|part| matches!(part, Part::Audio(wav) if wav.len() > 44 + PIECE_SPLIT_ABOVE_SECS * crate::audio::TARGET_RATE as usize * 2)) {
        return;
    }
    let mut split = Vec::with_capacity(parts.len() + 4);
    for part in parts.drain(..) {
        match part {
            Part::Audio(wav) => split.extend(split_long_audio(wav).into_iter().map(Part::Audio)),
            text => split.push(text),
        }
    }
    *parts = split;
}

/// Transcribes every part that is still audio, in place, so a failure halfway
/// keeps the progress. Long parts are first cut into pieces (`split_long_parts`);
/// each piece gets the text before it as context, and a failure keeps the pieces
/// already transcribed as text, so a retry only sends the rest.
/// Returns the full raw text once nothing is left.
fn transcribe_parts(
    parts: &mut Vec<Part>,
    settings: &crate::model::Settings,
    vocabulary: &Vocabulary,
) -> Result<String, String> {
    split_long_parts(parts);
    for index in 0..parts.len() {
        if let Part::Audio(wav) = &parts[index] {
            let context = joined_text(&parts[..index]);
            let text = transcribe_part(wav, settings, vocabulary, &context)?;
            parts[index] = Part::Text(text);
        }
    }
    Ok(joined_text(parts))
}

// ---------- Silence hallucination filter ----------

/// Endings of file names Remo dictates ("öffne die main.rs"): such a token is a
/// file, not a hallucinated domain, even where the ending is also a TLD.
const FILE_EXTENSIONS: &[&str] = &[
    "md", "rs", "js", "ts", "tsx", "jsx", "mjs", "json", "html", "css", "py", "toml", "yaml", "yml", "txt",
    "sh", "ps1", "lock", "csv", "pdf", "png", "jpg", "jpeg", "svg", "gif", "webp", "mp3", "mp4", "wav", "sql",
    "xml", "exe", "dll", "zip", "log", "env", "ini", "cfg", "bat", "lua", "go", "java", "kt", "swift", "cpp",
    "hpp", "rb", "php", "vue", "svelte", "docx", "xlsx", "pptx",
];

/// The token looks like a link or a bare domain. Surrounding punctuation the
/// transcriber may have glued on is ignored for the check.
/// A file extension from FILE_EXTENSIONS ("rs", "md"), without the dot.
pub(crate) fn is_file_extension(ext: &str) -> bool {
    FILE_EXTENSIONS.contains(&ext)
}

fn is_urlish(token: &str) -> bool {
    let t = token.trim_matches(|c: char| c.is_ascii_punctuation());
    if t.len() < 4 {
        return false;
    }
    let lower = t.to_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("www.") {
        return true;
    }
    match lower.rsplit_once('.') {
        Some((_, tld)) if FILE_EXTENSIONS.contains(&tld) => false,
        Some((_, tld)) => {
            tld.len() >= 2
                && tld.chars().all(|c| c.is_ascii_alphabetic())
                && lower
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_' | '~' | '/' | ':' | '?' | '=' | '&' | '%' | '+' | '#' | '@'))
        }
        None => false,
    }
}

/// Every token is link-shaped: the transcript is only a watermark. (`next()`
/// instead of `peek()` here once skipped the first token, so every one-word
/// dictation counted as a link and vanished.)
fn is_url_only(text: &str) -> bool {
    let mut tokens = text.split_whitespace().peekable();
    tokens.peek().is_some() && tokens.all(is_urlish)
}

/// The stock phrases Whisper replays on quiet audio: sign-offs, subscribe
/// pleas and subtitle credits.
fn is_known_phrase(text: &str) -> bool {
    let lower = text.to_lowercase();
    let cleaned = lower.trim_matches(|c: char| c.is_ascii_punctuation() || c.is_whitespace());
    const EXACT: &[&str] = &[
        "thank you for watching",
        "thanks for watching",
        "please subscribe",
        "danke fürs zuschauen",
        "danke fürs zusehen",
        "danke fürs zu sehen",
        "vielen dank fürs zuschauen",
    ];
    if EXACT.contains(&cleaned) {
        return true;
    }
    const PREFIX: &[&str] = &[
        "subtitles by",
        "subtitle by",
        "untertitel von",
        "untertitelung",
        "altyazı",
        "transcribed by",
        "transcription by",
        "captions by",
    ];
    PREFIX.iter().any(|p| cleaned.starts_with(p))
}

/// Strip what silence made the transcriber invent. A transcript that IS a
/// watermark (only a link or a stock phrase) is always dropped. The
/// trailing-link strip only runs on mostly quiet parts, so a dictated link
/// inside real speech survives.
fn strip_artifacts(text: &str, suspicious: bool) -> String {
    let t = text.trim();
    if t.is_empty() || is_known_phrase(t) || is_url_only(t) {
        return String::new();
    }
    if !suspicious {
        return strip_trailing_watermark(t);
    }
    // Drop the trailing run of link tokens, the usual shape of a watermark a
    // quiet tail produces.
    let tokens: Vec<&str> = t.split_whitespace().collect();
    let mut end = tokens.len();
    while end > 0 && is_urlish(tokens[end - 1]) {
        end -= 1;
    }
    tokens[..end].join(" ").trim().to_string()
}

/// Domains Whisper is known to append as a subtitle watermark; dropped at the end of any part.
const WATERMARK_DOMAINS: &[&str] = &["feyyaz.tv"];

/// The end of a part, even one full of speech, is where Whisper appends a made-up link
/// (history: "... anhalten. www.hermes.de", "... Perspektive. www.feyyaz.tv"). A last token
/// that is a "www." link standing as its own sentence (after . ? ! or ,) or a known
/// watermark domain is dropped. A link said inside a sentence ("geh auf www.x.de") stays.
fn strip_trailing_watermark(text: &str) -> String {
    let tokens: Vec<&str> = text.split_whitespace().collect();
    let Some((last, rest)) = tokens.split_last() else { return String::new() };
    let bare = last.trim_matches(|c: char| c.is_ascii_punctuation()).to_lowercase();
    let known = WATERMARK_DOMAINS.iter().any(|d| bare == *d || bare.ends_with(&format!(".{d}")));
    let own_sentence = bare.starts_with("www.")
        && is_urlish(last)
        && rest.last().is_some_and(|prev| prev.ends_with(['.', '?', '!', ',']));
    // The link comes last, a made-up sign-off right before it.
    strip_trailing_sign_off(&if known || own_sentence { rest.join(" ") } else { text.to_string() })
}

/// Sign-offs Whisper tacks onto the end of a recording (history: "... einfach. Vielen Dank."
/// and whole 0.4 s dictations of just "Vielen Dank."). Remo's call: such a last sentence is
/// always removed, even though a real one at the end of an email goes with it. Longer
/// thanks ("Vielen Dank für deine Hilfe") and a plain "Danke" stay.
const SIGN_OFFS: &[&str] = &["vielen dank", "thank you", "thank you very much", "thank you so much"];

fn strip_trailing_sign_off(text: &str) -> String {
    let t = text.trim();
    // Start of the last sentence: right after the last . ? ! that is followed by a space.
    let start = t
        .char_indices()
        .filter(|&(i, c)| matches!(c, '.' | '?' | '!') && t[i + c.len_utf8()..].starts_with(' '))
        .map(|(i, c)| i + c.len_utf8())
        .last()
        .unwrap_or(0);
    let last = t[start..].trim().trim_end_matches(['.', '!']).trim().to_lowercase();
    if SIGN_OFFS.contains(&last.as_str()) {
        t[..start].trim().to_string()
    } else {
        t.to_string()
    }
}

// ---------- Cancel ----------

/// Throw away the dictation the pill shows (recording or still processing).
/// Older dictations finishing in the background are not affected.
pub fn cancel() {
    let recorder = {
        let mut s = lock();
        if matches!(s.public.phase, Phase::Idle) {
            return;
        }
        mark_cancelled(s.generation);
        s.public = DictationState::default();
        s.clear_parts();
        s.selection.clear();
        s.recorder.take()
    };
    log::info!("dictation cancelled");
    crate::ducking::restore();
    if let Some(r) = recorder {
        let _ = r.stop();
    }
    crate::hotkey::set_active(false);
    crate::pill::set_state(PillState::Done { tag: None });
    emit_state(&state());
}

fn fail(message: &str, generation: u64) {
    show_error(message, None, generation);
}

/// The transcription failed but the recording is kept: the pill offers a retry.
fn fail_retryable(message: &str, id: &str, generation: u64) {
    show_error(message, Some(id.to_string()), generation);
}

fn set_pill_retry(id: Option<String>) {
    if let Ok(mut guard) = PILL_RETRY.lock() {
        *guard = id;
    }
}

fn show_error(message: &str, retry_id: Option<String>, generation: u64) {
    let retry = retry_id.is_some();
    log::error!("dictation {generation} failed: {message}");
    if !is_current(generation) {
        // A newer dictation owns the pill now; the failure still gets said.
        toast(
            "error",
            &if retry { format!("{message} The recording was kept, retry it from Home.") } else { message.to_string() },
        );
        return;
    }
    set_phase(Phase::Error, message);
    set_pill_retry(retry_id);
    // A retryable error says "click to retry" on its tag and that the audio is kept.
    crate::pill::set_state(PillState::Error { message: message.to_string(), retry });
    toast(
        "error",
        &if retry { format!("{message} The recording was kept, retry it from Home.") } else { message.to_string() },
    );
    sound(SoundKind::Error);
    // Only hides the pill when nothing new started in the meantime.
    let shown = GENERATION.load(Ordering::SeqCst);
    std::thread::spawn(move || {
        std::thread::sleep(if retry { RETRY_HOLD } else { ERROR_HOLD });
        if GENERATION.load(Ordering::SeqCst) == shown {
            set_pill_retry(None);
            crate::pill::set_state(PillState::Done { tag: None });
        }
    });
    let snapshot = {
        let mut s = lock();
        s.recorder = None;
        s.public = DictationState::default();
        s.public.clone()
    };
    crate::ducking::restore();
    crate::hotkey::set_active(false);
    emit_state(&snapshot);
}

// ---------- Stop and the finishing work ----------

pub fn stop() {
    // Everything that belongs to this dictation is taken out under one lock: a
    // new dictation may start right after and overwrites the shared state.
    let job = {
        let mut s = lock();
        if !matches!(s.public.phase, Phase::Recording) {
            return;
        }
        match s.recorder.take() {
            Some(recorder) => Some(Job {
                recorder,
                mode: s.public.mode,
                generation: s.generation,
                target_hwnd: s.target_hwnd,
                target_process: s.target_process.clone(),
                target_title: s.target_title.clone(),
                selection: std::mem::take(&mut s.selection),
                parts: {
                    let parts = std::mem::take(&mut s.parts);
                    s.clear_parts();
                    parts
                },
            }),
            None => {
                // Recording without a microphone must never stick: that state
                // swallowed every later hotkey until Spechy was restarted.
                log::warn!("stop found a recording without a recorder, resetting");
                s.public = DictationState::default();
                None
            }
        }
    };
    crate::hotkey::set_active(false);
    crate::ducking::restore();
    let Some(job) = job else {
        crate::pill::set_state(PillState::Done { tag: None });
        emit_state(&state());
        return;
    };
    log::info!("dictation {} stopped ({:?})", job.generation, job.mode);

    sound(SoundKind::Stop);
    set_phase(Phase::Transcribing, "");
    crate::pill::set_state(PillState::Processing);

    std::thread::spawn(move || {
        let stop_instant = Instant::now();
        let generation = job.generation;
        let live_peak = job.recorder.peak_rms();
        let (wav, duration_ms) = job.recorder.stop();

        if is_cancelled(generation) {
            return; // cancelled while we were stopping
        }

        // Levels of the last (or only) chunk, for the silence check and the log:
        // without them a quiet microphone cannot be told from a broken one.
        let level = crate::audio::levels(&wav);
        log::info!(
            "dictation {generation} audio: {:.1} s, floor {:.4}, gate {:.4}, peak {:.4} (live {:.4}), speech {:.0} %",
            duration_ms as f64 / 1000.0,
            level.floor,
            level.gate,
            level.peak,
            live_peak,
            level.speech * 100.0
        );

        if !crate::audio::has_speech(&level) && job.parts.is_empty() {
            log::info!("dictation {generation} was silent, nothing to transcribe");
            back_to_idle(generation, None);
            return;
        }

        let details = JobDetails {
            mode: job.mode,
            generation,
            target_hwnd: job.target_hwnd,
            target_process: job.target_process,
            target_title: job.target_title,
            selection: job.selection,
        };
        if let Err(message) = finish(wav, duration_ms, details, stop_instant, job.parts) {
            fail(&message, generation);
        }
    });
}

/// A stopped recording with everything needed to finish it.
struct Job {
    recorder: Recorder,
    mode: DictationMode,
    generation: u64,
    target_hwnd: isize,
    target_process: String,
    target_title: String,
    selection: String,
    parts: Vec<Part>,
}

struct JobDetails {
    mode: DictationMode,
    generation: u64,
    target_hwnd: isize,
    target_process: String,
    target_title: String,
    selection: String,
}

fn finish(
    wav: Vec<u8>,
    duration_ms: u64,
    job: JobDetails,
    stop_instant: Instant,
    mut parts: Vec<Part>,
) -> Result<(), String> {
    let settings = crate::settings::current();
    let dictionary = crate::db::list_dictionary().unwrap_or_default();
    let vocabulary = vocabulary_for(&dictionary, job.generation);

    // Keep the last recording on disk for debugging mic problems (overwritten every time).
    #[cfg(debug_assertions)]
    let _ = std::fs::write(crate::settings::data_dir().join("last-recording.wav"), &wav);

    let JobDetails { mode, generation, target_hwnd, target_process, target_title, selection } = job;
    // A scratchpad dictation is filed under the scratchpad, also when it fails and waits
    // for a retry under "Not transcribed".
    let (target_process, target_title) = target_label(mode, target_process, target_title);

    // 1) Transcribe the last (or only) chunk plus any segment that failed earlier.
    if wav.len() > 1024 {
        parts.push(Part::Audio(wav));
    }
    // Segments cut while recording may still be on their way: wait for them
    // instead of sending the same audio twice.
    adopt_segments(generation, &mut parts, SEGMENT_WAIT);
    let raw = match transcribe_parts(&mut parts, &settings, &vocabulary) {
        Ok(raw) => raw,
        Err(error) => {
            if is_cancelled(generation) {
                return Ok(()); // cancelled: the user threw it away on purpose
            }
            let pending = Pending {
                info: FailedDictation {
                    id: new_id(),
                    created_at: now_ms(),
                    mode,
                    app_name: target_process,
                    app_title: target_title,
                    duration_ms: duration_ms as i64,
                    error: error.clone(),
                },
                target_hwnd,
                selection,
                parts,
            };
            if let Err(e) = crate::failed::save(&pending) {
                log::error!("the failed recording could not be kept: {e}");
                return Err(error);
            }
            fail_retryable(&error, &pending.info.id, generation);
            return Ok(());
        }
    };

    let delivery = Delivery {
        mode,
        target: Some(target_hwnd),
        app_name: target_process,
        app_title: target_title,
        selection,
        duration_ms: duration_ms as i64,
        started: stop_instant,
        generation,
    };
    deliver(&raw, &settings, delivery)
}

/// What the transcriber gets as spelling hints.
struct Vocabulary {
    /// The dictionary words, then the names read from the screen for this dictation
    /// (`screen_context.rs`; none when nothing was read, then it is as before).
    words: Vec<String>,
    /// A few screen terms for clips too short for the whole list (`stt::SttRequest`).
    short: Vec<String>,
}

fn vocabulary_for(dictionary: &[crate::model::DictionaryEntry], generation: u64) -> Vocabulary {
    let mut words: Vec<String> = dictionary.iter().map(|d| d.word.clone()).collect();
    for term in crate::screen_context::terms(generation) {
        if !words.iter().any(|v| v.eq_ignore_ascii_case(&term)) {
            words.push(term);
        }
    }
    Vocabulary { words, short: crate::screen_context::short_terms(generation) }
}

/// Where and how a transcript ends up once it exists.
struct Delivery {
    mode: DictationMode,
    /// Window to paste into; `None` leaves the text on the clipboard (retry from
    /// the main window, where pasting would land in Spechy itself).
    target: Option<isize>,
    app_name: String,
    app_title: String,
    selection: String,
    duration_ms: i64,
    /// Latency is measured from here to the pasted text.
    started: Instant,
    generation: u64,
}

/// Back to idle, unless a newer dictation owns the state by now. `tag` is what
/// the pill names for a moment (pasted, clipboard command, copied); without one
/// it leaves right away.
fn back_to_idle(generation: u64, tag: Option<DoneTag>) {
    let snapshot = {
        let mut s = lock();
        if s.generation != generation || matches!(s.public.phase, Phase::Recording) {
            return;
        }
        s.public = DictationState::default();
        s.clear_parts();
        s.selection.clear();
        s.public.clone()
    };
    crate::pill::set_state(PillState::Done { tag });
    emit_state(&snapshot);
}

/// Polish, paste (or clipboard) and history for a finished transcript.
fn deliver(raw: &str, settings: &crate::model::Settings, delivery: Delivery) -> Result<(), String> {
    let raw = raw.trim().to_string();
    if is_cancelled(delivery.generation) {
        return Ok(());
    }
    if raw.is_empty() {
        back_to_idle(delivery.generation, None);
        return Ok(());
    }

    // 2) Polish.
    if is_current(delivery.generation) {
        set_phase(Phase::Polishing, "");
    }
    let dictionary = crate::db::list_dictionary().unwrap_or_default();
    let snippets = crate::db::list_snippets().unwrap_or_default();
    let foreground = crate::winutil::ForegroundApp {
        process_name: delivery.app_name.clone(),
        title: delivery.app_title.clone(),
        hwnd: delivery.target.unwrap_or(0),
    };
    let vibe = is_vibe_app(settings, &delivery.app_name);
    let command = delivery.mode == DictationMode::Command;

    let screen_terms = crate::screen_context::terms(delivery.generation);
    let polished = crate::polish::polish(crate::polish::PolishContext {
        screen_terms: &screen_terms,
        raw: &raw,
        settings,
        dictionary: &dictionary,
        snippets: &snippets,
        app: &foreground,
        vibe,
        prompt_mode: delivery.mode == DictationMode::Prompt,
        command_instruction: if command { Some(raw.as_str()) } else { None },
        selection: if command { Some(delivery.selection.as_str()) } else { None },
    });

    let (text, used_dictionary, used_snippets, dictionary_fixes, polish_failed) = match polished {
        Ok(r) => (r.text, r.used_dictionary, r.used_snippets, r.dictionary_fixes, false),
        Err(e) => {
            log::warn!("polish failed, using the raw transcript: {e}");
            toast("error", &format!("Cleanup failed, the raw text was used. {e}"));
            (raw.clone(), Vec::new(), Vec::new(), 0, true)
        }
    };

    if is_cancelled(delivery.generation) {
        return Ok(());
    }

    // The spoken clipboard phrase becomes the clipboard text (read now, before Spechy
    // touches the clipboard for pasting). Command mode works on a selection and skips it.
    let (text, clipboard_inserted) = if command {
        (text, false)
    } else {
        let (text, clip) = crate::polish::insert_clipboard(&text, &settings.clipboard_phrase, crate::paste::get_clipboard_text);
        if clip == crate::polish::ClipboardUse::Empty {
            toast("info", "Your clipboard has no text to insert.");
        }
        (text, clip == crate::polish::ClipboardUse::Inserted)
    };
    if text.trim().is_empty() {
        back_to_idle(delivery.generation, None);
        return Ok(());
    }

    // 3) Deliver. The scratchpad chord appends to the scratchpad; everything else goes to
    // the app we recorded from. The old `scratchpad_pinned` setting stays ignored: a pin
    // left over from an older version must never send every dictation there.
    // Spechy's own window is a normal target too (onboarding practice box).
    let scratchpad = delivery.mode == DictationMode::Scratchpad;
    let mut landed = DoneTag::Pasted;
    let mut jumped_back = false;
    // With "return to the start window" off, the text goes to whatever is in front now.
    // Command mode replaces a selection, so it always goes back to where that was.
    // The desktop and the taskbar take no text: no Ctrl+V there, the pill says how to
    // paste instead (a started-on-the-desktop dictation goes to the window in front now).
    let mut no_field = false;
    let target = match delivery.target {
        // The scratchpad takes the text itself: no window, no Ctrl+V.
        _ if scratchpad => None,
        Some(start) => {
            let follow_front = !settings.return_to_start_window && delivery.mode != DictationMode::Command;
            let front = crate::winutil::foreground_app().hwnd;
            let chosen = paste_target(start, front, follow_front, crate::winutil::is_shell_surface);
            no_field = chosen.is_none();
            chosen
        }
        None => None,
    };
    if scratchpad {
        landed = append_to_scratchpad(&text)?;
    } else if no_field {
        log::info!("dictation {}: no window that takes text, not pasted", delivery.generation);
        crate::pill::set_paste_key(&settings.hotkeys.paste_last);
        landed = DoneTag::NotPasted;
    } else if target.is_some_and(crate::winutil::is_own_process_window) {
        // Spechy's own window (onboarding practice box, any text field): moving the
        // focus to the top-level window and sending Ctrl+V loses the WebView's
        // text field, so the page inserts the text itself.
        landed = insert_into_own_window(&text)?;
    } else if let Some(target_hwnd) = target {
        let front = crate::winutil::foreground_app().hwnd;
        jumped_back = front != 0 && front != target_hwnd && !crate::winutil::is_own_process_window(front);
        crate::winutil::focus_hwnd(target_hwnd);
        // Give the target a moment to take the focus back before Ctrl+V.
        std::thread::sleep(Duration::from_millis(60));
        if let Err(e) = crate::paste::paste_text(&text) {
            log::warn!("pasting failed, falling back to typing: {e}");
            if let Err(e2) = crate::paste::type_text(&text) {
                let _ = crate::paste::set_clipboard(&text);
                return Err(format!("The text could not be inserted, it is on the clipboard. {e2}"));
            }
        }
        // Did Ctrl+V reach a text field? Only a sure "no" (a web page without a focused
        // field, a button, the desktop) changes the badge; unclear apps count as pasted.
        let field = crate::screen_context::field_state(target_hwnd, Duration::from_millis(150));
        if field == crate::screen_context::FieldState::NotWritable {
            log::info!("dictation {}: the paste target takes no text", delivery.generation);
            crate::pill::set_paste_key(&settings.hotkeys.paste_last);
            landed = DoneTag::NotPasted;
        } else {
            // A Ctrl+V by hand right after this gets the clipboard command hint.
            if clipboard_hint_phrase(settings).is_some() {
                crate::hotkey::mark_delivered(true);
            }
            // A word corrected in the field right after this becomes a suggestion.
            // Not for the clipboard command (its text is not Spechy's) or Command mode.
            if !clipboard_inserted && !command {
                crate::screen_context::watch_corrections(target_hwnd, &text);
            }
        }
    } else {
        crate::paste::set_clipboard(&text)?;
        toast("success", "The dictation is on your clipboard.");
        landed = DoneTag::Copied;
    }
    // The first time Spechy pulls a window back to the front, it says so once and
    // offers to switch that off.
    if jumped_back && settings.return_to_start_window && !settings.return_notice_shown {
        crate::notice::show_return_notice();
    }
    // The pill says when the spoken clipboard command did its job.
    let done_tag = if landed == DoneTag::Pasted && clipboard_inserted { DoneTag::Clipboard } else { landed };

    // 4) History.
    let latency_ms = delivery.started.elapsed().as_millis() as i64;
    let entry = HistoryEntry {
        id: new_id(),
        created_at: now_ms(),
        text: text.clone(),
        raw_text: raw,
        app_name: delivery.app_name,
        app_title: delivery.app_title,
        duration_ms: delivery.duration_ms,
        latency_ms,
        word_count: text.split_whitespace().count() as i64,
        flagged: false,
        mode: delivery.mode,
    };
    if let Err(e) = crate::db::insert_history_with_fixes(&entry, dictionary_fixes) {
        log::error!("the dictation could not be saved: {e}");
    } else {
        // Coins and RP for dictating, on their own thread so the dictation never waits.
        crate::economy::on_dictation_saved(entry.word_count);
    }
    let _ = crate::db::bump_dictionary_uses(&used_dictionary);
    let _ = crate::db::bump_snippet_uses(&used_snippets);
    if let Some(app) = app() {
        let _ = app.emit(EV_HISTORY_ADDED, &entry);
    }

    if polish_failed {
        let _ = crate::paste::set_clipboard(&text);
    }

    // 5) Back to idle.
    log::info!("dictation {} delivered ({} words)", delivery.generation, entry.word_count);
    back_to_idle(delivery.generation, Some(done_tag));
    Ok(())
}

/// The window a finished dictation is pasted into, `None` when none can take text.
/// `start` is where the dictation began, `front` the window in front now (0: none);
/// `follow_front` is "return to the start window" switched off. The desktop and the
/// taskbar (`is_shell`) never take text, so a dictation started there goes to the window
/// in front now, and with nothing else in front it is not pasted at all.
fn paste_target(start: isize, front: isize, follow_front: bool, is_shell: impl Fn(isize) -> bool) -> Option<isize> {
    let usable = |h: isize| h != 0 && !is_shell(h);
    if follow_front {
        // Nothing in front for a moment (switching windows): the start window.
        let pick = if front != 0 { front } else { start };
        return usable(pick).then_some(pick);
    }
    if usable(start) {
        Some(start)
    } else {
        usable(front).then_some(front)
    }
}

/// Puts a finished scratchpad dictation at the end of the scratchpad and hands the whole
/// text to an open Scratchpad page. If the database refuses, the text goes to the
/// clipboard so nothing said is lost.
fn append_to_scratchpad(text: &str) -> Result<DoneTag, String> {
    match crate::db::append_scratchpad(text) {
        Ok(all) => {
            if let Some(app) = app() {
                let _ = app.emit(EV_SCRATCHPAD, &all);
            }
            Ok(DoneTag::Scratchpad)
        }
        Err(e) => {
            let _ = crate::paste::set_clipboard(text);
            Err(format!("The scratchpad could not be saved, the text is on the clipboard. {e}"))
        }
    }
}

/// Hand a finished dictation to Spechy's own page, which inserts it at the
/// cursor of the text field last focused there. Without a page (window closed)
/// the text goes to the clipboard. Returns where it landed, for the pill.
fn insert_into_own_window(text: &str) -> Result<DoneTag, String> {
    use tauri::Manager;
    let page = app().and_then(|app| app.get_webview_window("main"));
    match page {
        Some(window) => window
            .emit(crate::model::EV_INSERT_TEXT, serde_json::json!({ "text": text }))
            .map(|_| DoneTag::Pasted)
            .map_err(|e| format!("The text could not reach the Spechy window: {e}")),
        None => {
            crate::paste::set_clipboard(text)?;
            toast("success", "The dictation is on your clipboard.");
            Ok(DoneTag::Copied)
        }
    }
}

// ---------- Retry ----------

fn retry_from_pill() {
    let id = PILL_RETRY.lock().ok().and_then(|mut guard| guard.take());
    if let Some(id) = id {
        if let Err(e) = retry(&id, true) {
            fail(&e, lock().generation);
        }
    }
}

/// Send a kept recording through transcription again. From the pill the text is
/// pasted where the dictation was meant to go; from the main window it lands on
/// the clipboard. Returns once the work has started; the outcome arrives as
/// events, a failure keeps the recording (with the progress made) for later.
pub fn retry(id: &str, into_target: bool) -> Result<(), String> {
    let mut pending = {
        let mut s = lock();
        if !matches!(s.public.phase, Phase::Idle | Phase::Error) || s.recorder.is_some() {
            return Err("Finish the current dictation first.".into());
        }
        let pending = crate::failed::load(id)?;
        let generation = GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
        s.generation = generation;
        s.public = DictationState {
            phase: Phase::Transcribing,
            mode: pending.info.mode,
            started_at_ms: now_ms(),
            ..DictationState::default()
        };
        s.clear_parts();
        s.selection.clear();
        pending
    };
    let generation = GENERATION.load(Ordering::SeqCst);
    set_pill_retry(None);
    crate::pill::set_state(PillState::Processing);
    emit_state(&state());

    std::thread::spawn(move || {
        let started = Instant::now();
        let settings = crate::settings::current();
        let dictionary = crate::db::list_dictionary().unwrap_or_default();
        // A retry has no screen of its own any more: the dictionary only.
        let vocabulary = Vocabulary { words: dictionary.iter().map(|d| d.word.clone()).collect(), short: Vec::new() };

        let raw = match transcribe_parts(&mut pending.parts, &settings, &vocabulary) {
            Ok(raw) => raw,
            Err(error) => {
                if is_cancelled(generation) {
                    return;
                }
                pending.info.error = error.clone();
                if let Err(e) = crate::failed::save(&pending) {
                    log::error!("the retry progress could not be kept: {e}");
                }
                fail_retryable(&error, &pending.info.id, generation);
                return;
            }
        };
        if is_cancelled(generation) {
            return;
        }

        let id = pending.info.id.clone();
        let delivery = Delivery {
            mode: pending.info.mode,
            target: if into_target { Some(pending.target_hwnd) } else { None },
            app_name: pending.info.app_name,
            app_title: pending.info.app_title,
            selection: pending.selection,
            duration_ms: pending.info.duration_ms,
            started,
            generation,
        };
        // The text exists now; from here on the recording is no longer needed,
        // even when pasting fails (the text is then on the clipboard).
        let result = deliver(&raw, &settings, delivery);
        crate::failed::discard(&id);
        if let Err(message) = result {
            fail(&message, generation);
        }
    });
    Ok(())
}

/// An extra app from Settings > Vibe coding matches with or without ".exe" ("zeron" and
/// "zeron.exe" both match zeron.exe); the process name is already lowercase.
fn extra_app_matches(entry: &str, process_name: &str) -> bool {
    let entry = entry.trim().to_lowercase();
    !entry.is_empty() && (entry == process_name || format!("{entry}.exe") == process_name)
}

/// Coding context: the global toggle plus a known editor or terminal.
fn is_vibe_app(settings: &crate::model::Settings, process_name: &str) -> bool {
    if !settings.vibe_coding {
        return false;
    }
    let name = process_name.to_lowercase();
    if settings.vibe_coding_apps.iter().any(|a| extra_app_matches(a, &name)) {
        return true;
    }
    crate::winutil::app_category(&name, "") == "coding"
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    #[test]
    fn the_desktop_and_the_taskbar_are_never_pasted_into() {
        // 1 = an app, 2 = another app, 10 = desktop, 11 = taskbar.
        let shell = |h: isize| h == 10 || h == 11;
        // Return to the start window (default).
        assert_eq!(paste_target(1, 2, false, shell), Some(1));
        assert_eq!(paste_target(10, 10, false, shell), None, "desktop only");
        assert_eq!(paste_target(10, 11, false, shell), None, "desktop, then the taskbar");
        assert_eq!(paste_target(11, 10, false, shell), None, "taskbar, then the desktop");
        assert_eq!(paste_target(10, 2, false, shell), Some(2), "started on the desktop, an app in front now");
        assert_eq!(paste_target(0, 0, false, shell), None, "no window at all");
        assert_eq!(paste_target(0, 2, false, shell), Some(2));
        // Paste where the focus is now.
        assert_eq!(paste_target(1, 2, true, shell), Some(2));
        assert_eq!(paste_target(1, 10, true, shell), None, "the desktop is in front now");
        assert_eq!(paste_target(1, 0, true, shell), Some(1), "nothing in front for a moment");
        assert_eq!(paste_target(10, 0, true, shell), None);
    }

    #[test]
    fn clipboard_hint_needs_a_phrase_and_stops_after_five() {
        let mut s = crate::model::Settings::default();
        s.clipboard_phrase = " , paste clipboard, clipboard rein".into();
        assert_eq!(clipboard_hint_phrase(&s).as_deref(), Some("paste clipboard"));
        s.clipboard_hint_count = CLIPBOARD_HINT_MAX - 1;
        assert!(clipboard_hint_phrase(&s).is_some());
        s.clipboard_hint_count = CLIPBOARD_HINT_MAX;
        assert_eq!(clipboard_hint_phrase(&s), None);
        s.clipboard_hint_count = 0;
        s.clipboard_phrase = String::new();
        assert_eq!(clipboard_hint_phrase(&s), None, "command switched off");
    }

    #[test]
    fn shell_window_classes() {
        for class in ["Progman", "WorkerW", "Shell_TrayWnd", "Shell_SecondaryTrayWnd"] {
            assert!(crate::winutil::is_shell_class(class), "{class}");
        }
        for class in ["CabinetWClass", "Notepad", "Chrome_WidgetWin_1", "SysListView32", ""] {
            assert!(!crate::winutil::is_shell_class(class), "{class}");
        }
    }

    /// The real desktop and taskbar windows of this session are recognized (read only).
    #[cfg(windows)]
    #[test]
    fn the_real_desktop_and_taskbar_are_shell_surfaces() {
        use windows::core::w;
        use windows::Win32::UI::WindowsAndMessaging::FindWindowW;
        let progman = unsafe { FindWindowW(w!("Progman"), None) }.map(|h| h.0 as isize).unwrap_or(0);
        let tray = unsafe { FindWindowW(w!("Shell_TrayWnd"), None) }.map(|h| h.0 as isize).unwrap_or(0);
        if progman == 0 || tray == 0 {
            return; // no Explorer shell (CI)
        }
        assert!(crate::winutil::is_shell_surface(progman));
        assert!(crate::winutil::is_shell_surface(tray));
        assert_eq!(paste_target(progman, tray, false, crate::winutil::is_shell_surface), None);
    }

    #[test]
    fn without_screen_terms_the_vocabulary_is_the_dictionary() {
        let entry = |w: &str| crate::model::DictionaryEntry {
            id: w.into(),
            word: w.into(),
            misspelling: String::new(),
            auto_learned: false,
            starred: false,
            created_at: 0,
            uses: 0,
        };
        let dictionary = vec![entry("Spechy"), entry("AI-OS")];
        // A generation no capture ever ran for.
        let vocabulary = vocabulary_for(&dictionary, u64::MAX - 7);
        assert_eq!(vocabulary.words, ["Spechy", "AI-OS"]);
        assert!(vocabulary.short.is_empty());
    }

    #[test]
    fn extra_coding_apps_match_with_or_without_exe() {
        assert!(extra_app_matches("zeron", "zeron.exe"));
        assert!(extra_app_matches(" Zeron.exe ", "zeron.exe"));
        assert!(!extra_app_matches("zero", "zeron.exe"));
        assert!(!extra_app_matches("", "zeron.exe"));
    }

    #[test]
    fn trailing_watermark_links_are_dropped_from_real_speech() {
        // Cases from the dictation history.
        assert_eq!(strip_artifacts("den Agent kurz anhalten. www.hermes.de", false), "den Agent kurz anhalten.");
        assert_eq!(strip_artifacts("Ist es auch IMDb? www.feyyaz.tv", false), "Ist es auch IMDb?");
        assert_eq!(strip_artifacts("und dann sieht man das direkt www.feyyaz.tv", false), "und dann sieht man das direkt");
        // A link said inside a sentence stays, also at the end.
        assert_eq!(strip_artifacts("geh mal auf www.example.de", false), "geh mal auf www.example.de");
        assert_eq!(strip_artifacts("www.example.de ist die Seite.", false), "www.example.de ist die Seite.");
    }

    #[test]
    fn a_trailing_vielen_dank_is_dropped() {
        assert_eq!(strip_artifacts("Das ist hier alles grad schlecht einfach. Vielen Dank.", false), "Das ist hier alles grad schlecht einfach.");
        assert_eq!(strip_artifacts("Vielen Dank.", false), "");
        assert_eq!(strip_artifacts("Is that clear? Thank you!", false), "Is that clear?");
        // Longer thanks, a plain Danke and thanks mid-text stay.
        assert_eq!(strip_artifacts("Vielen Dank für deine Hilfe.", false), "Vielen Dank für deine Hilfe.");
        assert_eq!(strip_artifacts("Super, danke.", false), "Super, danke.");
        assert_eq!(strip_artifacts("Vielen Dank. Dann bis morgen.", false), "Vielen Dank. Dann bis morgen.");
        // Both artifacts at once.
        assert_eq!(strip_artifacts("Bis dann. Vielen Dank. www.feyyaz.tv", false), "Bis dann.");
    }

    #[test]
    fn scratchpad_dictations_are_filed_under_the_scratchpad() {
        let label = |mode| target_label(mode, "code.exe".into(), "main.rs - Visual Studio Code".into());
        assert_eq!(label(DictationMode::Scratchpad), ("spechy.exe".to_string(), "Scratchpad".to_string()));
        for mode in [DictationMode::PushToTalk, DictationMode::HandsFree, DictationMode::Command, DictationMode::Prompt] {
            assert_eq!(label(mode).0, "code.exe", "{mode:?} keeps the app it was recorded from");
        }
        // The pill names the scratchpad, the other modes as before.
        assert_eq!(pill_mode(DictationMode::Scratchpad), PillMode::Scratchpad);
        assert_eq!(pill_mode(DictationMode::PushToTalk), PillMode::Dictate);
        assert_eq!(pill_mode(DictationMode::Prompt), PillMode::Forge);
        // The coding app the user was in does not turn the scratchpad note into code mode.
        let mut settings = crate::model::Settings::default();
        settings.vibe_coding = true;
        assert!(is_vibe_app(&settings, "code.exe"));
        assert!(!is_vibe_app(&settings, &label(DictationMode::Scratchpad).0));
    }

    #[test]
    fn failed_dictation_does_not_block_update() {
        assert!(!phase_is_busy(Phase::Idle));
        assert!(!phase_is_busy(Phase::Error), "a failed dictation leaves Error behind, nothing runs");
        assert!(phase_is_busy(Phase::Recording));
        assert!(phase_is_busy(Phase::Transcribing));
        assert!(phase_is_busy(Phase::Polishing));
    }

    fn custom_settings(base_url: &str) -> crate::model::Settings {
        let mut settings = crate::model::Settings::default();
        settings.providers.stt_provider = "custom".into();
        settings.providers.custom_stt_base_url = base_url.into();
        settings.providers.custom_stt_model = "whisper-1".into();
        settings
    }

    /// The next complete upload (a POST whose multipart body ends with the closing
    /// boundary) on a test server. Anything else is dropped without an answer:
    /// tools on the machine (Zeron's port detection) send "HEAD /" to every new
    /// localhost port, and such a probe once used up a scripted answer, so the
    /// real upload behind it was refused and the test failed now and then.
    fn accept_upload(listener: &std::net::TcpListener) -> Option<(std::net::TcpStream, Vec<u8>)> {
        for _ in 0..50 {
            let Ok((mut stream, _)) = listener.accept() else { continue };
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
            let mut buffer = [0u8; 65536];
            let mut request = Vec::new();
            loop {
                let n = stream.read(&mut buffer).unwrap_or(0);
                request.extend_from_slice(&buffer[..n]);
                if n == 0 || request.ends_with(b"--\r\n") || (request.len() >= 5 && !request.starts_with(b"POST ")) {
                    break;
                }
            }
            if request.starts_with(b"POST ") && request.ends_with(b"--\r\n") {
                return Some((stream, request));
            }
        }
        None
    }

    /// Answers every request with one transcript, like an OpenAI-compatible server.
    fn fake_server(transcript: &'static str, requests: usize) -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for _ in 0..requests {
                let Some((mut stream, _request)) = accept_upload(&listener) else { return };
                let body = format!("{{\"text\":\"{transcript}\"}}");
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        format!("http://{address}/v1")
    }

    /// Half a second of loud audio: a part the transcriber is meant to see.
    fn loud_wav() -> Vec<u8> {
        crate::audio::encode_wav(&vec![16_000; 8000])
    }

    #[test]
    fn a_failed_transcription_keeps_every_part_for_the_retry() {
        // Nothing listens on the discard port, the request fails at once.
        let settings = custom_settings("http://127.0.0.1:9/v1");
        let mut parts = vec![Part::Text("first minute".into()), Part::Audio(loud_wav())];
        let before = parts.clone();
        assert!(transcribe_parts(&mut parts, &settings, &Vocabulary { words: Vec::new(), short: Vec::new() }).is_err());
        assert_eq!(parts, before);
    }

    #[test]
    fn a_whole_failed_chain_keeps_every_part_for_the_retry() {
        // Main provider and fallback both refuse (nothing listens on port 9): the
        // error reaches `finish`, which files the dictation under "Not transcribed".
        let mut settings = custom_settings("http://127.0.0.1:9/v1");
        settings.providers.stt_provider = "cloudflare".into();
        settings.providers.cloudflare_base_url = "http://127.0.0.1:9/v1".into();
        settings.providers.cloudflare_api_key = "token".into();
        settings.providers.stt_fallbacks = vec!["custom".into()];
        let mut parts = vec![Part::Text("first minute".into()), Part::Audio(loud_wav())];
        let before = parts.clone();
        let error = transcribe_parts(&mut parts, &settings, &Vocabulary { words: Vec::new(), short: Vec::new() }).unwrap_err();
        assert!(error.contains("Your server"), "{error}");
        assert_eq!(parts, before);
    }

    #[test]
    fn a_silent_part_never_reaches_the_server() {
        // Port 9 refuses everything; a silent part must not even be sent.
        let settings = custom_settings("http://127.0.0.1:9/v1");
        let silent = crate::audio::encode_wav(&vec![0; 16000]);
        let mut parts = vec![Part::Text("real".into()), Part::Audio(silent)];
        let raw = transcribe_parts(&mut parts, &settings, &Vocabulary { words: Vec::new(), short: Vec::new() }).unwrap();
        assert_eq!(raw, "real");
    }

    #[test]
    fn a_watermark_transcript_is_dropped() {
        // The classics a quiet recording invents: bare links and stock phrases.
        assert_eq!(strip_artifacts("www.turkcealtyazi.org", false), "");
        assert_eq!(strip_artifacts("www.feyyaz.tv", false), "");
        assert_eq!(strip_artifacts("https://www.subtitle.site/video", false), "");
        assert_eq!(strip_artifacts("Thank you for watching!", false), "");
        assert_eq!(strip_artifacts("Subtitles by OpenSubtitles", false), "");
    }

    #[test]
    fn real_speech_keeps_its_links() {
        // Not suspicious: nothing is touched, a dictated link survives.
        assert_eq!(
            strip_artifacts("schau dir github.com an", false),
            "schau dir github.com an"
        );
        // Suspicious audio: the link stays too when it is not trailing.
        assert_eq!(
            strip_artifacts("schau dir github.com an", true),
            "schau dir github.com an"
        );
        // Suspicious audio: only the trailing watermark goes.
        assert_eq!(strip_artifacts("echter text www.junk.com", true), "echter text");
        assert_eq!(strip_artifacts("echter text", true), "echter text");
    }

    #[test]
    fn dictated_file_names_are_not_watermarks() {
        // A short push-to-talk clip is often "mostly quiet": its trailing file
        // name used to go as a link, a bare file name dropped the whole dictation.
        assert_eq!(strip_artifacts("öffne die main.rs", true), "öffne die main.rs");
        assert_eq!(strip_artifacts("README.md", false), "README.md");
        assert_eq!(strip_artifacts("lies package.json und Node.js", true), "lies package.json und Node.js");
        // Real domains still count as links.
        assert_eq!(strip_artifacts("echter text www.junk.md", true), "echter text");
        assert_eq!(strip_artifacts("feyyaz.tv", false), "");
    }

    #[test]
    fn a_one_word_dictation_survives() {
        // From 0.1.9 on every one-word transcript counted as "only a link".
        for word in ["Ja.", "Danke.", "Okay", "Spechy"] {
            assert_eq!(strip_artifacts(word, false), word);
            assert_eq!(strip_artifacts(word, true), word);
        }
        // A real word in front of a link is no watermark either.
        assert!(!is_url_only("hallo www.example.de"));
        assert!(is_url_only("www.example.de"));
    }

    #[test]
    fn a_retry_joins_the_kept_text_and_the_new_transcripts_in_order() {
        let settings = custom_settings(&fake_server("second part", 2));
        let mut parts = vec![Part::Audio(loud_wav()), Part::Text("middle".into()), Part::Audio(loud_wav())];
        let raw = transcribe_parts(&mut parts, &settings, &Vocabulary { words: Vec::new(), short: Vec::new() }).unwrap();
        assert_eq!(raw, "second part middle second part");
        assert!(parts.iter().all(|part| matches!(part, Part::Text(_))));
    }

    #[test]
    fn an_older_dictation_never_resets_a_newer_one() {
        // Dictation 7 records while 6 is still finishing in the background: the
        // late steps of 6 (silent, failed, delivered) must leave 7 alone. The
        // old code reset the shared state here, dropped the new recorder or
        // left it recording with Escape and the Start-menu guard stuck.
        {
            let mut s = lock();
            s.generation = 7;
            s.public.phase = Phase::Recording;
            s.public.mode = DictationMode::Prompt;
        }
        back_to_idle(6, None);
        show_error("old failure", None, 6);
        let s = lock();
        assert_eq!(s.generation, 7);
        assert!(matches!(s.public.phase, Phase::Recording));
        assert_eq!(s.public.mode, DictationMode::Prompt);
    }

    #[test]
    fn live_window_is_stitched_onto_the_text_so_far() {
        // The window starts in the middle of "Anna": the clipped word is dropped
        // and the join happens where the next words already stood.
        assert_eq!(
            merge_live(
                "Hallo Anna, danke für das Update. Ich schicke",
                "nna, danke für das Update. Ich schicke dir morgen die Dateien."
            ),
            "Hallo Anna, danke für das Update. Ich schicke dir morgen die Dateien."
        );
        // Punctuation and case differences do not stop the match.
        assert_eq!(merge_live("one two three four five", "wo Three, four five six"), "one two Three, four five six");
        // No overlap at all: an ellipsis marks the gap, nothing is invented.
        assert_eq!(merge_live("erster Satz", "xyz ganz anders hier"), "erster Satz \u{2026} ganz anders hier");
        // Nothing before yet, or nothing usable in the window.
        assert_eq!(merge_live("", "frischer Text"), "frischer Text");
        assert_eq!(merge_live("bisher", "nur"), "bisher");
        // A repeated phrase joins at its latest occurrence.
        assert_eq!(merge_live("a b c x a b c", "q a b c d"), "a b c x a b c d");
    }

    #[test]
    fn preview_text_shows_segments_still_in_flight() {
        let parts = vec![Part::Text("erste Minute".into()), Part::Audio(Vec::new()), Part::Audio(Vec::new())];
        let previews = vec![String::new(), "zweite Minute live".into()];
        assert_eq!(preview_text(&parts, &previews), "erste Minute zweite Minute live");
        assert_eq!(preview_text(&[], &[]), "");
    }

    #[test]
    fn escape_cancels_only_the_dictation_it_was_meant_for() {
        mark_cancelled(1001);
        assert!(is_cancelled(1001));
        assert!(!is_cancelled(1002), "a newer dictation is not cancelled by an older Escape");
        for g in 2000..2100 {
            mark_cancelled(g);
        }
        assert!(is_cancelled(2099));
    }

    #[test]
    fn hands_free_context_reaches_the_transcriber() {
        // The text of the earlier segment travels with the next request.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (seen_tx, seen_rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            if let Some((mut stream, request)) = accept_upload(&listener) {
                let _ = seen_tx.send(String::from_utf8_lossy(&request).to_string());
                let body = "{\"text\":\"zweiter Teil\"}";
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        let settings = custom_settings(&format!("http://{address}/v1"));
        let mut parts = vec![Part::Text("Der Kunde heisst Giovanni.".into()), Part::Audio(loud_wav())];
        let raw = transcribe_parts(&mut parts, &settings, &Vocabulary { words: Vec::new(), short: Vec::new() }).unwrap();
        assert_eq!(raw, "Der Kunde heisst Giovanni. zweiter Teil");
        let request = seen_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(request.contains("Giovanni"), "the earlier text was not sent as prompt context");
    }

    /// Answers request after request from a script (status, transcript) and hands
    /// every request it saw to the test.
    fn scripted_server(script: Vec<(u16, &'static str)>) -> (String, std::sync::mpsc::Receiver<String>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (seen_tx, seen_rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for (status, transcript) in script {
                let Some((mut stream, request)) = accept_upload(&listener) else { return };
                // Only the text fields matter to the tests, not the audio bytes.
                let text: String = String::from_utf8_lossy(&request).chars().filter(|c| c.is_ascii_graphic() || *c == ' ').collect();
                let _ = seen_tx.send(text);
                let body = if status == 200 { format!("{{\"text\":\"{transcript}\"}}") } else { "{}".to_string() };
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        (format!("http://{address}/v1"), seen_rx)
    }

    /// Seconds of loud audio as one recorded part.
    fn loud_wav_secs(secs: usize) -> Vec<u8> {
        crate::audio::encode_wav(&vec![16_000; secs * crate::audio::TARGET_RATE as usize])
    }

    fn no_vocabulary() -> Vocabulary {
        Vocabulary { words: Vec::new(), short: Vec::new() }
    }

    #[test]
    fn a_long_part_is_cut_into_pieces_without_losing_a_sample() {
        let rate = crate::audio::TARGET_RATE as usize;
        let mut samples: Vec<i16> = (0..200 * rate).map(|i| if i % 7 == 0 { 0 } else { 12_000 }).collect();
        samples[57 * rate..57 * rate + rate / 2].iter_mut().for_each(|s| *s = 0);
        let wav = crate::audio::encode_wav(&samples);
        let pieces = split_long_audio(wav);
        assert!(pieces.len() >= 4);
        let decoded: Vec<Vec<i16>> = pieces.iter().map(|p| crate::audio::decode_wav(p)).collect();
        for piece in &decoded[..decoded.len() - 1] {
            assert!(piece.len() <= PIECE_SECS * rate);
        }
        assert!(decoded.last().unwrap().len() <= PIECE_SPLIT_ABOVE_SECS * rate);
        // The first cut lands in the pause.
        assert!(decoded[0].len() > 57 * rate && decoded[0].len() < 57 * rate + rate / 2);
        assert_eq!(decoded.concat(), samples);
    }

    #[test]
    fn a_part_up_to_a_minute_stays_the_very_same_bytes() {
        for secs in [1, 60, 62] {
            let wav = loud_wav_secs(secs);
            assert_eq!(split_long_audio(wav.clone()), vec![wav.clone()]);
            let mut parts = vec![Part::Text("vorher".into()), Part::Audio(wav.clone())];
            split_long_parts(&mut parts);
            assert_eq!(parts, vec![Part::Text("vorher".into()), Part::Audio(wav)]);
        }
    }

    #[test]
    fn a_long_held_dictation_goes_out_in_pieces_with_the_text_so_far() {
        let (url, seen) = scripted_server(vec![(200, "Erstes Stueck Giovanni."), (200, "zweites Stueck."), (200, "drittes.")]);
        let settings = custom_settings(&url);
        let mut parts = vec![Part::Audio(loud_wav_secs(130))];
        let raw = transcribe_parts(&mut parts, &settings, &no_vocabulary()).unwrap();
        assert_eq!(raw, "Erstes Stueck Giovanni. zweites Stueck. drittes.");
        let requests: Vec<String> = seen.try_iter().collect();
        assert_eq!(requests.len(), 3);
        assert!(!requests[0].contains("Giovanni"));
        assert!(requests[1].contains("Giovanni"), "the first piece was not sent as context");
        assert!(requests[2].contains("Giovanni") && requests[2].contains("zweites"));
    }

    #[test]
    fn a_failed_piece_keeps_the_pieces_before_it_as_text_for_the_retry() {
        let (url, _seen) = scripted_server(vec![(200, "Erstes Stueck."), (500, "")]);
        let settings = custom_settings(&url);
        let mut parts = vec![Part::Audio(loud_wav_secs(130))];
        assert!(transcribe_parts(&mut parts, &settings, &no_vocabulary()).is_err());
        assert_eq!(parts.len(), 3);
        assert_eq!(parts[0], Part::Text("Erstes Stueck.".into()));
        assert!(matches!(parts[1], Part::Audio(_)) && matches!(parts[2], Part::Audio(_)));
        // Every sample that was not transcribed yet is still there.
        let rest: usize = parts[1..]
            .iter()
            .map(|p| match p { Part::Audio(wav) => crate::audio::decode_wav(wav).len(), Part::Text(_) => 0 })
            .sum();
        assert!(rest >= 70 * crate::audio::TARGET_RATE as usize);

        // The retry only sends what is left, with the kept text as context.
        let (url, seen) = scripted_server(vec![(200, "zweites."), (200, "drittes.")]);
        let settings = custom_settings(&url);
        let raw = transcribe_parts(&mut parts, &settings, &no_vocabulary()).unwrap();
        assert_eq!(raw, "Erstes Stueck. zweites. drittes.");
        let requests: Vec<String> = seen.try_iter().collect();
        assert_eq!(requests.len(), 2);
        assert!(requests[0].contains("Erstes"));
    }

    #[test]
    fn a_port_probe_never_eats_an_answer_of_the_test_server() {
        // Tools on the machine (Zeron's port detection) open every new localhost
        // port with "HEAD /" right after it starts listening. Such a probe must not
        // use up a scripted answer or end the server, or the real upload behind it
        // is refused (the flaky a_long_held_... and a_failed_piece_... runs).
        let (url, seen) = scripted_server(vec![(200, "nur ein Teil.")]);
        let port = url.trim_start_matches("http://127.0.0.1:").trim_end_matches("/v1");
        let mut probe = std::net::TcpStream::connect(("127.0.0.1", port.parse::<u16>().unwrap())).unwrap();
        // The server may drop the probe after its first bytes, so the rest can fail.
        let _ = write!(probe, "HEAD / HTTP/1.1\r\nHost: localhost:{port}\r\nConnection: close\r\n\r\n");
        let _ = probe.set_read_timeout(Some(Duration::from_secs(5)));
        let _ = probe.read(&mut [0u8; 256]);
        drop(probe);
        let settings = custom_settings(&url);
        let mut parts = vec![Part::Audio(loud_wav())];
        assert_eq!(transcribe_parts(&mut parts, &settings, &no_vocabulary()).unwrap(), "nur ein Teil.");
        assert_eq!(seen.try_iter().count(), 1, "only the real upload reaches the script");
    }

    #[test]
    fn whisper_cpp_servers_get_half_minute_segments() {
        let mut providers = crate::model::Providers::default();
        for (provider, api, secs) in [
            ("groq", "openai", SEGMENT_SECS),
            ("auto", "openai", SEGMENT_SECS),
            ("cloudflare", "openai", SEGMENT_SECS),
            ("local", "openai", LOCAL_SEGMENT_SECS),
            ("custom", "openai", SEGMENT_SECS),
            ("custom", "whisper_cpp", LOCAL_SEGMENT_SECS),
        ] {
            providers.stt_provider = provider.into();
            providers.custom_stt_api = api.into();
            assert_eq!(segment_secs(&providers), secs, "{provider}/{api}");
        }
        assert_eq!((SEGMENT_SECS, LOCAL_SEGMENT_SECS), (60, 30));
    }

    #[test]
    fn a_dictation_runs_one_segment_loop_even_when_it_changes_mode() {
        let generation = 9_000_001;
        assert!(claim_segment_loop(generation));
        // Push-to-talk became hands-free: same generation, no second loop.
        assert!(!claim_segment_loop(generation));
        assert!(claim_segment_loop(generation + 1));
        assert!(!claim_segment_loop(generation + 1));
    }

    #[test]
    fn segments_cut_while_holding_are_transcribed_in_the_background_and_taken_over() {
        let generation = 9_100_001;
        let (url, seen) = scripted_server(vec![(200, "Erster Teil Giovanni."), (200, "zweiter Teil.")]);
        let settings = custom_settings(&url);
        let (tx, rx) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || transcribe_segments(generation, rx, move || settings.clone()));
        // Two cut segments, as the loop files them, then the release with the last piece.
        let mut parts = vec![Part::Audio(loud_wav_secs(3)), Part::Audio(loud_wav_secs(3))];
        for (index, part) in parts.iter().enumerate() {
            let Part::Audio(wav) = part else { unreachable!() };
            open_segment(generation, index);
            tx.send((index, wav.clone())).unwrap();
        }
        drop(tx);
        adopt_segments(generation, &mut parts, Duration::from_secs(10));
        worker.join().unwrap();
        assert_eq!(parts, vec![Part::Text("Erster Teil Giovanni.".into()), Part::Text("zweiter Teil.".into())]);
        let requests: Vec<String> = seen.try_iter().collect();
        assert_eq!(requests.len(), 2, "every segment went out exactly once");
        assert!(requests[1].contains("Giovanni"), "the first segment was not sent as context");
        // The slots are gone once the dictation took them over.
        assert!(SEGMENT_SLOTS.lock().unwrap().iter().all(|s| s.generation != generation));
    }

    #[test]
    fn a_failed_background_segment_stays_audio_for_the_finish_step() {
        let generation = 9_200_001;
        let (url, _seen) = scripted_server(vec![(500, "")]);
        let settings = custom_settings(&url);
        let (tx, rx) = std::sync::mpsc::channel();
        let wav = loud_wav_secs(2);
        open_segment(generation, 0);
        tx.send((0, wav.clone())).unwrap();
        drop(tx);
        transcribe_segments(generation, rx, move || settings.clone());
        let mut parts = vec![Part::Audio(wav.clone()), Part::Audio(loud_wav_secs(1))];
        adopt_segments(generation, &mut parts, Duration::from_secs(5));
        assert_eq!(parts[0], Part::Audio(wav));
        assert!(matches!(parts[1], Part::Audio(_)));
    }

    #[test]
    fn a_short_dictation_has_no_segments_and_never_waits() {
        let started = Instant::now();
        let wav = loud_wav_secs(1);
        let mut parts = vec![Part::Audio(wav.clone())];
        adopt_segments(9_300_001, &mut parts, Duration::from_secs(30));
        assert_eq!(parts, vec![Part::Audio(wav)]);
        assert!(started.elapsed() < Duration::from_millis(200));
    }

    #[test]
    fn a_segment_worker_that_dies_never_leaves_the_finish_step_waiting() {
        let generation = 9_400_001;
        open_segment(generation, 0);
        std::thread::spawn(move || {
            let _slot = SlotGuard { generation, index: 0, result: None };
            panic!("worker died");
        })
        .join()
        .unwrap_err();
        let started = Instant::now();
        let mut parts = vec![Part::Audio(loud_wav_secs(1))];
        adopt_segments(generation, &mut parts, Duration::from_secs(30));
        assert!(matches!(parts[0], Part::Audio(_)));
        assert!(started.elapsed() < Duration::from_secs(1));
    }
}
