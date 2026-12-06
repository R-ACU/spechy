// Typed bridge to the Rust backend. Mirrors src-tauri/src/model.rs exactly (camelCase).
import { invoke, Channel } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

export type Phase = "idle" | "recording" | "transcribing" | "polishing" | "error";
/** Error text of install_update while a dictation runs (commands.rs DICTATION_RUNNING). */
export const DICTATION_RUNNING = "dictation-running";
/** "scratchpad": its own chord, the text goes to the end of the scratchpad instead of an app. */
export type DictationMode = "push-to-talk" | "hands-free" | "command" | "prompt" | "scratchpad";

export interface DictationState {
  phase: Phase;
  mode: DictationMode;
  liveText: string;
  level: number;
  message: string;
  startedAtMs: number;
}

/** Result of check_for_updates. `notes` is the GitHub release text (Markdown), absent when the release has none. */
export interface UpdateInfo { version: string; available: boolean; downloadUrl: string; notes?: string | null }

export interface Toast { kind: "info" | "error" | "success"; message: string }

/** `scratchpad`: held like push-to-talk, the text is appended to the scratchpad (default "Ctrl+Win+X"). */
export interface Hotkeys { pushToTalk: string; handsFree: string; command: string; prompt: string; pasteLast: string; scratchpad: string }

export type SttProvider = "auto" | "groq" | "openrouter" | "custom" | "cloudflare" | "local";
export type PolishProvider = "openrouter" | "groq" | "custom" | "cloudflare";
/** Cleanup strength (`PolishLevel` in model.rs). */
export type PolishLevel = "off" | "light" | "balanced" | "thorough";
/** Which catalogue the model picker asks for (also the provider id for `test_provider`). */
export type ModelSource = "groq" | "openrouter" | "custom_stt" | "custom_polish" | "cloudflare_stt" | "cloudflare_polish";

export interface Providers {
  groqApiKey: string;
  openrouterApiKey: string;
  sttProvider: SttProvider;
  groqModel: string;
  openrouterSttModel: string;
  polishModel: string;
  /** How much the cleanup may change; "off" skips the model (dictionary and snippets still run). */
  polishLevel: PolishLevel;
  polishProvider: PolishProvider;
  groqPolishModel: string;
  /** Own or local OpenAI-compatible server, base url up to /v1. */
  customSttBaseUrl: string;
  /** "openai" for any OpenAI-compatible server, "whisper_cpp" for whisper.cpp's own /inference API. */
  customSttApi: "openai" | "whisper_cpp";
  customSttApiKey: string;
  customSttModel: string;
  customPolishBaseUrl: string;
  customPolishApiKey: string;
  customPolishModel: string;
  /** Ordered stand ins after `sttProvider`: "groq" | "openrouter" | "cloudflare" | "local" | "custom", never "auto" or the main provider. */
  sttFallbacks: string[];
  /** Ordered stand ins after `polishProvider`: "groq" | "openrouter" | "cloudflare" | "custom". */
  polishFallbacks: string[];
  /** Cloudflare account ID: Workers AI is called directly (transcription and cleanup). */
  cloudflareAccountId: string;
  /** Legacy: own Cloudflare Worker (server/stt), base url up to /v1. Only used while no account ID is set. */
  cloudflareBaseUrl: string;
  /** API token (template "Workers AI"), or the Worker's bearer token on the legacy route. Never exported. */
  cloudflareApiKey: string;
  cloudflareSttModel: string;
  cloudflarePolishModel: string;
  /** Local model library id for the on demand whisper.cpp server; "" picks the best installed one. */
  localSttModel: string;
  localSttPort: number;
  /** Minutes the server Spechy started on demand keeps running after its last use. */
  localIdleMinutes: number;
  /** Dictations with at most this many words skip cleanup; 0 cleans up everything. */
  polishMinWords: number;
}

