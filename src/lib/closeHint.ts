// The close-window hint without React: where the card sits under the X, the motion timeline (one
// JS clock drives the field, the card parts and the count, so nothing drifts apart), and the
// request channel the Developer tools use. The rule and the counters live in the backend
// (src-tauri/src/close_hint.rs); the card is components/CloseHint.tsx.

export interface Box { left: number; top: number; right: number; bottom: number }

/** Card size and corner radius, css px (the approved mockup, variant 2 "Condense"). */
export const CARD_W = 304;
export const CARD_H = 120;
export const CARD_RADIUS = 10;
/** Side of the notch's rotated square; its tip points at the X centre. */
export const NOTCH = 12;
/** The notch base keeps this much straight edge before the corner starts. */
const NOTCH_CLEAR = 3;
/** Never closer to the window edge than this. */
const MIN_MARGIN = 4;
/** Close button bottom to card top (title bar 48, button bottom 40, card top 60). */
const GAP = 20;
/** At rest it waits this long, then dissolves (an ignored hint). */
export const REST_MS = 12_000;

export interface Placement {
  left: number;
  top: number;
  width: number;
  height: number;
  /** CSS `right` of the notch square inside the card. */
  notchRight: number;
  /** The notch tip, window coordinates. */
  tipX: number;
  tipY: number;
}

/** Card geometry from the close button's rect: the notch tip sits exactly on the X centre, its
 *  base on the straight part of the top edge (right edge >= centre + half base + radius + clear),
 *  never closer than MIN_MARGIN to the window edge. The left edge snaps to the field's grid so
 *  the condensing cells line up with it; the width takes the difference, the notch stays exact. */
export function placeCard(close: Box, windowWidth: number, grid = 8): Placement {
  const xc = (close.left + close.right) / 2;
  const halfBase = NOTCH * Math.SQRT1_2;
  const right = Math.min(windowWidth - MIN_MARGIN, Math.ceil(xc + halfBase + CARD_RADIUS + NOTCH_CLEAR));
  const left = Math.max(MIN_MARGIN, Math.floor((right - CARD_W) / grid) * grid);
  const top = Math.round(close.bottom + GAP);
  return { left, top, width: right - left, height: CARD_H, notchRight: right - xc - NOTCH / 2, tipX: xc, tipY: top - halfBase };
}

// ------------------------------------------------------------------ easing

/** CSS cubic-bezier(x1, y1, x2, y2) as a function of 0..1. */
export function cubicBezier(x1: number, y1: number, x2: number, y2: number): (t: number) => number {
  const bx = (u: number) => 3 * x1 * u * (1 - u) * (1 - u) + 3 * x2 * u * u * (1 - u) + u * u * u;
  const by = (u: number) => 3 * y1 * u * (1 - u) * (1 - u) + 3 * y2 * u * u * (1 - u) + u * u * u;
  return (t) => {
    if (t <= 0) return 0;
    if (t >= 1) return 1;
    // Bisection on x: plenty for a few curves per frame.
    let lo = 0, hi = 1, u = t;
    for (let i = 0; i < 24; i++) {
      u = (lo + hi) / 2;
      if (bx(u) < t) lo = u; else hi = u;
    }
    return by(u);
  };
}

const rippleIn = cubicBezier(0.33, 0, 0.2, 1);
const condenseEase = cubicBezier(0.65, 0, 0.35, 1);
const easeInOut = cubicBezier(0.42, 0, 0.58, 1);
const easeIn = cubicBezier(0.42, 0, 1, 1);
const easeOutCss = cubicBezier(0, 0, 0.58, 1);
const easeOut = cubicBezier(0.23, 1, 0.32, 1); // --ease-out of the mockup
const leave = cubicBezier(0.4, 0, 1, 1);
const countEase = cubicBezier(0.16, 1, 0.3, 1);

const span = (ms: number, from: number, length: number) => Math.min(1, Math.max(0, (ms - from) / length));

// ------------------------------------------------------------------ timeline

