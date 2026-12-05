// Animated background field for the backdrop themes, drawn under the whole window (ThemeLayer);
// behind the transparent navigation (left of `data-calm`) the field is dimmed.
// Two looks from the owner's references:
//  - "glyph": a strict monospace grid of faint ASCII glyphs forming soft diagonal contour bands
//    that drift and bend, like the chat screen in the Nova post.
//  - "dot":   a halftone grid of round dots whose size follows a slowly flowing field,
//    like the dot-matrix pieces by Emil Kowalski and Charles Postiaux.
// Loaded with a dynamic import by registry.ts, so it costs nothing for other themes.
// Budget: capped at 30 fps, paused while hidden, one still frame for reduced motion, sprites are
// rendered once and blitted, only cells whose level changed are repainted, no per-frame allocations.
// A highlight (fieldHighlight.ts, the close-window hint) tints cells in the hint colour; its sprite
// rows are only built once a highlight arrives, and without one the loop pays one check per frame.
// Only for things that stay put in the window: anything that scrolls with the page is drawn in the
// document instead (the field is fixed and repaints on its own clock, a scrolled rect lags).

import { fieldHighlights, isLit, onFieldHighlight, type FieldHighlight, type FieldRect } from "./fieldHighlight";
import {
  DOT_CELL, DOT_LEVELS, dotAlpha, dotRadius, FIELD_FRAME_MS as FRAME_MS, GLYPH_ALPHA, GLYPH_CELL, GLYPH_RAMP, glyphFont,
  TINT_ALPHA_MAX,
} from "./fieldLook";

export type FieldMode = "glyph" | "dot";

interface Spec {
  cellW: number;
  cellH: number;
  levels: number;
  /** 0..1 field value at css position (x, y) and time t (seconds). */
  value: (x: number, y: number, t: number) => number;
  /** One sprite; `boost` raises its opacity for the highlight tints (1 = the plain field). */
  sprite: (g: CanvasRenderingContext2D, level: number, w: number, h: number, dpr: number, rgb: string, boost: number) => void;
}

/** The navigation (left of `data-calm` css px) gets a weaker field; this many px blend it in. */
const CALM_LEVEL = 0.3;
const CALM_BLEND = 160;
const STILL_T = 40;

// ---- highlight: the close-window hint's "Condense" look, ported from its approved mockup ----
/** Sprite rows: 0 the plain field, 1..3 mixed further toward the hint colour and more opaque. */
const TINTS = 4;
/** The purple corner: an ellipse around the close button that spreads with `ripple`. */
const CORNER_RX = 480;
const CORNER_RY = 250;
/** Dense rim around the card, this many css px wide, strongest toward the close button. */
const RIM = 32;

const smooth = (a: number, b: number, x: number) => { const k = Math.min(1, Math.max(0, (x - a) / (b - a))); return k * k * (3 - 2 * k); };
const hash = (x: number, y: number) => { const s = Math.sin(x * 12.9898 + y * 78.233) * 43758.5453; return s - Math.floor(s); };
const outside = (px: number, py: number, b: FieldRect) => Math.hypot(Math.max(b.l - px, 0, px - b.r), Math.max(b.t - py, 0, py - b.b));

/** Shades one cell (top left x, y; size cw x ch, css px) into `o`: the value and the tint row. */
function shadeCondense(h: FieldHighlight, x: number, y: number, cw: number, ch: number, o: { v: number; tint: number }, t: number, still: boolean) {
  const s = h.ripple, a = h.condense;
  // The close button stays readable: its cells fade out instead of turning purple.
  if (x + cw > h.clear.l && x < h.clear.r && y + ch > h.clear.t && y < h.clear.b) { o.v *= 1 - s; return; }
  const px = x + cw / 2, py = y + ch / 2;
  // Purple corner: glyphs turn purple and gather around the X, spreading out with s, a brighter
  // wave front while it ripples out. Nothing purple in the title bar row.
  if (s >= 0.002 && y + ch > h.top) {
    const dn = Math.hypot((px - h.cx) / CORNER_RX, (py - h.cy) / CORNER_RY);
    const reach = 0.08 + 1.12 * s;
    if (dn <= reach + 0.02) {
      const breathe = still ? 1 : 0.9 + 0.1 * Math.sin(t * 1.3);
      let w = (1 - smooth(0.22, 1.05, dn)) * (1 - smooth(reach - 0.16, reach, dn)) * breathe;
      if (s < 0.995) w = Math.max(w, (1 - Math.min(1, Math.abs(dn - reach + 0.06) / 0.07)) * 0.85 * (1 - s * s) * (1 - 0.5 * smooth(0.4, 1.1, dn)));
      if (w >= 0.03) {
        const ripple = 0.5 + 0.5 * Math.sin(dn * CORNER_RX * 0.14 - t * 1.2);
        o.v = Math.max(o.v, w * (0.66 + 0.34 * ripple));
        o.tint = w > 0.18 ? 3 : w > 0.08 ? 2 : 1;
      }
    }
  }
  if (a < 0.002) return;
  // Condense: cells inside the card thicken (each at its own moment) until the surface covers
  // them; a dense rim stays around the card, strongest toward the X.
  const dd = outside(px, py, h.card);
  if (dd === 0) {
    const k = hash(x, y) * 0.55;
    o.v = Math.max(o.v, smooth(k, k + 0.45, a) * (0.74 + 0.25 * hash(y, x)));
    o.tint = 3;
  } else if (dd < RIM) {
    const near = 1 - smooth(0, 1, Math.hypot((px - h.cx) / 380, (py - h.cy) / 190));
    const r = a * Math.pow(1 - dd / RIM, 1.4) * (0.3 + 0.7 * near);
    const shimmer = 0.5 + 0.5 * Math.sin(hash(x, y) * 6.28 + t * 0.9);
    o.v = Math.max(o.v, r * (0.66 + 0.34 * shimmer));
    if (r > 0.04) o.tint = 3;
  }
}

