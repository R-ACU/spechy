// Highlights the animated field (fieldBackdrop.ts, ASCII glyphs and Halftone dots) draws into
// itself in the hint colour: cells turn purple in a ripple from a point, thicken inside a card
// and stay as a dense rim around it (the close-window hint, components/CloseHint.tsx).
// Only for things that stay put in the window. The field is fixed under the whole window and
// repaints on its own 30 fps clock, so anything that scrolls with the page must be drawn in the
// document instead (the star line's underline lives in StarLine.tsx for that reason).
// Kept tiny and free of imports: the hint imports it in the main bundle, the field engine in its
// own chunk, and both share this one module. Several highlights may be up at once, each under
// its own key. While none is set the field pays one check per frame.

export interface FieldRect { l: number; t: number; r: number; b: number }

export interface FieldHighlight {
  kind: "condense";
  /** Where the ripple starts (the close button's centre), css px in window coordinates. */
  cx: number;
  cy: number;
  /** Stays clear of the colour: the close button itself, nothing above `top` (the title bar). */
  clear: FieldRect;
  top: number;
  /** 0..1: how far the colour has rippled out from (cx, cy). */
  ripple: number;
  /** 0..1: how far the cells have condensed into `card`. */
  condense: number;
  /** The card the cells condense into, css px. */
  card: FieldRect;
  /** The hint colour as "r g b" (from --hint-accent-rgb). */
  rgb: string;
}

const current = new Map<string, FieldHighlight>();
let list: FieldHighlight[] = [];
const listeners = new Set<() => void>();

/** Every highlight that is up, in the order they were first set. */
export function fieldHighlights(): readonly FieldHighlight[] {
  return list;
}

/** Set (or clear with null) the highlight under `key`. The field reads it on its next frame; a
 *  field that stands still (reduced motion) redraws once through the listener. */
export function setFieldHighlight(key: string, next: FieldHighlight | null): void {
  if (next) current.set(key, next);
  else if (!current.delete(key)) return;
  list = [...current.values()];
  for (const fn of listeners) fn();
}

export function onFieldHighlight(fn: () => void): () => void {
  listeners.add(fn);
  return () => { listeners.delete(fn); };
}

/** Whether a highlight still draws anything (its drivers are above zero). */
export function isLit(h: FieldHighlight): boolean {
  return h.ripple > 0.002 || h.condense > 0.002;
}
