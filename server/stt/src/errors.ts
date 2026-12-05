// Workers AI failures mapped to HTTP answers a client can act on. The binding throws plain
// Errors whose message starts with a numeric code, for example
// "4006: you have used up your daily free allocation of 10,000 neurons ...".

export type AiFailure =
  | { kind: "quota"; retryAfter: number }
  | { kind: "rate"; retryAfter: number }
  | { kind: "capacity"; retryAfter: number }
  | { kind: "model"; retryAfter: 0 }
  | { kind: "input"; retryAfter: 0 }
  | { kind: "other"; retryAfter: 0 };

/** Seconds until the next 00:00 UTC, when the free neuron allocation resets. */
export function secondsToUtcMidnight(now: number): number {
  const d = new Date(now);
  const next = Date.UTC(d.getUTCFullYear(), d.getUTCMonth(), d.getUTCDate() + 1);
  return Math.max(1, Math.ceil((next - now) / 1000));
}

export function classify(error: unknown, now: number): AiFailure {
  const message = error instanceof Error ? error.message : String(error);
  const code = /^\s*(?:AiError:\s*)?(\d{4})\b/.exec(message)?.[1] ?? /\b(\d{4}):/.exec(message)?.[1];
  if (code === "4006" || /daily free allocation|neurons/i.test(message)) {
    return { kind: "quota", retryAfter: secondsToUtcMidnight(now) };
  }
  if (code === "3040" || /capacity/i.test(message)) return { kind: "capacity", retryAfter: 5 };
  if (code === "3036" || code === "3007" || /rate.?limit|too many requests/i.test(message)) {
    return { kind: "rate", retryAfter: 10 };
  }
  if (code === "5035" || code === "5007" || /no such model|paid plan/i.test(message)) {
    return { kind: "model", retryAfter: 0 };
  }
  if (code === "5006" || code === "3010" || /invalid input|decode/i.test(message)) {
    return { kind: "input", retryAfter: 0 };
  }
  return { kind: "other", retryAfter: 0 };
}

/** Only the numeric code goes to the log, never the message (it could quote input). */
export function logCode(error: unknown): string {
  const message = error instanceof Error ? error.message : String(error);
  return /\b(\d{4})\b/.exec(message)?.[1] ?? (error instanceof Error ? error.name : "unknown");
}
