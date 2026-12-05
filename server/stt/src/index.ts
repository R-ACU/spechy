import type { Env } from "./env";
import { classify, logCode, type AiFailure } from "./errors";
import { chatModel, modelList, whisperModel } from "./models";

export type { Env };

// OpenAI-compatible routes in front of Workers AI. Errors use OpenAI's shape
// { "error": { "message", "type", "code" } } so any OpenAI client shows the message.
// Nothing is stored and nothing is logged except status classes and numeric error codes.

const DEFAULT_MAX_AUDIO_BYTES = 8_000_000;
const MAX_CHAT_BYTES = 200_000;
const MAX_PROMPT_CHARS = 1000;
const MAX_CHAT_TOKENS = 2048;

const BASE_HEADERS = { "Cache-Control": "no-store", "X-Content-Type-Options": "nosniff" };

/** Set when Workers AI said the free allocation of the day is used up. Per isolate, RAM only. */
let quotaExhaustedUntil = 0;

/** Test hook: forget the remembered quota state. */
export function resetState() {
  quotaExhaustedUntil = 0;
}

function json(data: unknown, status = 200, headers: Record<string, string> = {}): Response {
  return new Response(JSON.stringify(data), {
    status,
    headers: { "Content-Type": "application/json; charset=utf-8", ...BASE_HEADERS, ...headers },
  });
}

function fail(status: number, code: string, message: string, headers: Record<string, string> = {}): Response {
  return json({ error: { message, type: code, code } }, status, headers);
}

function retryHeaders(seconds: number): Record<string, string> {
  return { "Retry-After": String(seconds), "x-ratelimit-reset-requests": `${seconds}s`, "x-ratelimit-remaining-requests": "0" };
}

function quotaResponse(now: number): Response {
  const seconds = Math.max(1, Math.ceil((quotaExhaustedUntil - now) / 1000));
  return fail(429, "daily_quota", "Cloudflare Workers AI: the free daily allocation is used up, it resets at 00:00 UTC", retryHeaders(seconds));
}

function failure(f: AiFailure, now: number): Response {
  switch (f.kind) {
    case "quota":
      quotaExhaustedUntil = now + f.retryAfter * 1000;
      return quotaResponse(now);
    case "rate":
      return fail(429, "rate_limited", "Cloudflare Workers AI: rate limited, try again shortly", retryHeaders(f.retryAfter));
    case "capacity":
      return fail(503, "capacity", "Cloudflare Workers AI: out of capacity, try again shortly", { "Retry-After": String(f.retryAfter) });
    case "model":
      return fail(400, "model_unavailable", "This model is not available on this account");
    case "input":
      return fail(400, "bad_audio", "Workers AI could not read the input");
    default:
      return fail(502, "upstream", "Cloudflare Workers AI failed, try again");
  }
}

/** Constant-time check of the bearer token. */
async function authorized(request: Request, env: Env): Promise<boolean> {
  const expected = env.STT_TOKEN ?? "";
  const header = request.headers.get("Authorization") ?? "";
  const given = header.startsWith("Bearer ") ? header.slice(7).trim() : "";
  if (!expected || !given) return false;
  const enc = new TextEncoder();
  const [a, b] = await Promise.all([
    crypto.subtle.digest("SHA-256", enc.encode(given)),
    crypto.subtle.digest("SHA-256", enc.encode(expected)),
  ]);
  return crypto.subtle.timingSafeEqual(a, b);
}

function base64(bytes: Uint8Array): string {
  let binary = "";
  const chunk = 0x8000;
  for (let i = 0; i < bytes.length; i += chunk) {
    binary += String.fromCharCode(...bytes.subarray(i, i + chunk));
  }
  return btoa(binary);
}

function maxAudioBytes(env: Env): number {
  const n = Number(env.MAX_AUDIO_BYTES);
  return Number.isFinite(n) && n > 0 ? n : DEFAULT_MAX_AUDIO_BYTES;
}

interface WhisperOutput {
  text?: string;
  vtt?: string;
  transcription_info?: { language?: string; duration?: number };
  segments?: { start: number; end: number; text: string; no_speech_prob?: number }[];
  usage?: Record<string, unknown>;
}

