// Browser dev fallback used by the shell views (Home, Dictionary, Snippets, Help).
// The Tauri `invoke` bridge does not exist in a plain browser, so every backend call
// goes through `safe()` and the view renders an empty state instead of crashing.
// TESTCODE (2026-09-13): `?mock=1` additionally feeds sample data for visual checks.
import type { DictionaryEntry, FailedDictation, HardwareProfile, HistoryEntry, HistoryPage, LocalModelFit, LocalServerStatus, MicDevice, ModelInfo, ModelSource, Settings, Snippet, Stats } from "./ipc";

export const MOCK = import.meta.env.DEV && typeof location !== "undefined" && new URLSearchParams(location.search).get("mock") === "1";
/** TESTCODE (2026-09-13): `?mock=1&onboarding=1` starts the shell in the first run flow. */
export const ONBOARDING_MOCK = import.meta.env.DEV && typeof location !== "undefined" && new URLSearchParams(location.search).get("onboarding") === "1";

/** Run a backend call, fall back to a default value when the bridge is missing or fails. */
export async function safe<T>(call: () => Promise<T>, fallback: T): Promise<T> {
  try {
    return await call();
  } catch {
    return fallback;
  }
}

export const defaultSettings: Settings = {
  userName: "",
  appLanguage: "en",
  theme: "ascii",
  sidebarHidden: [],
  dictationLanguages: ["en", "de"],
  primaryLanguage: "en",
  microphone: "",
  hotkeys: { pushToTalk: "Ctrl+Win", handsFree: "Ctrl+Win+Space", command: "Ctrl+Alt", prompt: "Ctrl+Win+Alt", pasteLast: "Shift+Alt+Z", scratchpad: "Ctrl+Win+X" },
  launchAtLogin: false,
  showPillAlways: false,
  pillScale: 70,
  pillStyle: "halftone",
  pillOffset: null,
  dictationReminder: true,
  sounds: true,
  muteWhileDictating: false,
  liveTranscript: false,
  returnToStartWindow: true,
  returnNoticeShown: false,
  useScreenContext: true,
  suggestWords: true,
  clipboardHintCount: 0,
  closeHint: { shown: 0, lastShownMs: 0, ended: false },
  lastRunVersion: null,
  starAsk: { pending: null, asked: 0, ended: false },
  vibeCoding: false,
  vibeCodingApps: [],
  providers: {
    groqApiKey: "",
    openrouterApiKey: "",
    sttProvider: "auto",
    groqModel: "whisper-large-v3-turbo",
    openrouterSttModel: "",
    polishModel: "",
    polishEnabled: true,
    polishProvider: "openrouter",
    groqPolishModel: "qwen/qwen3.8-27b",
    customSttBaseUrl: "",
    customSttApi: "openai",
    customSttApiKey: "",
    customSttModel: "",
    customPolishBaseUrl: "",
    customPolishApiKey: "",
    customPolishModel: "",
    sttFallbacks: [],
    polishFallbacks: [],
    cloudflareBaseUrl: "",
    cloudflareApiKey: "",
    cloudflareSttModel: "@cf/openai/whisper-large-v3-turbo",
    cloudflarePolishModel: "@cf/mistralai/mistral-small-3.1-24b-instruct",
    localSttModel: "",
    localSttPort: 8178,
    localIdleMinutes: 2,
    polishMinWords: 0,
  },
  style: { defaultTone: "neutral", appRules: [], customRules: "", keepFillers: false },
  scratchpadPinned: false,
  onboarded: !ONBOARDING_MOCK,
  clipboardPhrase: "paste clipboard",
  leaderboardUrl: "",
};

const DAY = 86_400_000;
const now = Date.now();
const at = (hours: number, days = 0) => {
  const d = new Date(now - days * DAY);
  d.setHours(hours, Math.floor((hours * 37) % 60), 0, 0);
  return d.getTime();
};

