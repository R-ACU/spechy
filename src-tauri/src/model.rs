//! Shared data model: the contract between the Rust backend and the React UI.
//! Field names are serialized as camelCase; `src/lib/ipc.ts` mirrors every type here.
//! Do not rename fields without updating ipc.ts.

use serde::{Deserialize, Serialize};

// ---------- Events (backend -> UI) ----------
pub const EV_STATE: &str = "spechy://state"; // payload: DictationState
pub const EV_HISTORY_ADDED: &str = "spechy://history-added"; // payload: HistoryEntry
pub const EV_SETTINGS_CHANGED: &str = "spechy://settings-changed"; // payload: Settings
pub const EV_TOAST: &str = "spechy://toast"; // payload: Toast
pub const EV_NAVIGATE: &str = "spechy://navigate"; // payload: String (view id, e.g. "settings")
pub const EV_MIC_LEVEL: &str = "spechy://mic-level"; // payload: f32 (0.0..1.0, microphone preview only)
pub const EV_SCRATCHPAD: &str = "spechy://scratchpad"; // payload: String (full scratchpad text after a dictation landed there)
pub const EV_FAILED_CHANGED: &str = "spechy://failed-changed"; // payload: Vec<FailedDictation>, newest first
pub const EV_DICTIONARY_SUGGESTIONS: &str = "spechy://dictionary-suggestions"; // payload: Vec<DictionarySuggestion>
pub const EV_INSERT_TEXT: &str = "spechy://insert-text"; // payload: { text: String }, a dictation for a text field in Spechy's own window

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Toast {
    pub kind: String, // "info" | "error" | "success"
    pub message: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    Idle,
    Recording,
    Transcribing,
    Polishing,
    Error,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum DictationMode {
    PushToTalk,
    HandsFree,
    Command,
    /// The dictation becomes a structured prompt for an AI assistant.
    Prompt,
    /// Held on its own chord: the text goes to the end of the scratchpad, never into an app.
    Scratchpad,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DictationState {
    pub phase: Phase,
    pub mode: DictationMode,
    /// Partial transcript while recording (only when live transcript is on).
    pub live_text: String,
    /// Microphone level 0.0..1.0 for the waveform dots.
    pub level: f32,
    /// Human-readable error when phase == Error.
    pub message: String,
    pub started_at_ms: i64,
}

impl Default for DictationState {
    fn default() -> Self {
        Self {
            phase: Phase::Idle,
            mode: DictationMode::PushToTalk,
            live_text: String::new(),
            level: 0.0,
            message: String::new(),
            started_at_ms: 0,
        }
    }
}

// ---------- Settings ----------
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Hotkeys {
    /// Chords as "Ctrl+Win", "Ctrl+Win+Space", "Ctrl+Win+Shift".
    /// Keys: Ctrl, Win, Alt, Shift, Space, F1..F12, A..Z, 0..9.
    pub push_to_talk: String,
    pub hands_free: String,
    pub command: String,
    /// Held like command mode: the dictation is shaped into a prompt.
    pub prompt: String,
    pub paste_last: String,
    /// Held like push-to-talk; the text is appended to the scratchpad instead of pasted.
    /// Older settings files load with the default, their other shortcuts stay.
    pub scratchpad: String,
}
impl Default for Hotkeys {
    fn default() -> Self {
        Self {
            push_to_talk: "Ctrl+Win".into(),
            hands_free: "Ctrl+Win+Space".into(),
            command: "Ctrl+Win+Shift".into(),
            prompt: "Ctrl+Win+Alt".into(),
            paste_last: "Shift+Alt+Z".into(),
            // Keep in step with src/lib/fallback.ts.
            scratchpad: "Ctrl+Win+X".into(),
        }
    }
}

#[cfg(test)]
mod hotkey_migration_tests {
    use super::Hotkeys;

    #[test]
    fn existing_shortcuts_survive_adding_paste_last() {
        let old = r#"{"pushToTalk":"Ctrl+F2","handsFree":"Ctrl+F3","command":"Ctrl+F4"}"#;
        let keys: Hotkeys = serde_json::from_str(old).unwrap();
        assert_eq!(keys.push_to_talk, "Ctrl+F2");
        assert_eq!(keys.command, "Ctrl+F4");
        assert_eq!(keys.paste_last, "Shift+Alt+Z");
        let mut changed = keys;
        changed.paste_last = "Ctrl+Alt+P".into();
        let saved = serde_json::to_string(&changed).unwrap();
        assert_eq!(serde_json::from_str::<Hotkeys>(&saved).unwrap().paste_last, "Ctrl+Alt+P");
    }

    #[test]
    fn existing_shortcuts_survive_adding_the_scratchpad_chord() {
        // 0.1.19 and before had no `scratchpad` chord.
        let old = r#"{"pushToTalk":"Ctrl+F2","handsFree":"Ctrl+F3","command":"Ctrl+F4","prompt":"Ctrl+F5","pasteLast":"Ctrl+Alt+P"}"#;
        let keys: Hotkeys = serde_json::from_str(old).unwrap();
        assert_eq!(keys.push_to_talk, "Ctrl+F2");
        assert_eq!(keys.hands_free, "Ctrl+F3");
        assert_eq!(keys.command, "Ctrl+F4");
        assert_eq!(keys.prompt, "Ctrl+F5");
        assert_eq!(keys.paste_last, "Ctrl+Alt+P");
        assert_eq!(keys.scratchpad, "Ctrl+Win+X");
        assert_eq!(Hotkeys::default().scratchpad, "Ctrl+Win+X");
        // A changed scratchpad chord is stored and comes back, the others with it.
        let mut changed = keys;
        changed.scratchpad = "Ctrl+Win+J".into();
        let back: Hotkeys = serde_json::from_str(&serde_json::to_string(&changed).unwrap()).unwrap();
        assert_eq!(back.scratchpad, "Ctrl+Win+J");
        assert_eq!(back.push_to_talk, "Ctrl+F2");
        assert_eq!(back.paste_last, "Ctrl+Alt+P");
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Providers {
    pub groq_api_key: String,
    pub openrouter_api_key: String,
    /// "auto" (Groq if key present, else OpenRouter) | "groq" | "openrouter" | "custom"
    /// | "cloudflare" (own Workers AI Worker, `server/stt`) | "local" (the library's
    /// whisper.cpp server, started only when needed). "auto" never picks the last three.
    pub stt_provider: String,
    /// Transcription providers tried in this order when the one before fails
    /// (rate limit, quota, network, timeout). Empty keeps the old behaviour.
    pub stt_fallbacks: Vec<String>,
    pub groq_model: String,
    /// OpenRouter model used for transcription (audio-capable chat model).
    pub openrouter_stt_model: String,
    /// OpenRouter chat model for the polish step.
    pub polish_model: String,
    /// How much the cleanup may change: "off" | "light" | "balanced" | "thorough"
    /// (`PolishLevel`). Empty (an old settings.json) reads `polish_enabled_legacy`.
    #[serde(default)]
    pub polish_level: String,
    /// Old on/off switch, only read: false becomes "off", true or missing "balanced".
    #[serde(default, rename = "polishEnabled", skip_serializing)]
    pub polish_enabled_legacy: Option<bool>,
    /// Which endpoint runs the cleanup step: "openrouter" | "groq" | "custom" | "cloudflare".
    pub polish_provider: String,
    /// Cleanup providers tried in this order when the one before fails.
    pub polish_fallbacks: Vec<String>,
    /// Dictations with at most this many words skip the cleanup model (dictionary and
    /// snippets still run). 0 cleans up everything.
    pub polish_min_words: u32,
    /// Groq chat model for the cleanup step (the free tier covers this too).
    pub groq_polish_model: String,
    /// Own or local OpenAI-compatible transcription server, base url up to /v1
    /// (for example http://localhost:8000/v1). Used with /audio/transcriptions.
    pub custom_stt_base_url: String,
    /// Which API the custom transcription server speaks: "openai" (any
    /// OpenAI-compatible server) or "whisper_cpp" (the server that ships with
    /// whisper.cpp, which is not OpenAI compatible).
    pub custom_stt_api: String,
    pub custom_stt_api_key: String,
    pub custom_stt_model: String,
    /// Own or local OpenAI-compatible chat server, base url up to /v1
    /// (for example http://localhost:11434/v1). Used with /chat/completions.
    pub custom_polish_base_url: String,
    pub custom_polish_api_key: String,
    pub custom_polish_model: String,
    /// Cloudflare account ID for Workers AI called directly (`cloudflare.rs`).
    pub cloudflare_account_id: String,
    /// Legacy: Spechy's own Cloudflare Worker (`server/stt`), base url up to /v1.
    /// Only used while no account ID is set.
    pub cloudflare_base_url: String,
    /// API token (template "Workers AI"), or the Worker's bearer token on the old route.
    pub cloudflare_api_key: String,
    pub cloudflare_stt_model: String,
    pub cloudflare_polish_model: String,
    /// Library model the on-demand local server starts with; empty = best installed.
    pub local_stt_model: String,
    pub local_stt_port: u16,
    /// Minutes the on-demand local server keeps running after its last request.
    pub local_idle_minutes: u32,
}
impl Default for Providers {
    fn default() -> Self {
        Self {
            groq_api_key: String::new(),
            openrouter_api_key: String::new(),
            stt_provider: "auto".into(),
            groq_model: "whisper-large-v3-turbo".into(),
            openrouter_stt_model: "google/gemini-2.5-flash".into(),
            polish_model: "google/gemini-2.5-flash-lite".into(),
            polish_level: PolishLevel::Balanced.id().into(),
            polish_enabled_legacy: None,
            polish_provider: "openrouter".into(),
            groq_polish_model: "qwen/qwen3.8-27b".into(),
            custom_stt_base_url: String::new(),
            custom_stt_api: "openai".into(),
            custom_stt_api_key: String::new(),
            custom_stt_model: String::new(),
            custom_polish_base_url: String::new(),
            custom_polish_api_key: String::new(),
            custom_polish_model: String::new(),
            stt_fallbacks: Vec::new(),
            polish_fallbacks: Vec::new(),
            polish_min_words: 0,
            cloudflare_account_id: String::new(),
            cloudflare_base_url: String::new(),
            cloudflare_api_key: String::new(),
            cloudflare_stt_model: "@cf/openai/whisper-large-v3-turbo".into(),
            cloudflare_polish_model: "@cf/mistralai/mistral-small-3.1-24b-instruct".into(),
            local_stt_model: String::new(),
            local_stt_port: 8178,
            local_idle_minutes: 2,
        }
    }
}

/// How strongly the cleanup model may change a dictation (Settings > Providers > Cleanup).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PolishLevel {
    /// No model call; dictionary and snippets only.
    Off,
    /// Punctuation, capitals and filler sounds; every real word stays.
    Light,
    /// Also swaps a misheard word for the similar sounding one the sentence needs.
    Balanced,
    /// Also drops repeats and false starts and smooths sentences.
    Thorough,
}

impl PolishLevel {
    pub const ALL: [PolishLevel; 4] = [PolishLevel::Off, PolishLevel::Light, PolishLevel::Balanced, PolishLevel::Thorough];

    pub fn id(self) -> &'static str {
        match self {
            PolishLevel::Off => "off",
            PolishLevel::Light => "light",
            PolishLevel::Balanced => "balanced",
            PolishLevel::Thorough => "thorough",
        }
    }

    pub fn parse(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|l| l.id() == id.trim())
    }
}

impl Providers {
    /// The cleanup level, also for an old settings.json that only had `polishEnabled`.
    pub fn polish_level(&self) -> PolishLevel {
        PolishLevel::parse(&self.polish_level).unwrap_or(match self.polish_enabled_legacy {
            Some(false) => PolishLevel::Off,
            _ => PolishLevel::Balanced,
        })
    }

    /// Write the level resolved from an old `polishEnabled` into `polish_level`, so the
    /// page and the next save see it.
    pub fn migrate_polish_level(&mut self) {
        self.polish_level = self.polish_level().id().into();
        self.polish_enabled_legacy = None;
    }
}

#[cfg(test)]
mod polish_level_tests {
    use super::{PolishLevel, Providers};

    fn level_of(json: &str) -> (PolishLevel, String) {
        let mut p: Providers = serde_json::from_str(json).unwrap();
        let level = p.polish_level();
        p.migrate_polish_level();
        (level, serde_json::to_string(&p).unwrap())
    }

    #[test]
    fn old_on_off_switch_becomes_a_level() {
        let (level, saved) = level_of(r#"{"polishEnabled":false}"#);
        assert_eq!(level, PolishLevel::Off);
        assert!(saved.contains(r#""polishLevel":"off""#), "{saved}");
        assert!(!saved.contains("polishEnabled"), "the old switch is never written again: {saved}");
        assert_eq!(level_of(r#"{"polishEnabled":true}"#).0, PolishLevel::Balanced);
        assert_eq!(level_of(r#"{"groqApiKey":"x"}"#).0, PolishLevel::Balanced);
        assert_eq!(level_of("{}").0, PolishLevel::Balanced);
        assert_eq!(Providers::default().polish_level(), PolishLevel::Balanced);
    }

    #[test]
    fn a_stored_level_wins_over_the_old_switch_and_round_trips() {
        assert_eq!(level_of(r#"{"polishLevel":"thorough","polishEnabled":false}"#).0, PolishLevel::Thorough);
        for level in PolishLevel::ALL {
            let json = format!(r#"{{"polishLevel":"{}"}}"#, level.id());
            let (back, saved) = level_of(&json);
            assert_eq!(back, level);
            assert_eq!(level_of(&saved).0, level);
        }
        // Unknown values fall back like a missing one.
        assert_eq!(level_of(r#"{"polishLevel":"max"}"#).0, PolishLevel::Balanced);
        assert_eq!(level_of(r#"{"polishLevel":"max","polishEnabled":false}"#).0, PolishLevel::Off);
    }
}

/// One entry of a provider's model catalogue, shown in the settings model picker.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct ModelInfo {
    pub id: String,
    /// Human readable name; falls back to the id when the provider has none.
    pub name: String,
    /// The model can take audio input (transcription capable).
    pub audio: bool,
    /// The model costs nothing to use.
    pub free: bool,
}

// ---------- Local model library ----------

/// A graphics adapter as reported by the Windows display class registry keys.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct GpuInfo {
    pub name: String,
    /// Dedicated video memory in MB; 0 when Windows reports none.
    pub vram_mb: u64,
    /// "nvidia" | "amd" | "intel" | "other"
    pub vendor: String,
}

/// What this PC can comfortably run. Every field is best effort: a missing value
/// is 0 or an empty string and must never be read as "no hardware at all".
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct HardwareProfile {
    pub total_ram_mb: u64,
    pub available_ram_mb: u64,
    pub cpu_cores: u32,
    pub cpu_name: String,
    /// Strongest adapter, empty when only placeholder drivers were found.
    pub gpu_name: String,
    /// Dedicated memory usable for inference; 0 for integrated graphics or unknown.
    pub vram_mb: u64,
    /// "nvidia" | "amd" | "intel" | "none"
    pub gpu_vendor: String,
    pub gpus: Vec<GpuInfo>,
    /// Where downloaded models live, for example `%APPDATA%\com.remo.spechy\models`.
    pub models_dir: String,
}

/// One curated local speech model: everything the library needs to score it,
/// describe it and (when it is a single file) download it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct LocalModel {
    pub id: String,
    pub name: String,
    /// Runtime that serves this file: currently always "whisper_cpp".
    pub backend: String,
    /// Model generation as shown to people, for example "Whisper Large v3".
    pub family: String,
    /// Parameter count, for example "809M".
    pub params: String,
    /// Exact download size in bytes; used to verify the transfer.
    pub size_bytes: u64,
    /// SHA-256 of the published file, checked after the download.
    pub sha256: String,
    /// RAM the runtime needs with this model loaded for CPU inference.
    pub ram_mb: u64,
    /// Dedicated VRAM that makes this model comfortable on a GPU.
    pub vram_mb: u64,
    /// 1 (rough) .. 5 (excellent), language independent.
    pub quality: u8,
    /// 1 (slow) .. 5 (fast), relative to CPU inference.
    pub speed: u8,
    /// 1 .. 5 German transcription quality.
    pub german: u8,
    pub languages: String,
    pub english_only: bool,
    pub license: String,
    /// One sentence for the library card.
    pub note: String,
    /// File name inside the models folder.
    pub file: String,
    /// Direct download; empty when the model has to be installed by hand.
    pub url: String,
}

/// How well a model fits the machine it was scored on.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Fit {
    /// Runs on the GPU with room to spare.
    Great,
    /// Fits in RAM for CPU inference.
    Good,
    /// Fits, but leaves little room for other apps.
    Tight,
    /// Needs more memory than this PC has.
    TooBig,
}

/// A catalogue entry scored against the current machine, ready for the UI.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LocalModelFit {
    pub model: LocalModel,
    pub fit: Fit,
    pub score: i64,
    /// Best pick for this PC and the configured dictation languages.
    pub recommended: bool,
    pub installed: bool,
    /// Full path of the installed file, when it is present.
    pub installed_path: Option<String>,
    /// One line explaining the fit, for example "Runs on your RTX 4070".
    pub reason: String,
}

/// State of the whisper.cpp server Spechy can unpack and run on its own.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct LocalServerStatus {
    /// A `whisper-server.exe` is unpacked and ready to start.
    pub installed: bool,
    /// Flavors that are installed: "cpu", "cuda".
    pub installed_flavors: Vec<String>,
    /// Flavor that matches this PC, used as the default download.
    pub preferred_flavor: String,
    pub running: bool,
    /// Flavor of the running server, when there is one.
    pub flavor: Option<String>,
    pub port: u16,
    pub model_id: Option<String>,
    pub model_path: Option<String>,
    /// Pinned whisper.cpp build the download comes from.
    pub build: String,
    /// Last lines of the server log, so the UI can show why it failed.
    pub log_tail: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct AppStyleRule {
    pub id: String,
    /// Substring matched case-insensitively against the foreground process name or window title (e.g. "slack", "outlook").
    pub app_match: String,
    /// "formal" | "casual" | "neutral"
    pub tone: String,
    pub note: String,
}
impl Default for AppStyleRule {
    fn default() -> Self {
        Self { id: String::new(), app_match: String::new(), tone: "neutral".into(), note: String::new() }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct StyleSettings {
    /// "neutral" | "formal" | "casual"
    pub default_tone: String,
    pub app_rules: Vec<AppStyleRule>,
    /// Free-text rules appended to the polish prompt.
    pub custom_rules: String,
    /// Keep filler words instead of removing them.
    pub keep_fillers: bool,
}
impl Default for StyleSettings {
    fn default() -> Self {
        Self { default_tone: "neutral".into(), app_rules: vec![], custom_rules: String::new(), keep_fillers: false }
    }
}

/// Counters of the close-window hint (`close_hint.rs`). Older settings files load with
/// nothing shown yet.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct CloseHintState {
    /// How often it was shown; an ignored one counts too.
    pub shown: u32,
    /// Unix ms of the last showing, 0 = never.
    pub last_shown_ms: i64,
    /// "Got it" or "Close now" was clicked: never again.
    pub ended: bool,
}

/// The "Star on GitHub" line on Home after an update (`star_ask.rs`). Older settings files load
/// with nothing asked yet.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct StarAskState {
    /// The updated version the line asks for until one of its buttons is clicked.
    pub pending: Option<String>,
    /// How many updates have asked (at most `star_ask::MAX_ASKS`).
    pub asked: u32,
    /// "Star on GitHub" was clicked: never again.
    pub ended: bool,
}

/// Default clipboard command, keep in step with src/lib/fallback.ts.
pub const DEFAULT_CLIPBOARD_PHRASE: &str = "paste clipboard";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub user_name: String,
    /// UI language: "en" | "de"
    pub app_language: String,
    /// Theme id from src/themes/registry.ts ("ascii" by default, "system", "light", "dark", ...).
    pub theme: String,
    /// Sidebar pages switched off in Settings > Sidebar ("insights", "dictionary", "snippets",
    /// "scratchpad", "style", "games", "help"). Only the navigation hides, every feature keeps
    /// working; Home and Settings always stay. Older settings files load with every page shown.
    pub sidebar_hidden: Vec<String>,
    /// Whisper language hints, e.g. ["de", "en"]. Empty = auto.
    pub dictation_languages: Vec<String>,
    /// The language the user mainly speaks, sent to the transcriber so fast or
    /// mixed speech cannot be detected as a third language. "auto" leaves the
    /// detection to the provider; empty falls back to the first dictation language.
    pub primary_language: String,
    /// Microphone device name; empty = system default.
    pub microphone: String,
    pub hotkeys: Hotkeys,
    pub launch_at_login: bool,
    pub show_pill_always: bool,
    /// Size of the pill in percent of the base size (100 = 195 x 52 px at 100 % DPI).
    pub pill_scale: u32,
    /// Look of the pill: "halftone", "classic" or "line" (`pill::PillStyle`). Older settings
    /// files without it load as "halftone".
    pub pill_style: String,
    /// Height of the pill above the bottom of the work area in DIP, independent of the pill
    /// size (Settings > Pill > Position). `None` (also older settings files) keeps the classic
    /// place: 48 design units that grow with `pill_scale`, 34 DIP at the default 70 %.
    pub pill_offset: Option<u32>,
    pub dictation_reminder: bool,
    pub sounds: bool,
    /// Mute other apps (music, videos) while the microphone records.
    pub mute_while_dictating: bool,
    pub live_transcript: bool,
    /// Paste into the window where the dictation started, even if the user switched
    /// windows meanwhile. Off: paste into whatever window is in front when it is done.
    pub return_to_start_window: bool,
    /// The one-time notice about returning to the start window was shown.
    pub return_notice_shown: bool,
    /// Read names and file names from the target window at dictation start (Windows UI
    /// Automation) and send them as spelling hints with the dictation. Never stored.
    pub use_screen_context: bool,
    /// After a paste, watch the field for about 20 s: a single corrected word is offered
    /// as a dictionary entry (never added on its own). Windows only.
    pub suggest_words: bool,
    /// How often the pill said "next time, say <clipboard phrase>" after a manual Ctrl+V.
    pub clipboard_hint_count: u32,
    /// The "close the window to free up RAM" hint (`close_hint.rs`). Owned by the backend:
    /// a page's settings save never changes it (`commands::set_settings`).
    pub close_hint: CloseHintState,
    /// The version this installation last started as (release builds, `star_ask.rs`). `None` on
    /// settings files from before it existed. Owned by the backend like `close_hint`.
    pub last_run_version: Option<String>,
    /// The "Star on GitHub" line after an update (`star_ask.rs`). Owned by the backend.
    pub star_ask: StarAskState,
    /// Code mode in terminals/IDEs: technical terms, no prose reformatting.
    pub vibe_coding: bool,
    /// Extra process names (lowercase, e.g. "code.exe") treated as coding apps.
    pub vibe_coding_apps: Vec<String>,
    pub providers: Providers,
    pub style: StyleSettings,
    /// Left over from 0.1.13 and before ("pin dictations to the scratchpad"). Ignored: the
    /// scratchpad has its own chord (`Hotkeys::scratchpad`), an old pin must never send every
    /// dictation there. Kept so older files load and save unchanged.
    pub scratchpad_pinned: bool,
    pub onboarded: bool,
    /// Spoken phrase that puts the clipboard text at that spot of a dictation. Several phrases
    /// are comma separated; empty switches the command off. See polish::mark_clipboard.
    pub clipboard_phrase: String,
    /// Leaderboard server (https, or http on this machine). Empty = the debug default in debug builds, none in release.
    pub leaderboard_url: String,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            user_name: String::new(),
            app_language: "en".into(),
            // Keep in step with DEFAULT_THEME in src/lib/theme.ts.
            theme: "ascii".into(),
            sidebar_hidden: Vec::new(),
            dictation_languages: vec!["de".into(), "en".into()],
            primary_language: String::new(),
            microphone: String::new(),
            hotkeys: Hotkeys::default(),
            launch_at_login: false,
            show_pill_always: false,
            pill_scale: 70,
            pill_style: "halftone".into(),
            pill_offset: None,
            dictation_reminder: true,
            sounds: true,
            mute_while_dictating: false,
            live_transcript: false,
            return_to_start_window: true,
            return_notice_shown: false,
            use_screen_context: false,
            suggest_words: true,
            clipboard_hint_count: 0,
            close_hint: CloseHintState::default(),
            last_run_version: None,
            star_ask: StarAskState::default(),
            vibe_coding: true,
            vibe_coding_apps: vec![],
            providers: Providers::default(),
            style: StyleSettings::default(),
            scratchpad_pinned: false,
            onboarded: false,
            clipboard_phrase: DEFAULT_CLIPBOARD_PHRASE.into(),
            leaderboard_url: String::new(),
        }
    }
}

impl Settings {
    /// The language code to hand the transcriber, or `None` for auto-detection.
    /// Without this, fast or mixed speech is sometimes detected as a language the
    /// user does not speak at all.
    pub fn spoken_language(&self) -> Option<&str> {
        match self.primary_language.trim() {
            "auto" => None,
            "" => match self.dictation_languages.first() {
                Some(first) if !first.trim().is_empty() => Some(first.trim()),
                _ => None,
            },
            chosen => Some(chosen),
        }
    }
}

// ---------- Data ----------
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct HistoryEntry {
    pub id: String,
    /// Unix ms.
    pub created_at: i64,
    pub text: String,
    pub raw_text: String,
    pub app_name: String,
    pub app_title: String,
    pub duration_ms: i64,
    pub latency_ms: i64,
    pub word_count: i64,
    pub flagged: bool,
    pub mode: DictationMode,
}

/// A dictation whose transcription failed. Its recording is kept until the user
/// retries or discards it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FailedDictation {
    pub id: String,
    /// Unix ms of the failure.
    pub created_at: i64,
    pub mode: DictationMode,
    pub app_name: String,
    pub app_title: String,
    pub duration_ms: i64,
    /// Why the last attempt failed, readable.
    pub error: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DictionaryEntry {
    pub id: String,
    pub word: String,
    /// Misspelling that should become `word` (empty = plain vocabulary word).
    pub misspelling: String,
    pub auto_learned: bool,
    pub starred: bool,
    pub created_at: i64,
    pub uses: i64,
}

/// A word the user corrected right after a paste, offered for the dictionary.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DictionarySuggestion {
    /// What Spechy wrote.
    pub misspelling: String,
    /// What the user changed it to.
    pub word: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Snippet {
    pub id: String,
    pub trigger: String,
    pub text: String,
    pub created_at: i64,
    pub uses: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Transform {
    pub id: String,
    pub name: String,
    pub prompt: String,
    pub builtin: bool,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct DayStat {
    /// "YYYY-MM-DD"
    pub date: String,
    pub words: i64,
    pub count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct AppStat {
    pub app_name: String,
    /// "ai" | "coding" | "messages" | "documents" | "email" | "other"
    pub category: String,
    pub words: i64,
    pub count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct WordStat {
    pub word: String,
    pub count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct Stats {
    pub total_words: i64,
    pub total_dictations: i64,
    pub wpm: i64,
    pub streak_days: i64,
    pub longest_streak: i64,
    /// Words changed by the polish step (raw vs final, rough diff count).
    pub fixes: i64,
    pub dictionary_fixes: i64,
    pub words_this_month: i64,
    pub words_prev_month: i64,
    pub per_day: Vec<DayStat>,
    pub per_app: Vec<AppStat>,
    pub top_words: Vec<WordStat>,
    pub apps_used: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MicDevice {
    pub name: String,
    pub is_default: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct HistoryPage {
    pub entries: Vec<HistoryEntry>,
    pub total: i64,
}

pub fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

pub fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spoken_language_follows_the_setting_then_the_first_dictation_language() {
        let mut settings = Settings::default();
        // Empty setting: the first dictation language, so mixed German and English
        // speech is still transcribed as German instead of being guessed.
        assert_eq!(settings.spoken_language(), Some("de"));

        settings.primary_language = "en".into();
        assert_eq!(settings.spoken_language(), Some("en"));

        settings.primary_language = "auto".into();
        assert_eq!(settings.spoken_language(), None);

        settings.primary_language = String::new();
        settings.dictation_languages.clear();
        assert_eq!(settings.spoken_language(), None);
    }

    #[test]
    fn settings_with_removed_fields_still_load() {
        // `style.fixCorrections` existed briefly (spoken self-correction, removed again).
        let raw = r#"{"userName":"x","style":{"defaultTone":"casual","keepFillers":true,"fixCorrections":true}}"#;
        let s: Settings = serde_json::from_str(raw).expect("old settings.json must load");
        assert_eq!(s.user_name, "x");
        assert_eq!(s.style.default_tone, "casual");
        assert!(s.style.keep_fillers);
    }

    #[test]
    fn settings_from_before_pill_styles_load_as_halftone_and_keep_the_size() {
        // 0.1.18 and before had no `pillStyle`.
        let raw = r#"{"userName":"x","pillScale":55,"showPillAlways":true,"liveTranscript":true}"#;
        let s: Settings = serde_json::from_str(raw).expect("old settings.json must load");
        assert_eq!(s.pill_style, "halftone");
        assert_eq!(crate::pill::PillStyle::from_id(&s.pill_style), crate::pill::PillStyle::Halftone);
        assert_eq!(s.pill_scale, 55);
        assert!(s.show_pill_always && s.live_transcript);
        // Saved again, the style is stored and comes back.
        let mut s = s;
        s.pill_style = "classic".into();
        let back: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back.pill_style, "classic");
        assert_eq!(back.pill_scale, 55);
        assert_eq!(Settings::default().pill_style, "halftone");
    }

    #[test]
    fn settings_without_a_pill_position_keep_the_classic_place() {
        // 0.1.19 and before had no `pillOffset`: the pill stays where it always was.
        let raw = r#"{"userName":"x","pillScale":55,"pillStyle":"line"}"#;
        let s: Settings = serde_json::from_str(raw).expect("old settings.json must load");
        assert_eq!(s.pill_offset, None);
        assert_eq!(s.pill_scale, 55);
        assert_eq!(Settings::default().pill_offset, None);
        // Saved again it stays unset (null), and a set position comes back as it was.
        let json = serde_json::to_string(&s).unwrap();
        assert!(json.contains(r#""pillOffset":null"#));
        let back: Settings = serde_json::from_str(&json).unwrap();
        assert_eq!(back.pill_offset, None);
        let mut s = s;
        s.pill_offset = Some(240);
        let back: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back.pill_offset, Some(240));
        assert_eq!(back.pill_scale, 55);
    }

    #[test]
    fn settings_from_before_the_sidebar_section_show_every_page_and_get_the_scratchpad_chord() {
        // 0.1.19 and before had neither `sidebarHidden` nor `hotkeys.scratchpad`.
        let raw = r#"{"userName":"x","theme":"dark","scratchpadPinned":true,
            "hotkeys":{"pushToTalk":"Ctrl+Win","handsFree":"Ctrl+Win+Space","command":"Ctrl+Win+Shift","prompt":"Ctrl+Win+Alt","pasteLast":"Shift+Alt+Z"}}"#;
        let s: Settings = serde_json::from_str(raw).expect("old settings.json must load");
        assert!(s.sidebar_hidden.is_empty(), "every page stays in the sidebar");
        assert_eq!(s.hotkeys.scratchpad, "Ctrl+Win+X");
        assert_eq!(s.hotkeys.push_to_talk, "Ctrl+Win");
        assert_eq!(s.theme, "dark");
        assert!(s.scratchpad_pinned, "an old pin still loads (and stays ignored by the pipeline)");
        assert!(Settings::default().sidebar_hidden.is_empty());
        // Saved again, hidden pages come back in their order.
        let mut s = s;
        s.sidebar_hidden = vec!["style".into(), "games".into()];
        let json = serde_json::to_string(&s).unwrap();
        assert!(json.contains(r#""sidebarHidden":["style","games"]"#), "{json}");
        let back: Settings = serde_json::from_str(&json).unwrap();
        assert_eq!(back.sidebar_hidden, vec!["style".to_string(), "games".to_string()]);
        assert_eq!(back.hotkeys.scratchpad, "Ctrl+Win+X");
    }

    #[test]
    fn settings_from_before_the_star_line_load_with_nothing_asked() {
        // 0.1.19 and before had neither `lastRunVersion` nor `starAsk`.
        let raw = r#"{"userName":"x","onboarded":true,"theme":"halftone"}"#;
        let s: Settings = serde_json::from_str(raw).expect("old settings.json must load");
        assert_eq!(s.last_run_version, None);
        assert_eq!(s.star_ask, StarAskState { pending: None, asked: 0, ended: false });
        assert!(s.onboarded);
        assert_eq!(s.theme, "halftone");
        let mut s = s;
        s.last_run_version = Some("0.1.20".into());
        s.star_ask = StarAskState { pending: Some("0.1.20".into()), asked: 1, ended: false };
        let json = serde_json::to_string(&s).unwrap();
        assert!(json.contains(r#""lastRunVersion":"0.1.20""#), "{json}");
        assert!(json.contains(r#""starAsk":{"pending":"0.1.20","asked":1,"ended":false}"#), "{json}");
        let back: Settings = serde_json::from_str(&json).unwrap();
        assert_eq!(back.star_ask, s.star_ask);
        assert_eq!(back.last_run_version.as_deref(), Some("0.1.20"));
    }

    #[test]
    fn settings_from_before_the_close_hint_load_with_nothing_shown() {
        // 0.1.19 and before had no `closeHint`.
        let raw = r#"{"userName":"x","theme":"ascii","clipboardHintCount":4,"sounds":false}"#;
        let s: Settings = serde_json::from_str(raw).expect("old settings.json must load");
        assert_eq!(s.close_hint, CloseHintState { shown: 0, last_shown_ms: 0, ended: false });
        assert_eq!(s.clipboard_hint_count, 4);
        assert!(!s.sounds);
        assert_eq!(Settings::default().close_hint, CloseHintState::default());
        // A partial entry fills the rest, and saved counters come back.
        let s: Settings = serde_json::from_str(r#"{"closeHint":{"shown":2}}"#).unwrap();
        assert_eq!(s.close_hint, CloseHintState { shown: 2, last_shown_ms: 0, ended: false });
        let mut s = s;
        s.close_hint = CloseHintState { shown: 3, last_shown_ms: 1_700_000_000_000, ended: true };
        let json = serde_json::to_string(&s).unwrap();
        assert!(json.contains(r#""closeHint":{"shown":3,"lastShownMs":1700000000000,"ended":true}"#), "{json}");
        assert_eq!(serde_json::from_str::<Settings>(&json).unwrap().close_hint, s.close_hint);
    }

    #[test]
    fn the_scratchpad_mode_is_named_like_the_frontend_expects() {
        assert_eq!(serde_json::to_string(&DictationMode::Scratchpad).unwrap(), r#""scratchpad""#);
        assert_eq!(serde_json::from_str::<DictationMode>(r#""scratchpad""#).unwrap(), DictationMode::Scratchpad);
    }
}
