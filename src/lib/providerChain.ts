// Provider chain helpers for Settings > Providers and Style: the main provider plus its
// ordered fallbacks, which providers need config rows, and whether cleanup can run at all.
// Pure functions, unit tested in tests/providerChain.test.ts.
import type { ChainStatus, PolishProvider, Providers, SttProvider } from "./ipc";

export type SttStep = Exclude<SttProvider, "auto">;

/** Providers that may stand in for transcription, in the order the add menu lists them. */
export const STT_FALLBACK_IDS: readonly SttStep[] = ["groq", "openrouter", "cloudflare", "local", "custom"];
/** Providers that may stand in for cleanup. */
export const POLISH_FALLBACK_IDS: readonly PolishProvider[] = ["groq", "openrouter", "cloudflare", "custom"];

export const PROVIDER_NAMES: Record<string, string> = {
  auto: "Auto",
  groq: "Groq",
  openrouter: "OpenRouter",
  custom: "Custom server",
  cloudflare: "Cloudflare",
  local: "Local",
};

export const providerName = (id: string) => PROVIDER_NAMES[id] ?? id;

/** Fallbacks as the backend expects them: known ids only, no duplicates, never the main provider. */
export function cleanFallbacks(list: readonly string[] | undefined, main: string, allowed: readonly string[]): string[] {
  const out: string[] = [];
  for (const id of list ?? []) {
    if (id !== main && allowed.includes(id) && !out.includes(id)) out.push(id);
  }
  return out;
}

export const sttFallbacks = (p: Providers) => cleanFallbacks(p.sttFallbacks, p.sttProvider, STT_FALLBACK_IDS);
export const polishFallbacks = (p: Providers) => cleanFallbacks(p.polishFallbacks, p.polishProvider, POLISH_FALLBACK_IDS);

/** Fallback ids the "Add fallback" menu still offers. */
export function addableFallbacks(current: readonly string[], main: string, allowed: readonly string[]): string[] {
  return allowed.filter((id) => id !== main && !current.includes(id));
}

/** Moves one entry up (-1) or down (+1); out of range moves leave the list unchanged. */
export function moveItem<T>(list: readonly T[], index: number, delta: number): T[] {
  const target = index + delta;
  if (index < 0 || index >= list.length || target < 0 || target >= list.length) return [...list];
  const next = [...list];
  [next[index], next[target]] = [next[target], next[index]];
  return next;
}

export interface ChainSection<T extends string> { id: T; role: string }

/** One config section per provider in the transcription chain, in chain order.
 *  "auto" stands for Groq and OpenRouter, each provider appears once. */
export function sttSections(p: Providers): ChainSection<SttStep>[] {
  const out: ChainSection<SttStep>[] = [];
  const add = (id: SttStep, role: string) => { if (!out.some((s) => s.id === id)) out.push({ id, role }); };
  if (p.sttProvider === "auto") { add("groq", "Main, Auto"); add("openrouter", "Main, Auto"); }
  else add(p.sttProvider, "Main");
  sttFallbacks(p).forEach((id, i) => add(id as SttStep, `Fallback ${i + 1}`));
  return out;
}

export function polishSections(p: Providers): ChainSection<PolishProvider>[] {
  return [
    { id: p.polishProvider, role: "Main" },
    ...polishFallbacks(p).map((id, i) => ({ id: id as PolishProvider, role: `Fallback ${i + 1}` })),
  ];
}

const set = (v: string | undefined) => !!v?.trim();

/** Cloudflare has a token plus an account ID (direct) or the legacy Worker url. */
export const cloudflareReady = (p: Providers) => set(p.cloudflareApiKey) && (set(p.cloudflareAccountId) || set(p.cloudflareBaseUrl));

/** True when this cleanup provider has everything it needs to answer. */
export function polishReady(p: Providers, id: string): boolean {
  switch (id) {
    case "custom": return set(p.customPolishBaseUrl) && set(p.customPolishModel);
    case "groq": return set(p.groqApiKey) && set(p.groqPolishModel);
    case "openrouter": return set(p.openrouterApiKey) && set(p.polishModel);
    case "cloudflare": return cloudflareReady(p) && set(p.cloudflarePolishModel);
    default: return false;
  }
}

/** Cleanup can run as soon as any provider of the chain is configured. */
export function cleanupReady(p: Providers): boolean {
  return [p.polishProvider, ...polishFallbacks(p)].some((id) => polishReady(p, id));
}

export type Pause = ChainStatus["blocked"][number];

/** Pauses of one stage that are still running, soonest end first. */
export function activePauses(status: ChainStatus | null, stage: Pause["stage"], now = Date.now()): Pause[] {
  return (status?.blocked ?? []).filter((b) => b.stage === stage && b.untilMs > now).sort((a, b) => a.untilMs - b.untilMs);
}

/** "01:00", or "Thu 01:00" when the pause ends on another day. Local time. */
export function pauseUntil(untilMs: number, now = Date.now()): string {
  const end = new Date(untilMs);
  const time = end.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
  if (end.toDateString() === new Date(now).toDateString()) return time;
  return `${end.toLocaleDateString([], { weekday: "short" })} ${time}`;
}