const texts = [
  "Please send the meeting notes tomorrow.",
  "The new version is ready for testing.",
  "Thanks for your feedback. I will make those changes.",
  "The project builds successfully on Windows.",
  "Let's review the plan at our next meeting.",
  "Could you summarize the discussion?",
  "Please run the tests before publishing.",
];

export const mockHistory: HistoryEntry[] = texts.map((text, i) => ({
  id: "m" + i,
  createdAt: i < 5 ? at(23 - i * 2) : at(18 - i, 1),
  text,
  rawText: text.replace(/,/g, "").toLowerCase(),
  appName: i % 2 ? "code.exe" : "chrome.exe",
  appTitle: i % 2 ? "Visual Studio Code" : "Chrome",
  durationMs: 4200 + i * 900,
  latencyMs: 780 + i * 40,
  wordCount: text.split(/\s+/).length,
  flagged: i === 2,
  mode: "push-to-talk" as const,
}));

export const mockHistoryPage: HistoryPage = { entries: mockHistory, total: mockHistory.length };

export const mockFailed: FailedDictation[] = [
  { id: "f1", createdAt: Date.now() - 4 * 60_000, mode: "hands-free", appName: "slack.exe", appTitle: "Slack", durationMs: 94_000, error: "Groq: the request timed out" },
  { id: "f2", createdAt: Date.now() - 50 * 60_000, mode: "push-to-talk", appName: "code.exe", appTitle: "", durationMs: 8_000, error: "Could not reach the transcription service. Check your internet connection." },
];

export const mockStats: Stats = {
  totalWords: 172_400,
  totalDictations: 1843,
  wpm: 121,
  streakDays: 7,
  longestStreak: 19,
  fixes: 412,
  dictionaryFixes: 74,
  wordsThisMonth: 22_100,
  wordsPrevMonth: 18_400,
  perDay: [],
  perApp: [],
  topWords: [],
  appsUsed: 9,
};

export const mockDictionary: DictionaryEntry[] = [
  { id: "d0", word: "Spechy", misspelling: "", autoLearned: true, starred: true, createdAt: now, uses: 42 },
  { id: "d1", word: "ChatGPT", misspelling: "", autoLearned: true, starred: false, createdAt: now - DAY, uses: 31 },
  { id: "d2", word: "TypeScript", misspelling: "", autoLearned: true, starred: false, createdAt: now - 2 * DAY, uses: 12 },
  { id: "d3", word: "codex", misspelling: "", autoLearned: true, starred: false, createdAt: now - 3 * DAY, uses: 9 },
  { id: "d4", word: "alex@example.com", misspelling: "", autoLearned: false, starred: false, createdAt: now - 4 * DAY, uses: 4 },
  { id: "d5", word: "Acme", misspelling: "Ack me", autoLearned: false, starred: true, createdAt: now - 5 * DAY, uses: 18 },
  { id: "d6", word: "GitHub", misspelling: "", autoLearned: true, starred: false, createdAt: now - 6 * DAY, uses: 7 },
  { id: "d7", word: "claude", misspelling: "", autoLearned: false, starred: false, createdAt: now - 7 * DAY, uses: 55 },
  { id: "d8", word: "Vercel", misspelling: "", autoLearned: true, starred: false, createdAt: now - 8 * DAY, uses: 6 },
];

export const mockSnippets: Snippet[] = [
  { id: "s0", trigger: "my email address", text: "alex@example.com", createdAt: now, uses: 11 },
  { id: "s1", trigger: "organize thoughts prompt", text: "Organize these unstructured thoughts into a clear, polished version without losing any detail, keep my voice and do not invent anything.", createdAt: now - DAY, uses: 5 },
  { id: "s2", trigger: "my signature", text: "Best regards, Alex", createdAt: now - 2 * DAY, uses: 3 },
];

