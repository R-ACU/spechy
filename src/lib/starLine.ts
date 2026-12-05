// The "Star on GitHub" line on Home after an update, without React: its motion timeline (one JS
// clock drives the field sweep, the surface, the content and the bar) and the Developer tools'
// channel. When it shows is decided in the backend (src-tauri/src/star_ask.rs); the line is
// components/StarLine.tsx. No reward of any kind and no star count: GitHub's Acceptable Use
// Policy (section 4) forbids incentivized engagement.
import { cubicBezier } from "./closeHint";

export const REPO_URL = "https://github.com/R-ACU/spechy";

/** "field": ASCII and Halftone, a purple sweep runs through the field and leaves a glyph
 *  underline. "plain": every other theme, a thin purple bar fills under the line. */
export type LineKind = "field" | "plain";
export type LinePhase = "in" | "out";

export interface LineFrame {
  /** Field drivers (fieldHighlight.ts, shape "sweep"). */
  sweep: number;
  underline: number;
  /** Line surface opacity. */
  surface: number;
  /** Mark, text and buttons: opacity and a small rise (px). */
  content: number;
  lift: number;
  /** Plain kind: how far the bar has filled, and its opacity. */
  bar: number;
  barFade: number;
  /** After leaving, 0..1 of the space it gave back to the page. */
  collapse: number;
}

const inOut = cubicBezier(0.65, 0, 0.35, 1);
const easeOutCss = cubicBezier(0, 0, 0.58, 1);
const easeInOut = cubicBezier(0.42, 0, 0.58, 1);
const easeIn = cubicBezier(0.42, 0, 1, 1);
const lift = cubicBezier(0.23, 1, 0.32, 1);
const leave = cubicBezier(0.4, 0, 1, 1);
const span = (ms: number, from: number, length: number) => Math.min(1, Math.max(0, (ms - from) / length));

/** The page closes the gap the line leaves, after it has faded. */
const COLLAPSE_MS = 240;

export function lineDuration(kind: LineKind, phase: LinePhase, reduced: boolean): number {
  if (reduced) return phase === "in" ? 200 : 180;
  if (kind === "field") return phase === "in" ? 1120 : 900 + COLLAPSE_MS;
  return phase === "in" ? 900 : 280 + COLLAPSE_MS;
}

export function lineRest(kind: LineKind): LineFrame {
  const field = kind === "field" ? 1 : 0;
  return { sweep: field, underline: field, surface: 1, content: 1, lift: 0, bar: 1 - field, barFade: 1 - field, collapse: 0 };
}

/** Everything the line shows at `ms` into its entrance or exit. */
export function lineFrameAt(kind: LineKind, phase: LinePhase, ms: number, reduced: boolean): LineFrame {
  const rest = lineRest(kind);
  if (reduced) {
    if (phase === "in") {
      const k = easeOutCss(span(ms, 0, 200));
      return { ...rest, surface: k, content: k };
    }
    const k = 1 - span(ms, 0, 180);
    const gone = ms >= 180;
    return { ...rest, surface: k, content: k, barFade: rest.barFade * k, sweep: gone ? 0 : rest.sweep, underline: gone ? 0 : rest.underline, collapse: gone ? 1 : 0 };
  }
  if (kind === "field") {
    if (phase === "in") {
      const content = lift(span(ms, 780, 320));
      return {
        ...rest,
        sweep: inOut(span(ms, 0, 640)),
        underline: easeOutCss(span(ms, 700, 420)),
        surface: easeInOut(span(ms, 560, 320)),
        content,
        lift: content < 1 ? 4 * (1 - content) : 0,
      };
    }
    return {
      ...rest,
      content: 1 - leave(span(ms, 0, 150)),
      surface: 1 - easeIn(span(ms, 120, 280)),
      underline: 1 - easeIn(span(ms, 0, 260)),
      sweep: 1 - inOut(span(ms, 380, 520)),
      collapse: easeInOut(span(ms, 900, COLLAPSE_MS)),
    };
  }
  if (phase === "in") {
    const content = lift(span(ms, 120, 300));
    return { ...rest, surface: easeOutCss(span(ms, 0, 260)), content, lift: content < 1 ? 4 * (1 - content) : 0, bar: inOut(span(ms, 200, 700)) };
  }
  return {
    ...rest,
    content: 1 - leave(span(ms, 0, 150)),
    surface: 1 - easeIn(span(ms, 80, 200)),
    barFade: 1 - easeIn(span(ms, 0, 160)),
    collapse: easeInOut(span(ms, 280, COLLAPSE_MS)),
  };
}

// ------------------------------------------------------------------ session and Developer tools

/** Versions whose entrance already played in this session: later Home visits show it at rest. */
const played = new Set<string>();

/** True the first time per session for a version (and then false). */
export function claimEntrance(version: string): boolean {
  if (played.has(version)) return false;
  played.add(version);
  return true;
}

let dev: string | null = null;
const listeners = new Set<() => void>();

/** Settings > Developer (debug builds): show the line for `version` now, without the rule or
 *  the counters; its buttons do not answer the backend. */
export function showStarLineDev(version: string): void {
  dev = version;
  played.delete(version);
  for (const fn of listeners) fn();
}

export function devStarLine(): string | null {
  return dev;
}

export function clearStarLineDev(): void {
  dev = null;
  for (const fn of listeners) fn();
}

export function onStarLineDev(fn: () => void): () => void {
  listeners.add(fn);
  return () => { listeners.delete(fn); };
}