/** "field": ASCII and Halftone, the card condenses out of the field. "plain": every other theme,
 *  the card scales in from the notch tip with a fine purple edge. */
export type HintKind = "field" | "plain";
export type HintPhase = "in" | "out";

export interface HintFrame {
  /** Field drivers (fieldHighlight.ts). */
  ripple: number;
  condense: number;
  /** Card surface and notch opacity. */
  surface: number;
  /** Icon, text and buttons: opacity and a small rise (px). */
  content: number;
  lift: number;
  /** The whole card (plain kind): opacity, rise (px) and scale. */
  card: number;
  cardY: number;
  scale: number;
  /** 0..1 of the count-up. */
  count: number;
}

export function duration(kind: HintKind, phase: HintPhase, reduced: boolean): number {
  if (reduced) return phase === "in" ? 200 : 180;
  if (kind === "field") return phase === "in" ? 1840 : 1200;
  return phase === "in" ? 910 : 180;
}

/** Everything the hint shows at `ms` into its entrance or exit. */
export function frameAt(kind: HintKind, phase: HintPhase, ms: number, reduced: boolean): HintFrame {
  const rest: HintFrame = { ripple: 0, condense: 0, surface: 1, content: 1, lift: 0, card: 1, cardY: 0, scale: 1, count: 1 };
  const field = kind === "field" ? 1 : 0;
  if (reduced) {
    // No motion: a plain fade, the field shows its resting rim at once, no count-up.
    const k = phase === "in" ? easeOutCss(span(ms, 0, 200)) : 1 - span(ms, 0, 180);
    const on = phase === "in" || ms < 180 ? field : 0;
    return { ...rest, ripple: on, condense: on, card: k };
  }
  if (kind === "field") {
    if (phase === "in") {
      const content = easeOut(span(ms, 980, 320));
      return {
        ...rest,
        ripple: rippleIn(span(ms, 0, 760)),
        condense: condenseEase(span(ms, 380, 460)),
        surface: easeInOut(span(ms, 700, 340)),
        content,
        lift: 4 * (1 - content),
        count: countEase(span(ms, 1020, 820)),
      };
    }
    return {
      ...rest,
      content: 1 - leave(span(ms, 0, 150)),
      surface: 1 - easeIn(span(ms, 120, 280)),
      condense: 1 - condenseEase(span(ms, 380, 440)),
      ripple: 1 - easeInOut(span(ms, 680, 520)),
    };
  }
  if (phase === "in") {
    const k = easeOut(span(ms, 0, 300));
    return { ...rest, card: k, cardY: k < 1 ? -6 * (1 - k) : 0, scale: 0.97 + 0.03 * k, count: countEase(span(ms, 90, 820)) };
  }
  return { ...rest, card: 1 - leave(span(ms, 0, 180)) };
}

/** At rest: the field keeps its purple rim, everything else stands. */
export function restFrame(kind: HintKind): HintFrame {
  const on = kind === "field" ? 1 : 0;
  return { ripple: on, condense: on, surface: 1, content: 1, lift: 0, card: 1, cardY: 0, scale: 1, count: 1 };
}

// ------------------------------------------------------------------ requests and states

export interface HintRequest {
  mb: number;
  /** Settings > Developer: no counting, "Got it" and "Close now" do not end it. */
  dev: boolean;
}

let handler: ((r: HintRequest) => void) | null = null;

/** The mounted hint listens here (one at a time). */
export function onCloseHintRequest(fn: (r: HintRequest) => void): () => void {
  handler = fn;
  return () => { if (handler === fn) handler = null; };
}

/** Show the hint now (Developer tools); ignored while no hint is mounted or one is showing. */
export function requestCloseHint(r: HintRequest): void {
  handler?.(r);
}

/** Something has the window that the hint must not interrupt: a dialog (Settings included) or a
 *  game round (the Games stage exists only while one is played). */
export function windowBusy(doc: Document = document): boolean {
  return !!doc.querySelector(".dialog-backdrop, .set-backdrop, [aria-modal='true'], .gm-stage");
}