/** TESTCODE (2026-09-13): model lists so the picker renders in a plain browser. */
const mockModelLists: Record<ModelSource, ModelInfo[]> = {
  openrouter: [
    { id: "anthropic/claude-haiku-4.5", name: "Anthropic: Claude Haiku 4.5", audio: false, free: false },
    { id: "google/gemini-2.0-flash-001", name: "Google: Gemini 2.0 Flash", audio: true, free: false },
    { id: "google/gemini-2.5-flash", name: "Google: Gemini 2.5 Flash", audio: true, free: false },
    { id: "google/gemini-2.5-flash-lite", name: "Google: Gemini 2.5 Flash Lite", audio: true, free: false },
    { id: "meta-llama/llama-3.3-70b-instruct:free", name: "Meta: Llama 3.3 70B Instruct (free)", audio: false, free: true },
    { id: "openai/gpt-4.1-mini", name: "OpenAI: GPT-4.1 mini", audio: false, free: false },
    { id: "qwen/qwen3-30b-a3b:free", name: "Qwen: Qwen3 30B A3B (free)", audio: false, free: true },
  ],
  groq: [
    { id: "openai/gpt-oss-120b", name: "openai/gpt-oss-120b", audio: false, free: false },
    { id: "openai/gpt-oss-20b", name: "openai/gpt-oss-20b", audio: false, free: false },
    { id: "qwen/qwen3.8-27b", name: "qwen/qwen3.8-27b", audio: false, free: false },
    { id: "whisper-large-v3", name: "whisper-large-v3", audio: true, free: false },
    { id: "whisper-large-v3-turbo", name: "whisper-large-v3-turbo", audio: true, free: false },
  ],
  custom_stt: [
    { id: "Systran/faster-whisper-large-v3", name: "Systran/faster-whisper-large-v3", audio: false, free: false },
    { id: "ggml-large-v3-turbo", name: "ggml-large-v3-turbo", audio: false, free: false },
  ],
  custom_polish: [
    { id: "llama3.2:3b", name: "llama3.2:3b", audio: false, free: false },
    { id: "qwen2.5:7b-instruct", name: "qwen2.5:7b-instruct", audio: false, free: false },
  ],
  cloudflare_stt: [
    { id: "@cf/openai/whisper", name: "Whisper", audio: true, free: true },
    { id: "@cf/openai/whisper-large-v3-turbo", name: "Whisper Large v3 Turbo", audio: true, free: true },
    { id: "@cf/openai/whisper-tiny-en", name: "Whisper Tiny (English)", audio: true, free: true },
  ],
  cloudflare_polish: [
    { id: "@cf/google/gemma-3-12b-it", name: "Gemma 3 12B", audio: false, free: true },
    { id: "@cf/meta/llama-3.1-8b-instruct-fp8-fast", name: "Llama 3.1 8B Instruct (fast)", audio: false, free: true },
    { id: "@cf/meta/llama-3.3-70b-instruct-fp8-fast", name: "Llama 3.3 70B Instruct (fast)", audio: false, free: true },
    { id: "@cf/mistralai/mistral-small-3.1-24b-instruct", name: "Mistral Small 3.1 24B", audio: false, free: true },
  ],
};

/** Sample catalogue for `?mock=1`; outside mock mode the picker shows the real error. */
export function mockModels(provider: ModelSource): ModelInfo[] {
  return mockModelLists[provider] ?? [];
}

export const mockMicrophones: MicDevice[] = [
  { name: "Microphone Array (Realtek(R) Audio)", isDefault: true },
  { name: "Headset (WH-1000XM4 Hands-Free)", isDefault: false },
  { name: "Webcam C920 (USB Audio)", isDefault: false },
];

/** TESTCODE (2026-09-13): hardware and local model library for the browser preview. */
export const mockHardware: HardwareProfile = {
  totalRamMb: 32_768,
  availableRamMb: 18_400,
  cpuCores: 16,
  cpuName: "AMD Ryzen 9 5950X 16-Core Processor",
  gpuName: "NVIDIA GeForce RTX 4070",
  vramMb: 12_288,
  gpuVendor: "nvidia",
  gpus: [{ name: "NVIDIA GeForce RTX 4070", vramMb: 12_288, vendor: "nvidia" }],
  modelsDir: "C:\\Users\\alex\\AppData\\Roaming\\com.remo.spechy\\models",
};