/** Live state of the provider chain (RAM only in the backend). */
export interface ChainStatus {
  /** Providers skipped until `untilMs` after a rate limit or an exhausted daily quota. */
  blocked: { provider: string; stage: "stt" | "polish"; untilMs: number }[];
  localRunning: boolean;
  localStartedByChain: boolean;
}

export interface ModelInfo { id: string; name: string; audio: boolean; free: boolean }

/** ---------- Local model library ---------- */

/** How well a model fits the machine it was scored on. */
export type LocalFit = "great" | "good" | "tight" | "too_big";

export interface GpuInfo { name: string; vramMb: number; vendor: string }

/** Best-effort hardware profile; missing values are 0 or empty, never "no PC". */
export interface HardwareProfile {
  totalRamMb: number;
  availableRamMb: number;
  cpuCores: number;
  cpuName: string;
  gpuName: string;
  /** Dedicated memory usable for inference; 0 for integrated graphics or unknown. */
  vramMb: number;
  gpuVendor: string;
  gpus: GpuInfo[];
  modelsDir: string;
}

export interface LocalModel {
  id: string;
  name: string;
  backend: string;
  family: string;
  params: string;
  sizeBytes: number;
  sha256: string;
  ramMb: number;
  vramMb: number;
  quality: number;
  speed: number;
  german: number;
  languages: string;
  englishOnly: boolean;
  license: string;
  note: string;
  file: string;
  url: string;
}

export interface LocalModelFit {
  model: LocalModel;
  fit: LocalFit;
  score: number;
  recommended: boolean;
  installed: boolean;
  installedPath: string | null;
  reason: string;
}

/** State of the whisper.cpp server Spechy can unpack and run itself. */
export interface LocalServerStatus {
  installed: boolean;
  installedFlavors: string[];
  preferredFlavor: string;
  running: boolean;
  flavor: string | null;
  port: number;
  modelId: string | null;
  modelPath: string | null;
  build: string;
  logTail: string[];
}

export type Tone = "neutral" | "formal" | "casual";
export interface AppStyleRule { id: string; appMatch: string; tone: Tone; note: string }
export interface StyleSettings { defaultTone: Tone; appRules: AppStyleRule[]; customRules: string; keepFillers: boolean }

export interface Settings {
  userName: string;
  appLanguage: "en" | "de";
  /** Theme id, resolved in src/lib/theme.ts ("system" | "light" | "dark" | extra themes). Stored as a plain string by the backend. */
  theme: string;
  /** Sidebar pages switched off in Settings > Sidebar (ids from src/lib/nav.ts). Only the navigation hides; Home and Settings always stay. */
  sidebarHidden: string[];
  dictationLanguages: string[];
  /** Language the user mainly speaks: "de", "en", "auto", or "" to follow the first dictation language. */
  primaryLanguage: string;
  microphone: string;
  hotkeys: Hotkeys;
  launchAtLogin: boolean;
  showPillAlways: boolean;
  /** Pill size in percent of the base size (50..150). */
  pillScale: number;
  /** Look of the pill, an id from `pill_styles` ("halftone", "classic", "line"). Older settings load as "halftone". */
  pillStyle: string;
  /** Height of the pill above the work area bottom in DIP, independent of the size. null: the
   *  classic place (48 design units growing with pillScale), also for older settings files. */
  pillOffset: number | null;
  dictationReminder: boolean;
  sounds: boolean;
  /** Mute other apps (music, videos) while the microphone records. */
  muteWhileDictating: boolean;
  liveTranscript: boolean;
  /** Paste into the window where the dictation started, even after switching windows. */
  returnToStartWindow: boolean;
  /** The one-time notice about returnToStartWindow was shown. */
  returnNoticeShown: boolean;
  /** Read names from the target window at dictation start as spelling hints. */
  useScreenContext: boolean;
  /** Offer a word you corrected right after a paste as a dictionary entry. */
  suggestWords: boolean;
  /** How often the pill suggested the spoken clipboard command after a manual Ctrl+V. */
  clipboardHintCount: number;
  /** Close-window hint counters, owned by the backend (close_hint.rs): a settings save never changes them. */
  closeHint: { shown: number; lastShownMs: number; ended: boolean };
  /** The version this installation last started as (release builds, star_ask.rs); null on older settings. Backend owned. */
  lastRunVersion: string | null;
  /** "Star on GitHub" line on Home after an update: `pending` is the updated version it asks for. Backend owned. */
  starAsk: { pending: string | null; asked: number; ended: boolean };
  vibeCoding: boolean;
  vibeCodingApps: string[];
  providers: Providers;
  style: StyleSettings;
  /** Left over from 0.1.13 and before; ignored by the backend (the scratchpad has its own chord). */
  scratchpadPinned: boolean;
  onboarded: boolean;
  /** Leaderboard server: https, or http on this machine. Empty = debug default in dev builds, none in release. */
  /** Spoken phrase(s), comma separated, that insert the clipboard text. Empty = off. */
  clipboardPhrase: string;
  leaderboardUrl: string;
}

