// The look of the animated field's cells, shared by the field itself (fieldBackdrop.ts, its own
// chunk) and by small local drawings in the document that must match it (the star line's glyph
// underline, components/StarLine.tsx). No imports, so it costs nothing in the main bundle.

/** The field's frame cap; local drawings that move along with it use the same. */
export const FIELD_FRAME_MS = 1000 / 30;

/** ASCII: 8 x 12 css px cells, a ramp from blank to "#". */
export const GLYPH_CELL = { w: 8, h: 12 } as const;
export const GLYPH_RAMP = [" ", "·", ":", "-", "=", "+", "#"];
export const GLYPH_ALPHA = [0, 0.10, 0.14, 0.18, 0.22, 0.26, 0.30];
export const glyphFont = (dpr: number) =>
  `500 ${Math.round(10 * dpr)}px "Cascadia Mono", "JetBrains Mono", Consolas, ui-monospace, monospace`;

/** Halftone: 9 x 9 css px cells, dots that grow with the level. */
export const DOT_CELL = { w: 9, h: 9 } as const;
export const DOT_LEVELS = 8;
export const dotRadius = (level: number, dpr: number) => (0.5 + level * 0.32) * dpr;
export const dotAlpha = (level: number) => 0.08 + level * 0.03;

/** A hint tint makes cells this much more opaque (the field's strongest tint row), capped. */
export const TINT_BOOST = 2.3;
export const TINT_ALPHA_MAX = 0.62;