export const mockLocalServer: LocalServerStatus = {
  installed: true,
  installedFlavors: ["cuda", "cpu"],
  preferredFlavor: "cuda",
  running: true,
  flavor: "cuda",
  port: 8178,
  modelId: "ggml-large-v3-turbo",
  modelPath: "C:\\Users\\alex\\AppData\\Roaming\\com.remo.spechy\\models\\ggml-large-v3-turbo.bin",
  build: "b5130",
  logTail: ["whisper_backend_init_gpu: device 0: CUDA0 (type: 1)", "whisper server listening at http://127.0.0.1:8178"],
};

const localModel = (
  id: string,
  name: string,
  params: string,
  sizeBytes: number,
  ramMb: number,
  vramMb: number,
  quality: number,
  speed: number,
  german: number,
  note: string,
): LocalModelFit["model"] => ({
  id,
  name,
  backend: "whisper_cpp",
  family: id.includes("large") ? "Whisper Large v3" : "Whisper",
  params,
  sizeBytes,
  // Browser-only placeholder; the real checksums live in src-tauri/src/local_models.rs.
  sha256: "0".repeat(64),
  ramMb,
  vramMb,
  quality,
  speed,
  german,
  languages: "99 languages",
  englishOnly: false,
  license: "MIT (OpenAI Whisper)",
  note,
  file: `${id}.bin`,
  url: `https://huggingface.co/ggerganov/whisper.cpp/resolve/main/${id}.bin`,
});

export const mockLocalModels: LocalModelFit[] = [
  { model: localModel("ggml-large-v3-turbo", "Whisper Large v3 Turbo", "809M", 1_624_555_275, 2600, 2100, 4, 4, 4, "Best speed-to-accuracy ratio. Very good German and runs comfortably on an 8 GB GPU."), fit: "great", score: 178, recommended: true, installed: true, installedPath: "C:\\Users\\alex\\AppData\\Roaming\\com.remo.spechy\\models\\ggml-large-v3-turbo.bin", reason: "Runs on your NVIDIA GeForce RTX 4070" },
  { model: localModel("ggml-large-v3", "Whisper Large v3", "1550M", 3_095_033_483, 4200, 3500, 5, 2, 5, "Highest accuracy, especially for German and mixed German/English speech. Wants a strong GPU."), fit: "great", score: 172, recommended: false, installed: false, installedPath: null, reason: "Runs on your NVIDIA GeForce RTX 4070" },
  { model: localModel("ggml-medium", "Whisper Medium", "769M", 1_533_763_059, 2400, 2000, 4, 2, 4, "Noticeably better German and punctuation. Slow on a CPU, comfortable on a GPU."), fit: "great", score: 150, recommended: false, installed: false, installedPath: null, reason: "Runs on your NVIDIA GeForce RTX 4070" },
  { model: localModel("ggml-small", "Whisper Small", "244M", 487_601_967, 1200, 900, 3, 4, 3, "Good all-rounder for notebooks without a dedicated GPU. Usable German accuracy."), fit: "great", score: 140, recommended: false, installed: false, installedPath: null, reason: "Runs on your NVIDIA GeForce RTX 4070" },
  { model: localModel("ggml-base", "Whisper Base", "74M", 147_951_465, 700, 500, 2, 5, 2, "A small step up from Tiny. Understands simple German, but still misses words."), fit: "great", score: 128, recommended: false, installed: false, installedPath: null, reason: "Runs on your NVIDIA GeForce RTX 4070" },
  { model: localModel("ggml-tiny", "Whisper Tiny", "39M", 77_691_713, 500, 400, 1, 5, 1, "Fastest option and the smallest download. Fine for short English notes, rough on German."), fit: "great", score: 118, recommended: false, installed: false, installedPath: null, reason: "Runs on your NVIDIA GeForce RTX 4070" },
];