export interface HistoryEntry {
  id: string; createdAt: number; text: string; rawText: string; appName: string; appTitle: string;
  durationMs: number; latencyMs: number; wordCount: number; flagged: boolean; mode: DictationMode;
}
export interface HistoryPage { entries: HistoryEntry[]; total: number }
/** A dictation whose transcription failed; its recording is kept until retried or discarded. */
export interface FailedDictation {
  id: string; createdAt: number; mode: DictationMode; appName: string; appTitle: string; durationMs: number; error: string;
}
export interface DictionarySuggestion { misspelling: string; word: string; createdAt: number }
export interface DictionaryEntry { id: string; word: string; misspelling: string; autoLearned: boolean; starred: boolean; createdAt: number; uses: number }
export interface Snippet { id: string; trigger: string; text: string; createdAt: number; uses: number }
export interface Transform { id: string; name: string; prompt: string; builtin: boolean; createdAt: number }
export interface DayStat { date: string; words: number; count: number }
export type AppCategory = "ai" | "coding" | "messages" | "documents" | "email" | "other";
export interface AppStat { appName: string; category: AppCategory; words: number; count: number }
export interface WordStat { word: string; count: number }
export interface Stats {
  totalWords: number; totalDictations: number; wpm: number; streakDays: number; longestStreak: number;
  fixes: number; dictionaryFixes: number; wordsThisMonth: number; wordsPrevMonth: number;
  perDay: DayStat[]; perApp: AppStat[]; topWords: WordStat[]; appsUsed: number;
}
export interface MicDevice { name: string; isDefault: boolean }