async function transcriptions(request: Request, env: Env, now: number): Promise<Response> {
  const limit = maxAudioBytes(env);
  const declared = Number(request.headers.get("Content-Length") ?? "0");
  if (declared > limit + 64_000) return fail(413, "too_large", `Audio above ${limit} bytes`);
  if (!(request.headers.get("Content-Type") ?? "").toLowerCase().startsWith("multipart/form-data")) {
    return fail(415, "unsupported_media", "Send multipart/form-data with a file field");
  }
  let form: FormData;
  try {
    form = await request.formData();
  } catch {
    return fail(400, "bad_request", "Could not read the form data");
  }
  const file = form.get("file");
  if (!file || typeof file === "string") return fail(400, "bad_request", "The file field is missing");
  if (file.size > limit) return fail(413, "too_large", `Audio above ${limit} bytes`);
  if (file.size === 0) return fail(400, "bad_request", "The file is empty");

  const model = whisperModel(form.get("model") as string | null);
  if (!model) return fail(400, "model_not_found", "Unknown transcription model");
  const format = String(form.get("response_format") ?? "json").trim() || "json";
  if (!["json", "text", "verbose_json", "vtt"].includes(format)) {
    return fail(400, "bad_request", "response_format must be json, text, verbose_json or vtt");
  }
  const input: Record<string, unknown> = { audio: base64(new Uint8Array(await file.arrayBuffer())) };
  const language = String(form.get("language") ?? "").trim().toLowerCase();
  if (/^[a-z]{2,3}$/.test(language)) input.language = language;
  const prompt = String(form.get("prompt") ?? "").trim();
  if (prompt) input.initial_prompt = prompt.slice(0, MAX_PROMPT_CHARS);

  if (quotaExhaustedUntil > now) return quotaResponse(now);
  let out: WhisperOutput;
  try {
    out = (await env.AI.run(model as Parameters<Ai["run"]>[0], input as never)) as WhisperOutput;
  } catch (error) {
    console.error("whisper failed", logCode(error));
    return failure(classify(error, now), now);
  }
  const text = (out.text ?? "").trim();
  if (format === "text") return new Response(text, { headers: { "Content-Type": "text/plain; charset=utf-8", ...BASE_HEADERS } });
  if (format === "vtt") return new Response(out.vtt ?? "", { headers: { "Content-Type": "text/vtt; charset=utf-8", ...BASE_HEADERS } });
  if (format === "verbose_json") {
    return json({
      task: "transcribe",
      language: out.transcription_info?.language ?? language,
      duration: out.transcription_info?.duration ?? 0,
      text,
      segments: (out.segments ?? []).map((s, id) => ({ id, start: s.start, end: s.end, text: s.text, no_speech_prob: s.no_speech_prob ?? 0 })),
      ...(out.usage ? { usage: out.usage } : {}),
    });
  }
  return json(out.usage ? { text, usage: out.usage } : { text });
}

interface ChatMessage {
  role: string;
  content: string;
}

interface ChatOutput {
  response?: string;
  choices?: { message?: { content?: string | null } }[];
  usage?: { prompt_tokens?: number; completion_tokens?: number; total_tokens?: number };
}

/** Drop a `<think>...</think>` block a reasoning model may put in front of its answer. */
function stripThinking(text: string): string {
  return text.replace(/^\s*<think>[\s\S]*?<\/think>\s*/, "");
}

async function chatCompletions(request: Request, env: Env, now: number): Promise<Response> {
  const declared = Number(request.headers.get("Content-Length") ?? "0");
  if (declared > MAX_CHAT_BYTES) return fail(413, "too_large", "Request too large");
  let body: Record<string, unknown>;
  try {
    const raw = await request.text();
    if (raw.length > MAX_CHAT_BYTES) return fail(413, "too_large", "Request too large");
    body = JSON.parse(raw);
  } catch {
    return fail(400, "bad_request", "Send a JSON body");
  }
  const messages = body.messages;
  if (
    !Array.isArray(messages) ||
    messages.length === 0 ||
    !messages.every((m: ChatMessage) => m && typeof m.role === "string" && typeof m.content === "string" && ["system", "user", "assistant"].includes(m.role))
  ) {
    return fail(400, "bad_request", "messages must be a list of {role, content} with text content");
  }
  const model = chatModel(body.model, env.CHAT_MODEL);
  if (!model) return fail(400, "model_not_found", "Unknown chat model, see GET /v1/models");
  const input: Record<string, unknown> = {
    messages: (messages as ChatMessage[]).map((m) => ({ role: m.role, content: m.content })),
    max_tokens: Math.min(Number(body.max_tokens) || MAX_CHAT_TOKENS, MAX_CHAT_TOKENS),
  };
  if (typeof body.temperature === "number") input.temperature = body.temperature;
  if (typeof body.reasoning_effort === "string" && model.includes("gpt-oss")) input.reasoning = { effort: body.reasoning_effort };

  if (quotaExhaustedUntil > now) return quotaResponse(now);
  let out: ChatOutput;
  try {
    out = (await env.AI.run(model as Parameters<Ai["run"]>[0], input as never)) as ChatOutput;
  } catch (error) {
    console.error("chat failed", logCode(error));
    return failure(classify(error, now), now);
  }
  const content = stripThinking(out.choices?.[0]?.message?.content ?? out.response ?? "").trim();
  return json({
    id: `chatcmpl-${crypto.randomUUID()}`,
    object: "chat.completion",
    created: Math.floor(now / 1000),
    model,
    choices: [{ index: 0, message: { role: "assistant", content }, finish_reason: "stop" }],
    usage: out.usage ?? {},
  });
}

export async function handleRequest(request: Request, env: Env, now = Date.now()): Promise<Response> {
  const url = new URL(request.url);
  const path = url.pathname.replace(/\/+$/, "");
  if (path === "/v1/health" || path === "/health") return json({ ok: true });
  const known = ["/v1/audio/transcriptions", "/v1/chat/completions", "/v1/models"];
  if (!known.includes(path)) return fail(404, "not_found", "Not found");
  if (!env.STT_TOKEN) return fail(503, "unconfigured", "The STT_TOKEN secret is not set");
  if (!(await authorized(request, env))) return fail(401, "unauthorized", "Invalid or missing bearer token");

  if (path === "/v1/models") {
    return request.method === "GET" ? json(modelList()) : fail(405, "method_not_allowed", "Use GET");
  }
  if (request.method !== "POST") return fail(405, "method_not_allowed", "Use POST");
  return path === "/v1/audio/transcriptions" ? transcriptions(request, env, now) : chatCompletions(request, env, now);
}

export default {
  async fetch(request: Request, env: Env): Promise<Response> {
    try {
      return await handleRequest(request, env);
    } catch (error) {
      console.error("unhandled", logCode(error));
      return fail(500, "internal", "Internal error");
    }
  },
} satisfies ExportedHandler<Env>;