/** "r,g,b" between two colours (any of "r g b" / "r,g,b"), m = 0..1. */
function mixRgb(from: string, to: string, m: number): string {
  const f = from.split(/[\s,]+/).map(Number), g = to.split(/[\s,]+/).map(Number);
  return f.map((v, i) => Math.round(v + ((g[i] ?? v) - v) * m)).join(",");
}

const SPECS: Record<FieldMode, Spec> = {
  glyph: {
    cellW: GLYPH_CELL.w,
    cellH: GLYPH_CELL.h,
    levels: GLYPH_RAMP.length,
    value(x, y, t) {
      const band = Math.sin(
        x * 0.011 + y * 0.016
        + 1.8 * Math.sin(x * 0.0034 - t * 0.23)
        + 1.3 * Math.sin(y * 0.0052 + t * 0.19)
        - t * 0.85,
      );
      if (band <= 0.15) return 0;
      const ridge = (band - 0.15) / 0.85;
      const env = 0.45 + 0.55 * (0.5 + 0.5 * Math.sin(x * 0.0029 - y * 0.0021 + t * 0.12));
      return ridge * ridge * env;
    },
    sprite(g, level, w, h, dpr, rgb, boost) {
      g.font = glyphFont(dpr);
      g.textAlign = "center";
      g.textBaseline = "middle";
      g.fillStyle = `rgba(${rgb},${Math.min(TINT_ALPHA_MAX, GLYPH_ALPHA[level] * boost)})`;
      g.fillText(GLYPH_RAMP[level], w / 2, h / 2);
    },
  },
  dot: {
    cellW: DOT_CELL.w,
    cellH: DOT_CELL.h,
    levels: DOT_LEVELS,
    value(x, y, t) {
      const a = Math.sin(x * 0.0105 + 1.6 * Math.sin(y * 0.0085 + t * 0.33) + t * 0.5);
      const b = Math.cos(y * 0.0125 - 1.3 * Math.sin(x * 0.0068 - t * 0.27) - t * 0.38);
      const v = 0.5 + 0.5 * a * b;
      return v * v;
    },
    sprite(g, level, w, h, dpr, rgb, boost) {
      const r = dotRadius(level, dpr);
      g.fillStyle = `rgba(${rgb},${Math.min(TINT_ALPHA_MAX, dotAlpha(level) * boost)})`;
      g.beginPath();
      g.arc(w / 2, h / 2, r, 0, Math.PI * 2);
      g.fill();
    },
  },
};