// ---------- Games economy (mirrors src-tauri/src/economy.rs) ----------
export type GameId = "tower" | "snake" | "comet";
export type EquipSlot = "title" | "theme" | "pill" | "tower-skin" | "snake-skin" | "comet-skin";
export type ItemKindId = EquipSlot | "profile";
export type BoxId = "basic" | "premium" | "mythic";
export type TitleRarity = "common" | "rare" | "epic" | "legendary";
export interface RankState {
  /** 0 Bronze, 1 Silver, 2 Gold, 3 Platinum, 4 Diamond, 5 Master, 6 Champion. */
  tier: number; tierId: string; tierName: string;
  /** 0..2 for I..III; null at Champion. */
  division: number | null;
  /** RP inside the current division (0..99); keeps growing at Champion. */
  rp: number; totalRp: number;
}
export interface BoxState { id: BoxId; price: number; keys: number; opened: number; sinceLegendary: number; pity: number | null }
export interface OwnedItem { itemId: string; kind: ItemKindId | string; acquiredAt: number; source: "shop" | "box" | "rank" | "dev" | string }
export interface DailyEconomy { day: string; gameCoins: number; gameCoinCap: number; bestBonuses: number; bestBonusCap: number }
/** Effective (boosted) earning values from the backend (`EARN_BOOST_PERCENT` in economy.rs); the UI never hard-codes them. */
export interface EarnRates {
  boostPercent: number;
  /** First dictation of a day at streak 1. */
  dayCoins: number;
  /** Streak ceiling of the day bonus. */
  dayCoinsMax: number;
  /** What the next dictation day pays. */
  nextDayCoins: number;
  /** Per full 1,000 words. */
  wordsCoins: number;
  /** Largest round payout before the daily cap. */
  roundCoinMax: number;
  bestBonus: number;
  divisionCoins: number;
  /** Tier promotion coins by tier index, 0 Bronze .. 6 Champion. */
  tierCoins: number[];
  /** Monday payout for rank 1, 2, 3. */
  weeklyPayout: number[];
}
export interface EconomyState {
  balance: number;
  /** Developer "unlimited coins" (debug builds only): purchases keep the balance. */
  unlimited: boolean;
  /** True in debug builds, where the developer commands work. */
  devTools: boolean;
  rank: RankState;
  boxes: BoxState[];
  inventory: OwnedItem[];
  equipped: Partial<Record<EquipSlot, string>>;
  today: DailyEconomy;
  streak: number;
  wordsTowardNext: number;
  /** Coins earned this ISO week, Monday 00:00 UTC until now (not refunds), the leaderboard's week. */
  weekEarned: number;
  earnRates: EarnRates;
  /** Last rank the player saw celebrated (stored in the database, shared by every build); null until first marked. */
  rankSeen: RankPos | null;
}
/** A place on the ladder without RP. */
export interface RankPos { tier: number; division: number | null }
export interface Promotion {
  kind: "division" | "tier";
  tier: number; tierName: string; division: number | null;
  /** Already added to the balance. */
  coins: number; boxKey: BoxId | null; title: string | null;
}
export interface GameAward {
  game: GameId; score: number; newBest: boolean; quit: boolean;
  /** min(10, f(score)) before the daily cap. */
  baseCoins: number;
  coins: number; bestBonus: number; total: number; rp: number;
  dailyCapHit: boolean; bestCapHit: boolean;
  rankBefore: RankState;
  promotions: Promotion[];
  state: EconomyState;
}
export interface BoxOpening {
  boxId: BoxId; rarity: TitleRarity; title: string; isNew: boolean;
  refund: number; usedKey: boolean; pityHit: boolean; state: EconomyState;
}
export interface RankUpResult { promotions: Promotion[]; state: EconomyState }
/** Monday payout for a top three finish last week; already in `state.balance`. */
/** One card in Settings > Pill: the real renderer's picture as a PNG data URL. */
export interface PillStyleCard {
  id: string;
  name: string;
  line: string;
  /** Empty where the backend has no offscreen renderer (Linux). */
  image: string;
  /** Physical pixels, drawn for the device pixel ratio passed in. */
  width: number;
  height: number;
}

export interface WeeklyPayout { week: string; rank: number; coins: number; state: EconomyState }

