// What the two routes accept. Only models of the Workers AI free plan, priced in neurons
// (10,000 free per day). Prices from developers.cloudflare.com/workers-ai/platform/pricing.

export const WHISPER_TURBO = "@cf/openai/whisper-large-v3-turbo";

/** Whisper models. OpenAI and Groq style names map onto the Cloudflare ids. */
export const WHISPER_MODELS: Record<string, string> = {
  [WHISPER_TURBO]: WHISPER_TURBO,
  "whisper-large-v3-turbo": WHISPER_TURBO,
  // Cloudflare has no full large-v3; Spechy's wrong-language retry asks for it, turbo answers.
  "whisper-large-v3": WHISPER_TURBO,
  "whisper-1": WHISPER_TURBO,
  "@cf/openai/whisper": "@cf/openai/whisper",
};

/** Chat models for the cleanup step, the default first. Reasoning-only models (Gemma 4, GLM 4.7)
 * took 8 to 40 s per cleanup and Qwen3 30B failed with 5028, so they are not offered. */
export const CHAT_MODELS: { id: string; name: string }[] = [
  // Measured with Spechy's cleanup prompt: 0.5 to 0.9 s, about 11 neurons per cleanup, keeps words.
  { id: "@cf/mistralai/mistral-small-3.1-24b-instruct", name: "Mistral Small 3.1 24B" },
  // About 2 neurons per cleanup and fast, but swaps words it does not know ("Worker" became "Roboter").
  { id: "@cf/meta/llama-3.1-8b-instruct-fp8-fast", name: "Llama 3.1 8B (fast)" },
  // Reasoning model: 1.2 to 1.5 s, about 10 neurons, once looped until max_tokens and answered nothing.
  { id: "@cf/openai/gpt-oss-20b", name: "gpt-oss 20B" },
];

export const DEFAULT_CHAT_MODEL = CHAT_MODELS[0].id;

export function whisperModel(requested: string | null): string | null {
  const id = (requested ?? "").trim();
  if (!id) return WHISPER_TURBO;
  return WHISPER_MODELS[id] ?? null;
}

export function chatModel(requested: unknown, fallback: string | undefined): string | null {
  const id = typeof requested === "string" ? requested.trim() : "";
  if (!id) {
    const configured = (fallback ?? "").trim();
    return CHAT_MODELS.some((m) => m.id === configured) ? configured : DEFAULT_CHAT_MODEL;
  }
  return CHAT_MODELS.some((m) => m.id === id) ? id : null;
}

export function modelList() {
  const ids = [WHISPER_TURBO, "@cf/openai/whisper"];
  return {
    object: "list",
    data: [
      ...ids.map((id) => ({ id, name: id === WHISPER_TURBO ? "Whisper Large v3 Turbo" : "Whisper", object: "model", owned_by: "cloudflare" })),
      ...CHAT_MODELS.map((m) => ({ id: m.id, name: m.name, object: "model", owned_by: "cloudflare" })),
    ],
  };
}
