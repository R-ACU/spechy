import { env } from "cloudflare:test";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { classify, secondsToUtcMidnight } from "../src/errors";
import { handleRequest, resetState } from "../src/index";

const TOKEN = "test-token";
const NOW = Date.UTC(2031, 0, 1, 18, 0, 0); // 6 h before the UTC reset

/** A fake Workers AI binding: `answer` decides per model, every call is recorded. */
function fakeAi(answer: (model: string, input: Record<string, unknown>) => unknown) {
  const run = vi.fn(async (model: string, input: Record<string, unknown>) => {
    const out = answer(model, input);
    if (out instanceof Error) throw out;
    return out;
  });
  return { run } as unknown as Ai & { run: typeof run };
}

function envWith(ai: Ai, extra: Record<string, unknown> = {}) {
  return { ...env, AI: ai, ...extra } as typeof env;
}

function audioForm(fields: Record<string, string> = {}, bytes = 2000): FormData {
  const form = new FormData();
  form.set("file", new File([new Uint8Array(bytes)], "audio.wav", { type: "audio/wav" }));
  for (const [k, v] of Object.entries(fields)) form.set(k, v);
  return form;
}

async function transcribe(ai: Ai, opts: { form?: FormData; token?: string | null; now?: number; extra?: Record<string, unknown> } = {}) {
  const headers: Record<string, string> = {};
  if (opts.token !== null) headers.Authorization = `Bearer ${opts.token ?? TOKEN}`;
  const req = new Request("https://stt.test/v1/audio/transcriptions", { method: "POST", headers, body: opts.form ?? audioForm() });
  return handleRequest(req, envWith(ai, opts.extra), opts.now ?? NOW);
}