export function start(canvas: HTMLCanvasElement, mode: FieldMode): () => void {
  const spec = SPECS[mode];
  const ctx = canvas.getContext("2d", { alpha: false });
  if (!ctx) return () => {};
  const atlas = document.createElement("canvas");
  const motion = window.matchMedia("(prefers-reduced-motion: reduce)");

  let dpr = 1, cw = spec.cellW, ch = spec.cellH, cols = 0, rows = 0, panel = "#0e0e0e";
  /** Per cell: level | tint row << 3 (tint 0 without a highlight). */
  let levels = new Uint8Array(0);
  let raf = 0, last = 0, dead = false;
  /** The hint colour the atlas has tint rows for; null until a highlight first shows. */
  let tintRgb: string | null = null;
  const cell = { v: 0, tint: 0 };
  /** The highlights that draw this frame (reused, no per-frame allocation). */
  const lit: FieldHighlight[] = [];

  function readColours(): string {
    const css = getComputedStyle(document.documentElement);
    panel = css.getPropertyValue("--skin-panel").trim() || css.getPropertyValue("--bg").trim() || "#0e0e0e";
    return (css.getPropertyValue("--skin-glyph").trim() || "220 220 220").split(/[\s,]+/).join(",");
  }

  function buildAtlas() {
    const rgb = readColours();
    const tints = tintRgb ? TINTS : 1;
    atlas.width = cw * spec.levels;
    atlas.height = ch * tints;
    const a = atlas.getContext("2d");
    if (!a) return;
    a.clearRect(0, 0, atlas.width, atlas.height);
    for (let k = 0; k < tints; k++) {
      const m = k / (TINTS - 1);
      const colour = k && tintRgb ? mixRgb(rgb, tintRgb, m) : rgb;
      for (let i = 1; i < spec.levels; i++) {
        a.save();
        a.translate(i * cw, k * ch);
        spec.sprite(a, i, cw, ch, dpr, colour, 1 + 1.3 * m);
        a.restore();
      }
    }
  }

  function resize() {
    dpr = Math.max(1, Math.min(3, window.devicePixelRatio || 1));
    cw = Math.round(spec.cellW * dpr);
    ch = Math.round(spec.cellH * dpr);
    const w = Math.max(1, Math.round(canvas.clientWidth * dpr));
    const h = Math.max(1, Math.round(canvas.clientHeight * dpr));
    if (canvas.width !== w) canvas.width = w;
    if (canvas.height !== h) canvas.height = h;
    cols = Math.ceil(w / cw);
    rows = Math.ceil(h / ch);
    levels = new Uint8Array(cols * rows);
    buildAtlas();
    ctx!.fillStyle = panel;
    ctx!.fillRect(0, 0, w, h);
  }

  function draw(t: number) {
    const top = spec.levels - 1;
    const calm = Number(canvas.dataset.calm) || 0, calmEnd = calm + CALM_BLEND;
    lit.length = 0;
    for (const h of fieldHighlights()) if (isLit(h)) lit.push(h);
    const hl = lit.length > 0;
    if (hl && lit[0].rgb !== tintRgb) { tintRgb = lit[0].rgb; buildAtlas(); }
    const still = motion.matches;
    let i = 0;
    for (let cy = 0; cy < rows; cy++) {
      const y = cy * spec.cellH, py = cy * ch;
      for (let cx = 0; cx < cols; cx++, i++) {
        const x = cx * spec.cellW;
        let v = spec.value(x, y, t);
        if (x < calmEnd) {
          if (x < calm) v *= CALM_LEVEL;
          else { const k = (x - calm) / CALM_BLEND; v *= CALM_LEVEL + (1 - CALM_LEVEL) * k * k * (3 - 2 * k); }
        }
        let tint = 0;
        if (hl) {
          cell.v = v;
          cell.tint = 0;
          for (let k = 0; k < lit.length; k++) shadeCondense(lit[k], x, y, spec.cellW, spec.cellH, cell, t, still);
          v = cell.v;
          tint = cell.tint;
        }
        let lvl = (v * spec.levels) | 0;
        if (lvl > top) lvl = top;
        const key = lvl ? lvl | (tint << 3) : 0;
        if (key === levels[i]) continue;
        levels[i] = key;
        const px = cx * cw;
        ctx!.fillStyle = panel;
        ctx!.fillRect(px, py, cw, ch);
        if (lvl) ctx!.drawImage(atlas, lvl * cw, tint * ch, cw, ch, px, py, cw, ch);
      }
    }
  }

  function frame(now: number) {
    raf = 0;
    if (dead || document.hidden) return;
    if (now - last >= FRAME_MS - 2) {
      last = now;
      draw(now / 1000);
    }
    raf = requestAnimationFrame(frame);
  }

  function run() {
    if (raf) { cancelAnimationFrame(raf); raf = 0; }
    if (dead) return;
    if (motion.matches) { draw(STILL_T); return; }
    if (!document.hidden) raf = requestAnimationFrame(frame);
  }

  const ro = new ResizeObserver(() => {
    resize();
    draw(motion.matches ? STILL_T : performance.now() / 1000);
  });
  // Theme tokens can change under a running backdrop (e.g. while the switch veil is up).
  const mo = new MutationObserver(() => { resize(); draw(motion.matches ? STILL_T : performance.now() / 1000); });

  resize();
  draw(motion.matches ? STILL_T : performance.now() / 1000);
  run();
  ro.observe(canvas);
  mo.observe(document.documentElement, { attributes: true, attributeFilter: ["data-theme", "data-skin"] });
  document.addEventListener("visibilitychange", run);
  motion.addEventListener("change", run);
  // A running field picks the highlight up on its next frame; a still one draws it now.
  const offHighlight = onFieldHighlight(() => { if (!dead && motion.matches) draw(STILL_T); });

  return () => {
    dead = true;
    if (raf) cancelAnimationFrame(raf);
    offHighlight();
    ro.disconnect();
    mo.disconnect();
    document.removeEventListener("visibilitychange", run);
    motion.removeEventListener("change", run);
    canvas.width = 0;
    canvas.height = 0;
    atlas.width = 0;
    atlas.height = 0;
    levels = new Uint8Array(0);
  };
}