// ---------- Commands ----------
export const api = {
  // settings
  getSettings: () => invoke<Settings>("get_settings"),
  setSettings: (settings: Settings) => invoke<Settings>("set_settings", { settings }),
  listMicrophones: () => invoke<MicDevice[]>("list_microphones"),
  /** Live level meter for a microphone. Records nothing and costs nothing. */
  startMicTest: (device: string) => invoke<void>("start_mic_test", { device }),
  stopMicTest: () => invoke<void>("stop_mic_test"),
  testProvider: (provider: ModelSource, apiKey: string) => invoke<string>("test_provider", { provider, apiKey }),
  /** Checks an account ID and token as typed (one free catalogue request). */
  testCloudflare: (accountId: string, apiKey: string) => invoke<string>("test_cloudflare", { accountId, apiKey }),
  listModels: (provider: ModelSource, refresh = false) => invoke<ModelInfo[]>("list_models", { provider, refresh }),
  /** Which providers of the chain are paused right now and whether the on demand local server runs. */
  chainStatus: () => invoke<ChainStatus>("chain_status"),
  // local model library
  localHardware: () => invoke<HardwareProfile>("local_hardware"),
  listLocalModels: () => invoke<LocalModelFit[]>("list_local_models"),
  downloadLocalModel: (id: string, onProgress: (progress: { downloaded: number; total: number | null }) => void) => {
    const channel = new Channel<{ downloaded: number; total: number | null }>();
    channel.onmessage = onProgress;
    return invoke<LocalModelFit>("download_local_model", { id, onProgress: channel });
  },
  removeLocalModel: (id: string) => invoke<LocalModelFit[]>("remove_local_model", { id }),
  openModelsDir: () => invoke<void>("open_models_dir"),
  // managed local whisper.cpp server
  localServerStatus: () => invoke<LocalServerStatus>("local_server_status"),
  installLocalServer: (flavor: string, onProgress: (progress: { downloaded: number; total: number | null }) => void) => {
    const channel = new Channel<{ downloaded: number; total: number | null }>();
    channel.onmessage = onProgress;
    return invoke<LocalServerStatus>("install_local_server", { flavor, onProgress: channel });
  },
  startLocalServer: (modelId: string, port: number) => invoke<LocalServerStatus>("start_local_server", { modelId, port }),
  stopLocalServer: () => invoke<LocalServerStatus>("stop_local_server"),
  /** Does anything answer at this address within about a second? Any HTTP status counts; no model call, no key. */
  probeServer: (url: string) => invoke<boolean>("probe_server", { url }),
  getAppVersion: () => invoke<string>("get_app_version"),
  // pill look (Settings > Pill)
  pillStyles: (dpr: number) => invoke<PillStyleCard[]>("pill_styles", { dpr }),
  /** Shows the real pill for holdMs (0 ends it) at an unsaved size, style or position (DIP). */
  pillPreview: (holdMs: number, scale?: number, style?: string, offset?: number) =>
    invoke<void>("pill_preview", { holdMs, scale: scale ?? null, style: style ?? null, offset: offset ?? null }),
  /** Position slider range in DIP for the primary monitor (taskbar to the middle). */
  pillOffsetRange: () => invoke<{ min: number; max: number }>("pill_offset_range"),
  // dictation control (UI buttons; hotkeys work without these)
  getState: () => invoke<DictationState>("get_state"),
  startDictation: (mode: DictationMode) => invoke<void>("start_dictation", { mode }),
  stopDictation: () => invoke<void>("stop_dictation"),
  cancelDictation: () => invoke<void>("cancel_dictation"),
  // history
  listHistory: (limit: number, offset: number, query: string) => invoke<HistoryPage>("list_history", { limit, offset, query }),
  deleteHistory: (id: string) => invoke<void>("delete_history", { id }),
  setHistoryFlag: (id: string, flagged: boolean) => invoke<void>("set_history_flag", { id, flagged }),
  updateHistoryText: (id: string, text: string) => invoke<void>("update_history_text", { id, text }),
  repolishHistory: (id: string) => invoke<HistoryEntry>("repolish_history", { id }),
  clearHistory: () => invoke<void>("clear_history"),
  listFailedDictations: () => invoke<FailedDictation[]>("list_failed_dictations"),
  retryFailedDictation: (id: string) => invoke<void>("retry_failed_dictation", { id }), // result arrives as events
  discardFailedDictation: (id: string) => invoke<void>("discard_failed_dictation", { id }),
  // dictionary
  listDictionary: () => invoke<DictionaryEntry[]>("list_dictionary"),
  addDictionary: (word: string, misspelling: string) => invoke<DictionaryEntry>("add_dictionary", { word, misspelling }),
  updateDictionary: (entry: DictionaryEntry) => invoke<DictionaryEntry>("update_dictionary", { entry }),
  deleteDictionary: (id: string) => invoke<void>("delete_dictionary", { id }),
  /** Words corrected right after a paste, newest first (only offered, never added on their own). */
  listDictionarySuggestions: () => invoke<DictionarySuggestion[]>("list_dictionary_suggestions"),
  acceptDictionarySuggestion: (misspelling: string, word: string) =>
    invoke<DictionaryEntry>("accept_dictionary_suggestion", { misspelling, word }),
  dismissDictionarySuggestion: (misspelling: string, word: string) =>
    invoke<void>("dismiss_dictionary_suggestion", { misspelling, word }),
  // snippets
  listSnippets: () => invoke<Snippet[]>("list_snippets"),
  addSnippet: (trigger: string, text: string) => invoke<Snippet>("add_snippet", { trigger, text }),
  updateSnippet: (snippet: Snippet) => invoke<Snippet>("update_snippet", { snippet }),
  deleteSnippet: (id: string) => invoke<void>("delete_snippet", { id }),
  // transforms
  listTransforms: () => invoke<Transform[]>("list_transforms"),
  addTransform: (name: string, prompt: string) => invoke<Transform>("add_transform", { name, prompt }),
  updateTransform: (transform: Transform) => invoke<Transform>("update_transform", { transform }),
  deleteTransform: (id: string) => invoke<void>("delete_transform", { id }),
  applyTransform: (transformId: string, text: string) => invoke<string>("apply_transform", { transformId, text }),
  // scratchpad
  getScratchpad: () => invoke<string>("get_scratchpad"),
  /** `base`: the text the page last got from the backend, so a dictation that arrived meanwhile is kept. Returns what was stored. */
  setScratchpad: (text: string, base?: string) => invoke<string>("set_scratchpad", { text, base: base ?? null }),
  // stats / data
  getStats: () => invoke<Stats>("get_stats"),
  exportData: () => invoke<string>("export_data"), // returns path of the written JSON file
  getDataDir: () => invoke<string>("get_data_dir"),
  openDataDir: () => invoke<void>("open_data_dir"),
  copyToClipboard: (text: string) => invoke<void>("copy_to_clipboard", { text }),
  openUrl: (url: string) => invoke<void>("open_url", { url }),
  // window
  checkForUpdates: () => invoke<UpdateInfo>("check_for_updates"),
  downloadUpdate: (onProgress: (progress: { downloaded: number; total: number | null }) => void) => {
    const channel = new Channel<{ downloaded: number; total: number | null }>();
    channel.onmessage = onProgress;
    return invoke<string>("download_update", { onProgress: channel });
  },
  /** Rejects with DICTATION_RUNNING while a dictation runs (the restart would lose it). */
  installUpdate: () => invoke<void>("install_update"),
  updateDownloadStatus: () => invoke<{ downloading: boolean; version: string | null; progress: { downloaded: number; total: number | null } | null; error: string | null }>("update_download_status"),
  suspendHotkeys: (suspended: boolean) => invoke<void>("suspend_hotkeys", { suspended }),
  minimizeWindow: () => invoke<void>("window_minimize"),
  toggleMaximizeWindow: () => invoke<void>("window_toggle_maximize"),
  closeWindow: () => invoke<void>("window_close"), // destroys the webview, app stays in tray
  /** Focus came back to the window: the backend applies the close hint's rule and counts a showing.
   *  Returns the WebView memory to show in MB, or null. */
  closeHintOffer: (openForMs: number, awayForMs: number, blocked: boolean) =>
    invoke<number | null>("close_hint_offer", { openForMs, awayForMs, blocked }),
  /** "Got it" or "Close now": the close hint never comes back. */
  closeHintEnd: () => invoke<void>("close_hint_end"),
  /** The star line on Home: "Star on GitHub" (starred, never again) or "Not now" (until the next update). */
  starAskAnswer: (starred: boolean) => invoke<void>("star_ask_answer", { starred }),
  // games economy (use src/lib/economy.ts in views: it keeps the shared state and the browser mock)
  economyState: () => invoke<EconomyState>("economy_state"),
  economyMarkRankSeen: (tier: number, division: number | null) => invoke<void>("economy_mark_rank_seen", { tier, division }),
  economyAwardGame: (game: GameId, score: number, newBest: boolean, quit: boolean) =>
    invoke<GameAward>("economy_award_game", { game, score, newBest, quit }),
  economyBuy: (itemId: string) => invoke<EconomyState>("economy_buy", { itemId }),
  economyOpenBox: (boxId: BoxId) => invoke<BoxOpening>("economy_open_box", { boxId }),
  economyEquip: (slot: EquipSlot, itemId: string | null) => invoke<EconomyState>("economy_equip", { slot, itemId }),
};

