// Provider chain helpers behind Settings > Providers and the Style readiness hint. Run: npm test.
import { test } from "node:test";
import assert from "node:assert/strict";
import { defaultSettings } from "../src/lib/fallback";
import type { Providers } from "../src/lib/ipc";
import {
  POLISH_FALLBACK_IDS,
  STT_FALLBACK_IDS,
  activePauses,
  addableFallbacks,
  cleanFallbacks,
  cleanupReady,
  cloudflareReady,
  moveItem,
  polishSections,
  sttSections,
} from "../src/lib/providerChain";

const base = (patch: Partial<Providers> = {}): Providers => ({ ...defaultSettings.providers, ...patch });

test("fallbacks drop the main provider, unknown ids, auto and duplicates", () => {
  assert.deepEqual(cleanFallbacks(["groq", "auto", "local", "groq", "nope", "cloudflare"], "cloudflare", STT_FALLBACK_IDS), ["groq", "local"]);
  assert.deepEqual(cleanFallbacks(["local", "groq"], "openrouter", POLISH_FALLBACK_IDS), ["groq"]);
  assert.deepEqual(cleanFallbacks(undefined, "groq", STT_FALLBACK_IDS), []);
});

test("the add menu offers only unused providers", () => {
  assert.deepEqual(addableFallbacks(["local"], "cloudflare", STT_FALLBACK_IDS), ["groq", "openrouter", "custom"]);
  assert.deepEqual(addableFallbacks([], "openrouter", POLISH_FALLBACK_IDS), ["groq", "cloudflare", "custom"]);
});

test("moving stays inside the list", () => {
  assert.deepEqual(moveItem(["a", "b", "c"], 2, -1), ["a", "c", "b"]);
  assert.deepEqual(moveItem(["a", "b", "c"], 0, -1), ["a", "b", "c"]);
  assert.deepEqual(moveItem(["a", "b", "c"], 2, 1), ["a", "b", "c"]);
});

test("a setup without fallbacks keeps the old sections", () => {
  assert.deepEqual(sttSections(base({ sttProvider: "auto" })).map((s) => s.id), ["groq", "openrouter"]);
  assert.deepEqual(sttSections(base({ sttProvider: "custom" })).map((s) => s.id), ["custom"]);
  assert.deepEqual(polishSections(base({ polishProvider: "groq" })).map((s) => s.id), ["groq"]);
});

test("every provider in the chain gets one section, in chain order", () => {
  const p = base({ sttProvider: "cloudflare", sttFallbacks: ["local", "groq", "local"] });
  assert.deepEqual(sttSections(p), [
    { id: "cloudflare", role: "Main" },
    { id: "local", role: "Fallback 1" },
    { id: "groq", role: "Fallback 2" },
  ]);
  // Auto already covers Groq: a Groq fallback adds no second Groq section.
  assert.deepEqual(sttSections(base({ sttProvider: "auto", sttFallbacks: ["groq", "local"] })).map((s) => s.id), ["groq", "openrouter", "local"]);
});

test("cleanup is ready once any provider of the chain is configured", () => {
  assert.equal(cleanupReady(base({ polishProvider: "openrouter" })), false);
  assert.equal(cleanupReady(base({ polishProvider: "openrouter", groqApiKey: "gsk_x" })), false);
  assert.equal(cleanupReady(base({ polishProvider: "openrouter", polishFallbacks: ["groq"], groqApiKey: "gsk_x" })), true);
  assert.equal(cleanupReady(base({ polishProvider: "cloudflare", cloudflareBaseUrl: "https://w.example/v1" })), false);
  assert.equal(cleanupReady(base({ polishProvider: "cloudflare", cloudflareBaseUrl: "https://w.example/v1", cloudflareApiKey: "t" })), true);
  assert.equal(cleanupReady(base({ polishProvider: "custom", customPolishBaseUrl: "http://localhost:11434/v1", customPolishModel: "llama3.2:3b" })), true);
});

test("cloudflare is set up with an account ID and token, or the old Worker url and token", () => {
  assert.equal(cloudflareReady(base({ cloudflareAccountId: "acc" })), false);
  assert.equal(cloudflareReady(base({ cloudflareAccountId: "acc", cloudflareApiKey: "tok" })), true);
  assert.equal(cloudflareReady(base({ cloudflareBaseUrl: "https://w.example/v1", cloudflareApiKey: "tok" })), true);
  assert.equal(cloudflareReady(base({ cloudflareApiKey: "tok" })), false);
  assert.equal(cleanupReady(base({ polishProvider: "cloudflare", cloudflareAccountId: "acc", cloudflareApiKey: "tok" })), true);
});

test("only running pauses of the stage are shown, soonest first", () => {
  const now = 1_000_000;
  const status = {
    blocked: [
      { provider: "groq", stage: "stt" as const, untilMs: now + 5000 },
      { provider: "openrouter", stage: "stt" as const, untilMs: now + 1000 },
      { provider: "groq", stage: "polish" as const, untilMs: now + 1000 },
      { provider: "cloudflare", stage: "stt" as const, untilMs: now - 1 },
    ],
    localRunning: false,
    localStartedByChain: false,
  };
  assert.deepEqual(activePauses(status, "stt", now).map((b) => b.provider), ["openrouter", "groq"]);
  assert.deepEqual(activePauses(null, "polish", now), []);
});
