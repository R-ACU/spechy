// The star line's own glyphs: the sweep that runs through it, the dense fill the surface resolves
// over, and the glyph underline that stays. Drawn on a small canvas inside the line's wrapper in
// the document (components/StarLine.tsx), so the browser scrolls it with the line: nothing is
// tracked by script. Same look as the field: its ramp and font (ASCII) or its dots (Halftone), in
// the hint purple, with the field's strongest tint opacity.
import {
  DOT_CELL, DOT_LEVELS, dotAlpha, dotRadius, GLYPH_ALPHA, GLYPH_CELL, GLYPH_RAMP, glyphFont, TINT_ALPHA_MAX, TINT_BOOST,
} from "../themes/fieldLook";

export type GlyphMode = "glyph" | "dot";

/** Room around the line, css px. Sideways at most the page's smallest side padding (32 px), so
 *  the drawing never makes the page scroll sideways. Above: the sweep front reaches 12 px over
 *  the line, and with 17 px the underline row (3 px under the line) falls on the cell grid.
 *  Below: the underline row and the soft edge of its calm band. */
export const PAD_X = 32;
export const PAD_TOP = 17;
export const PAD_BOTTOM = 18;

/** Size of the drawing for a line of w x h css px. */
export function drawingSize(w: number, h: number): { w: number; h: number } {
  return { w: w + 2 * PAD_X, h: h + PAD_TOP + PAD_BOTTOM };
}

const smooth = (a: number, b: number, x: number) => { const k = Math.min(1, Math.max(0, (x - a) / (b - a))); return k * k * (3 - 2 * k); };
const hash = (x: number, y: number) => { const s = Math.sin(x * 12.9898 + y * 78.233) * 43758.5453; return s - Math.floor(s); };

/** How strongly the underline is there at x: faded ends over 56 px at both sides. */
const ends = (px: number, w: number) => smooth(PAD_X, PAD_X + 56, px) * smooth(PAD_X + w, PAD_X + w - 56, px);

/** The sweep's part, 0..1, for the cell centred at (px, py) in drawing coordinates; the line
 *  spans (PAD_X, PAD_TOP) to (PAD_X + w, PAD_TOP + h). Ported from the approved mockup
 *  (variant 2 "Update line"): a dense fill behind the front, inside the line, and the front. */
export function sweepValue(px: number, py: number, w: number, h: number, sweep: number, seed: number): number {
  if (sweep <= 0.002) return 0;
  const l = PAD_X, top = PAD_TOP, r = PAD_X + w, b = PAD_TOP + h;
  const front = l - 40 + sweep * (r - l + 80);
  let v = 0;
  if (px < front && px > l + 6 && px < r - 6 && py > top + 2 && py < b - 2) v = 0.74 + 0.25 * seed;
  if (sweep < 0.999 && Math.abs(px - front) < 14 && py > top - 12 && py < b + 12) v = Math.max(v, 0.95);
  return v;
}

/** The underline's part, 0..1: one cell row 3 px under the line, a slow shimmer along it. */
export function underlineValue(px: number, py: number, w: number, h: number, underline: number, t: number): number {
  const b = PAD_TOP + h;
  if (underline <= 0.002 || py < b + 3 || py >= b + 15) return 0;
  const shimmer = 0.5 + 0.5 * Math.sin(px * 0.05 - t * 1.6);
  return underline * ends(px, w) * (0.5 + 0.32 * shimmer);
}

export function cellValue(px: number, py: number, w: number, h: number, sweep: number, underline: number, t: number, seed: number): number {
  return Math.max(sweepValue(px, py, w, h, sweep, seed), underlineValue(px, py, w, h, underline, t));
}

/** Paints the drawing for one frame. `panel` is the field's ground colour: the underline lies on
 *  a calm band of it (soft at its edges, so the field's glyphs around fade rather than break off)
 *  and each sweep cell sits on it, so the field's own glyphs under them do not show through. */
export function drawGlyphs(
  ctx: CanvasRenderingContext2D,
  mode: GlyphMode,
  line: { w: number; h: number },
  sweep: number,
  underline: number,
  t: number,
  dpr: number,
  rgb: string,
  panel: string,
): void {
  const cell = mode === "glyph" ? GLYPH_CELL : DOT_CELL;
  const levels = mode === "glyph" ? GLYPH_RAMP.length : DOT_LEVELS;
  const size = drawingSize(line.w, line.h);
  ctx.setTransform(1, 0, 0, 1, 0, 0);
  ctx.globalAlpha = 1;
  ctx.clearRect(0, 0, ctx.canvas.width, ctx.canvas.height);
  if (sweep <= 0.002 && underline <= 0.002) return;
  const colour = rgb.split(/[\s,]+/).join(",");
  const cols = Math.ceil(size.w / cell.w), rows = Math.ceil(size.h / cell.h);
  const X = (x: number) => Math.round(x * dpr);

  // The calm band under the underline: core over its row, half strength 2 px above and below.
  if (underline > 0.002) {
    const b = PAD_TOP + line.h;
    const bands: [number, number, number][] = [[b + 1, b + 3, 0.5], [b + 3, b + 15, 1], [b + 15, b + 17, 0.5]];
    ctx.fillStyle = panel;
    for (let cx = 0; cx < cols; cx++) {
      const a = underline * ends(cx * cell.w + cell.w / 2, line.w);
      if (a <= 0.01) continue;
      for (const [y0, y1, k] of bands) {
        ctx.globalAlpha = a * k;
        ctx.fillRect(X(cx * cell.w), X(y0), X((cx + 1) * cell.w) - X(cx * cell.w), X(y1) - X(y0));
      }
    }
    ctx.globalAlpha = 1;
  }

  if (mode === "glyph") {
    ctx.font = glyphFont(dpr);
    ctx.textAlign = "center";
    ctx.textBaseline = "middle";
  }
  for (let cy = 0; cy < rows; cy++) {
    const y = cy * cell.h;
    for (let cx = 0; cx < cols; cx++) {
      const x = cx * cell.w;
      const px = x + cell.w / 2, py = y + cell.h / 2;
      const s = sweepValue(px, py, line.w, line.h, sweep, hash(cx, cy));
      const v = Math.max(s, underlineValue(px, py, line.w, line.h, underline, t));
      const lvl = Math.min(levels - 1, (v * levels) | 0);
      if (lvl <= 0) continue;
      const x0 = X(x), y0 = X(y), cw = X(x + cell.w) - x0, ch = X(y + cell.h) - y0;
      if ((s * levels) | 0) {
        ctx.fillStyle = panel;
        ctx.fillRect(x0, y0, cw, ch);
      }
      if (mode === "glyph") {
        ctx.fillStyle = `rgba(${colour},${Math.min(TINT_ALPHA_MAX, GLYPH_ALPHA[lvl] * TINT_BOOST)})`;
        ctx.fillText(GLYPH_RAMP[lvl], x0 + cw / 2, y0 + ch / 2);
      } else {
        ctx.fillStyle = `rgba(${colour},${Math.min(TINT_ALPHA_MAX, dotAlpha(lvl) * TINT_BOOST)})`;
        ctx.beginPath();
        ctx.arc(x0 + cw / 2, y0 + ch / 2, dotRadius(lvl, dpr), 0, Math.PI * 2);
        ctx.fill();
      }
    }
  }
}