/** Developer economy commands. Debug builds only: null in a release bundle (and the backend refuses them there). */
export const economyDevApi = import.meta.env.DEV
  ? {
      setUnlimited: (on: boolean) => invoke<EconomyState>("economy_dev_set_unlimited", { on }),
      addCoins: (amount: number) => invoke<EconomyState>("economy_dev_add_coins", { amount }),
      rankUp: () => invoke<RankUpResult>("economy_dev_rank_up"),
      grantKeys: (boxId: BoxId, count: number) => invoke<EconomyState>("economy_dev_grant_keys", { boxId, count }),
      reset: () => invoke<EconomyState>("economy_dev_reset"),
    }
  : null;

// ---------- Events ----------
/** Dictation whose target is Spechy's own window. Payload: InsertText. Mirrors EV_INSERT_TEXT in model.rs. */
export const EV_INSERT_TEXT = "spechy://insert-text";
export interface InsertText { text: string }

export const events = {
  onState: (cb: (s: DictationState) => void): Promise<UnlistenFn> => listen<DictationState>("spechy://state", (e) => cb(e.payload)),
  onMicLevel: (cb: (level: number) => void): Promise<UnlistenFn> => listen<number>("spechy://mic-level", (e) => cb(e.payload)),
  onHistoryAdded: (cb: (h: HistoryEntry) => void): Promise<UnlistenFn> => listen<HistoryEntry>("spechy://history-added", (e) => cb(e.payload)),
  onSettingsChanged: (cb: (s: Settings) => void): Promise<UnlistenFn> => listen<Settings>("spechy://settings-changed", (e) => cb(e.payload)),
  onToast: (cb: (t: Toast) => void): Promise<UnlistenFn> => listen<Toast>("spechy://toast", (e) => cb(e.payload)),
  onNavigate: (cb: (view: string) => void): Promise<UnlistenFn> => listen<string>("spechy://navigate", (e) => cb(e.payload)),
  onScratchpad: (cb: (text: string) => void): Promise<UnlistenFn> => listen<string>("spechy://scratchpad", (e) => cb(e.payload)),
  onFailedChanged: (cb: (list: FailedDictation[]) => void): Promise<UnlistenFn> => listen<FailedDictation[]>("spechy://failed-changed", (e) => cb(e.payload)),
  onInsertText: (cb: (p: InsertText) => void): Promise<UnlistenFn> => listen<InsertText>(EV_INSERT_TEXT, (e) => cb(e.payload)),
  /** A new word suggestion arrived. Mirrors EV_DICTIONARY_SUGGESTIONS in model.rs. */
  onDictionarySuggestions: (cb: (list: DictionarySuggestion[]) => void): Promise<UnlistenFn> =>
    listen<DictionarySuggestion[]>("spechy://dictionary-suggestions", (e) => cb(e.payload)),
  /** Economy changed without the page asking (dictation rewards). Mirrors EV_ECONOMY_CHANGED in economy.rs. */
  onEconomyChanged: (cb: (s: EconomyState) => void): Promise<UnlistenFn> => listen<EconomyState>("spechy://economy-changed", (e) => cb(e.payload)),
};