async function chat(ai: Ai, body: unknown, now = NOW) {
  const req = new Request("https://stt.test/v1/chat/completions", {
    method: "POST",
    headers: { Authorization: `Bearer ${TOKEN}`, "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });
  return handleRequest(req, envWith(ai), now);
}

const whisperOk = () => fakeAi(() => ({ text: " Hallo Welt. ", transcription_info: { language: "de", duration: 1.2 }, segments: [{ start: 0, end: 1.2, text: "Hallo Welt.", no_speech_prob: 0.01 }] }));

beforeEach(() => {
  resetState();
  vi.spyOn(console, "error").mockImplementation(() => {});
});

describe("auth", () => {
  it("rejects a missing or wrong token without calling Workers AI", async () => {
    const ai = whisperOk();
    expect((await transcribe(ai, { token: null })).status).toBe(401);
    expect((await transcribe(ai, { token: "nope" })).status).toBe(401);
    expect(ai.run).not.toHaveBeenCalled();
  });

  it("answers 503 when the secret is not set", async () => {
    const res = await transcribe(whisperOk(), { extra: { STT_TOKEN: "" } });
    expect(res.status).toBe(503);
  });

  it("serves health without a token", async () => {
    const res = await handleRequest(new Request("https://stt.test/v1/health"), envWith(whisperOk()), NOW);
    expect(res.status).toBe(200);
  });

  it("lists whisper and chat models", async () => {
    const res = await handleRequest(new Request("https://stt.test/v1/models", { headers: { Authorization: `Bearer ${TOKEN}` } }), envWith(whisperOk()), NOW);
    const body = (await res.json()) as { data: { id: string }[] };
    expect(body.data.map((m) => m.id)).toContain("@cf/openai/whisper-large-v3-turbo");
    expect(body.data.map((m) => m.id)).toContain("@cf/mistralai/mistral-small-3.1-24b-instruct");
  });
});

describe("transcriptions", () => {
  it("passes language and prompt through and answers like OpenAI", async () => {
    const ai = whisperOk();
    const res = await transcribe(ai, { form: audioForm({ model: "whisper-large-v3-turbo", language: "DE", prompt: "Hallo, heute geht es um Spechy.", response_format: "json" }) });
    expect(res.status).toBe(200);
    expect(await res.json()).toEqual({ text: "Hallo Welt." });
    const [model, input] = ai.run.mock.calls[0];
    expect(model).toBe("@cf/openai/whisper-large-v3-turbo");
    expect(input.language).toBe("de");
    expect(input.initial_prompt).toBe("Hallo, heute geht es um Spechy.");
    expect(typeof input.audio).toBe("string"); // base64
  });

  it("maps the Groq retry model onto turbo and refuses unknown models", async () => {
    const ai = whisperOk();
    await transcribe(ai, { form: audioForm({ model: "whisper-large-v3" }) });
    expect(ai.run.mock.calls[0][0]).toBe("@cf/openai/whisper-large-v3-turbo");
    expect((await transcribe(ai, { form: audioForm({ model: "@cf/meta/llama-3.1-8b-instruct-fp8-fast" }) })).status).toBe(400);
  });

  it("supports text and verbose_json", async () => {
    const text = await transcribe(whisperOk(), { form: audioForm({ response_format: "text" }) });
    expect(await text.text()).toBe("Hallo Welt.");
    const verbose = (await (await transcribe(whisperOk(), { form: audioForm({ response_format: "verbose_json" }) })).json()) as Record<string, unknown>;
    expect(verbose.language).toBe("de");
    expect((verbose.segments as unknown[]).length).toBe(1);
  });

  it("refuses audio above the size limit before calling Workers AI", async () => {
    const ai = whisperOk();
    const res = await transcribe(ai, { form: audioForm({}, 150_000) }); // limit 100000 in vitest.config.ts
    expect(res.status).toBe(413);
    expect(ai.run).not.toHaveBeenCalled();
  });

  it("refuses a missing file and a non-multipart body", async () => {
    const form = new FormData();
    form.set("model", "whisper-1");
    expect((await transcribe(whisperOk(), { form })).status).toBe(400);
    const res = await handleRequest(
      new Request("https://stt.test/v1/audio/transcriptions", { method: "POST", headers: { Authorization: `Bearer ${TOKEN}`, "Content-Type": "application/json" }, body: "{}" }),
      envWith(whisperOk()),
      NOW,
    );
    expect(res.status).toBe(415);
  });
});

describe("quota and limits", () => {
  it("answers 429 with Retry-After until 00:00 UTC once the daily allocation is used up", async () => {
    const ai = fakeAi(() => new Error("4006: you have used up your daily free allocation of 10,000 neurons, please upgrade"));
    const res = await transcribe(ai);
    expect(res.status).toBe(429);
    expect(res.headers.get("Retry-After")).toBe(String(6 * 3600));
    expect(res.headers.get("x-ratelimit-remaining-requests")).toBe("0");
    const body = (await res.json()) as { error: { code: string } };
    expect(body.error.code).toBe("daily_quota");

    // Later requests of the same isolate do not even ask Workers AI, chat included.
    const later = await transcribe(ai, { now: NOW + 60_000 });
    expect(later.status).toBe(429);
    expect(Number(later.headers.get("Retry-After"))).toBe(6 * 3600 - 60);
    const chatLater = await chat(ai, { messages: [{ role: "user", content: "hi" }] }, NOW + 60_000);
    expect(chatLater.status).toBe(429);
    expect(ai.run).toHaveBeenCalledTimes(1);

    // After the reset Workers AI is asked again.
    await transcribe(ai, { now: NOW + 6 * 3600 * 1000 + 1000 });
    expect(ai.run).toHaveBeenCalledTimes(2);
  });

  it("maps rate limits, capacity and other failures", async () => {
    const rate = await transcribe(fakeAi(() => new Error("3036: Rate limited")));
    expect(rate.status).toBe(429);
    expect(rate.headers.get("Retry-After")).toBe("10");
    const capacity = await transcribe(fakeAi(() => new Error("3040: Capacity temporarily exceeded")));
    expect(capacity.status).toBe(503);
    const other = await transcribe(fakeAi(() => new Error("something broke")));
    expect(other.status).toBe(502);
    const body = (await other.json()) as { error: { message: string } };
    expect(body.error.message).not.toContain("something broke");
  });

  it("classifies by code and message and counts down to midnight", () => {
    expect(classify(new Error("AiError: 4006: daily free allocation"), NOW).kind).toBe("quota");
    expect(classify(new Error("5035: requires the Workers Paid plan"), NOW).kind).toBe("model");
    expect(secondsToUtcMidnight(Date.UTC(2031, 0, 1, 23, 59, 59))).toBe(1);
  });
});

describe("chat completions", () => {
  it("runs the default model and answers in OpenAI shape", async () => {
    const ai = fakeAi(() => ({ response: "Hallo, Welt.", usage: { prompt_tokens: 10, completion_tokens: 3 } }));
    const res = await chat(ai, { model: "", temperature: 0, messages: [{ role: "system", content: "Fix it." }, { role: "user", content: "hallo welt" }] });
    expect(res.status).toBe(200);
    const body = (await res.json()) as { model: string; choices: { message: { content: string } }[] };
    expect(body.choices[0].message.content).toBe("Hallo, Welt.");
    expect(body.model).toBe("@cf/mistralai/mistral-small-3.1-24b-instruct");
    expect(ai.run.mock.calls[0][1].temperature).toBe(0);
  });

  it("reads the choices shape and drops a think block", async () => {
    const ai = fakeAi(() => ({ choices: [{ message: { content: "<think>hmm</think>\nDone." } }] }));
    const res = await chat(ai, { model: "@cf/openai/gpt-oss-20b", reasoning_effort: "low", messages: [{ role: "user", content: "x" }] });
    const body = (await res.json()) as { choices: { message: { content: string } }[] };
    expect(body.choices[0].message.content).toBe("Done.");
    expect(ai.run.mock.calls[0][1].reasoning).toEqual({ effort: "low" });
  });

  it("refuses unknown models and malformed messages", async () => {
    const ai = fakeAi(() => ({ response: "x" }));
    expect((await chat(ai, { model: "@cf/zai-org/glm-5.2", messages: [{ role: "user", content: "x" }] })).status).toBe(400);
    expect((await chat(ai, { messages: [{ role: "user", content: [{ type: "image" }] }] })).status).toBe(400);
    expect((await chat(ai, { messages: [] })).status).toBe(400);
    expect(ai.run).not.toHaveBeenCalled();
  });
});