// ---------- Leaderboard (opt-in; use src/lib/leaderboard.ts in views, it adds the browser mock) ----------
export type LeaderboardCategory = "overall" | "words" | "tower" | "snake" | "comet";
export type ReportKind = "name" | "avatar" | "player";
export interface LeaderboardStatus {
  joined: boolean;
  /** False in a release build until the owner deploys a server (and while the URL setting is invalid). */
  serverConfigured: boolean;
  displayName?: string;
  playerId?: string;
  /** Moderation hid the player or the picture. */
  hidden?: boolean;
  avatarHidden?: boolean;
}
/** One row as the backend returns it. `title` is the server's title id ("night-owl"). */
export interface LeaderboardRowRaw {
  /** null only for your own row while you have no value yet. */
  rank: number | null;
  playerId: string;
  name: string;
  title: string | null;
  /** 0 Bronze .. 6 Champion. */
  tier: number;
  /** 0..2 for I..III (0 at Champion). */
  division: number;
  rp: number;
  score: number;
  hasAvatar: boolean;
  avatarVersion: string | null;
  me: boolean;
}
export interface LeaderboardBoardRaw {
  cat: LeaderboardCategory;
  /** ISO week key, "2026-W47". */
  week: string;
  startsAt: string;
  endsAt: string;
  current: boolean;
  total: number;
  rows: LeaderboardRowRaw[];
  me: LeaderboardRowRaw | null;
}
/** What every leaderboard call rejects with. */
export interface LeaderboardError {
  /** Server code (validation_failed, rate_limited, ...) or local: network, not_configured, not_joined, already_joined, locked, invalid. */
  code: string;
  message: string;
  /** length | characters | profanity | reserved for a rejected name. */
  reason: string | null;
  retryAfter: number | null;
  status: number;
}
/** Fields of `update_me`; titleId null unequips. */
export interface LeaderboardMeFields { name?: string; titleId?: string | null; tier?: number; division?: number; rp?: number }

export const leaderboardApi = {
  status: () => invoke<LeaderboardStatus>("leaderboard_status"),
  join: (displayName: string) => invoke<LeaderboardStatus>("leaderboard_join", { displayName }),
  /** serverDeleted false = server unreachable, the deletion is retried automatically. */
  leave: () => invoke<{ serverDeleted: boolean }>("leaderboard_leave"),
  board: (cat: LeaderboardCategory) => invoke<LeaderboardBoardRaw>("leaderboard_board", { cat }),
  /** Raw picture bytes (ArrayBuffer). */
  avatar: (playerId: string) => invoke<ArrayBuffer>("leaderboard_avatar", { playerId }),
  updateMe: (fields: LeaderboardMeFields) => invoke<void>("leaderboard_update_me", { fields }),
  report: (playerId: string, reason: ReportKind, note?: string) => invoke<void>("leaderboard_report", { playerId, reason, note: note ?? null }),
  /** Sends the pending batch now; true when something is still pending. Normally the backend does this itself. */
  sync: () => invoke<boolean>("leaderboard_sync"),
  avatarSave: (bytes: Uint8Array, mime: string) => invoke<void>("leaderboard_avatar_save", bytes, { headers: { "x-mime": mime } }),
  /** The local picture; an empty buffer when none. */
  myAvatar: () => invoke<ArrayBuffer>("leaderboard_my_avatar"),
  /** Deletes the local picture and, when joined, the server copy. The unlock stays owned. */
  avatarRemove: () => invoke<void>("leaderboard_avatar_remove"),
  /** Monday payout check; null when not joined (no request), already paid or no top three finish. */
  claimPayout: () => invoke<WeeklyPayout | null>("leaderboard_claim_payout"),
};
/** Joined, left, moderated, or a sync finished. Payload: LeaderboardStatus. Mirrors EV_LEADERBOARD_CHANGED in leaderboard.rs. */
export const onLeaderboardChanged = (cb: (s: LeaderboardStatus) => void): Promise<UnlistenFn> =>
  listen<LeaderboardStatus>("spechy://leaderboard-changed", (e) => cb(e.payload));
