// The "Star on GitHub" line on Home, right under the greeting, after an in-app update: the GitHub
// mark with a small purple star, "Updated to <version>. Enjoying Spechy?", Not now and Star on
// GitHub (opens the repo page in the browser). In ASCII and Halftone a purple sweep runs through
// the line like an install finishing, resolves into it and stays as a glyph underline that keeps
// shimmering like the field around it (never a still picture at rest); other
// themes get a thin purple bar that fills. The glyphs are drawn on a small canvas inside the
// line's wrapper (lib/starLineGlyphs.ts), never on the global field: the field is fixed under the
// window, the line scrolls with the page, and a script-tracked position lags and jumps.
// The backend decides when it is pending (star_ask.rs); no reward, no star count.
import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { ArrowUpRight, Star } from "lucide-react";
import { api } from "../lib/ipc";
import { useStore } from "../lib/store";
import {
  claimEntrance, clearStarLineDev, devStarLine, lineDuration, lineFrameAt, lineRest, onStarLineDev, REPO_URL,
  type LineFrame, type LineKind, type LinePhase,
} from "../lib/starLine";
import { drawGlyphs, drawingSize, PAD_TOP, PAD_X, type GlyphMode } from "../lib/starLineGlyphs";
import { FIELD_FRAME_MS } from "../themes/fieldLook";
import { themeById } from "../themes/registry";
import { usePreviewTheme } from "../themes/preview";
import GitHubMark from "./GitHubMark";

/** Line height and the space it takes from Home's head (40 px margin there, 18 px with the line). */
const HEIGHT = 52;
const PULL_UP = 22;
const BELOW = 26;
const stillMotion = () => window.matchMedia("(prefers-reduced-motion: reduce)").matches;

function useDevLine(): string | null {
  const [v, setV] = useState(devStarLine);
  useEffect(() => onStarLineDev(() => setV(devStarLine())), []);
  return v;
}

interface Line { version: string; dev: boolean; kind: LineKind; mode: GlyphMode }

export default function StarLine() {
  const { settings } = useStore();
  const theme = usePreviewTheme() ?? settings.theme;
  const backdrop = themeById(theme)?.backdrop;
  const kind: LineKind = backdrop === "glyph" || backdrop === "dot" ? "field" : "plain";
  const mode: GlyphMode = backdrop === "dot" ? "dot" : "glyph";
  const pending = settings.onboarded && !settings.starAsk?.ended ? settings.starAsk?.pending ?? null : null;
  const dev = useDevLine();

  // Once shown, the line stays until its exit has played, whatever the settings say meanwhile.
  // Its look is fixed per line (a theme switch happens in Settings, away from Home).
  const [line, setLine] = useState<Line | null>(() =>
    dev ? { version: dev, dev: true, kind, mode } : pending ? { version: pending, dev: false, kind, mode } : null);
  useEffect(() => {
    if (line) return;
    if (dev) setLine({ version: dev, dev: true, kind, mode });
    else if (pending) setLine({ version: pending, dev: false, kind, mode });
  }, [dev, pending, line, kind, mode]);

  const wrap = useRef<HTMLDivElement>(null);
  const strip = useRef<HTMLDivElement>(null);
  const surface = useRef<HTMLSpanElement>(null);
  const bar = useRef<HTMLSpanElement>(null);
  const canvas = useRef<HTMLCanvasElement>(null);
  const parts = useRef<(HTMLElement | null)[]>([]);
  const anim = useRef<{ phase: LinePhase | "rest"; frame: LineFrame; t: number }>({ phase: "rest", frame: lineRest(kind), t: 0 });
  const look = useRef({ rgb: "159 117 255", panel: "#0b0b0b", dpr: 1, w: 0, h: HEIGHT });
  const raf = useRef(0);

  /** The glyphs for the current frame, on the line's own canvas. */
  const drawField = useCallback(() => {
    const c = canvas.current, l = line;
    if (!c || !l || l.kind !== "field") return;
    const ctx = c.getContext("2d");
    if (!ctx) return;
    const f = anim.current.frame, k = look.current;
    drawGlyphs(ctx, l.mode, { w: k.w, h: k.h }, f.sweep, f.underline, anim.current.t, k.dpr, k.rgb, k.panel);
  }, [line]);

  const paint = useCallback((f: LineFrame, t: number) => {
    anim.current.frame = f;
    anim.current.t = t;
    const w = wrap.current;
    if (w) {
      const left = 1 - f.collapse;
      w.style.height = `${HEIGHT * left}px`;
      w.style.marginTop = `${-PULL_UP * left}px`;
      w.style.marginBottom = `${BELOW * left}px`;
    }
    if (surface.current) surface.current.style.opacity = String(f.surface);
    for (const el of parts.current) {
      if (!el) continue;
      el.style.opacity = String(f.content);
      el.style.transform = f.lift ? `translateY(${f.lift}px)` : "";
    }
    if (bar.current) {
      bar.current.style.transform = `scaleX(${f.bar})`;
      bar.current.style.opacity = String(f.barFade);
    }
    drawField();
  }, [drawField]);

  /** At rest the underline keeps its shimmer, like the field around it: the field's 30 fps cap,
   *  paused while the window is hidden, one still frame for reduced motion. Only time moves the
   *  drawing; the canvas sits in the document, so nothing follows the scroll. */
  const rest = useCallback((kindNow: LineKind) => {
    cancelAnimationFrame(raf.current);
    anim.current.phase = "rest";
    const still = stillMotion();
    paint(lineRest(kindNow), still ? 0 : performance.now() / 1000);
    if (kindNow !== "field" || still || document.hidden) return;
    let last = performance.now();
    const step = (now: number) => {
      if (document.hidden) return;
      if (now - last >= FIELD_FRAME_MS - 2) {
        last = now;
        anim.current.t = now / 1000;
        drawField();
      }
      raf.current = requestAnimationFrame(step);
    };
    raf.current = requestAnimationFrame(step);
  }, [paint, drawField]);

  const run = useCallback((next: LinePhase, kindNow: LineKind) => {
    const a = anim.current;
    a.phase = next;
    cancelAnimationFrame(raf.current);
    const start = performance.now();
    const still = stillMotion();
    const total = lineDuration(kindNow, next, still);
    const step = (now: number) => {
      const ms = now - start;
      paint(lineFrameAt(kindNow, next, ms, still), now / 1000);
      if (ms < total) { raf.current = requestAnimationFrame(step); return; }
      if (next === "out") {
        setLine((l) => { if (l?.dev) clearStarLineDev(); return null; });
        return;
      }
      rest(kindNow);
    };
    step(start);
  }, [paint, rest]);

  // The canvas takes the line's size (sizes only; where it sits is CSS, inside the wrapper).
  const fit = useCallback(() => {
    const c = canvas.current, s = strip.current;
    if (!c || !s) return;
    const k = look.current;
    k.dpr = Math.max(1, Math.min(3, window.devicePixelRatio || 1));
    k.w = s.offsetWidth;
    k.h = s.offsetHeight || HEIGHT;
    const size = drawingSize(k.w, k.h);
    c.style.left = `${-PAD_X}px`;
    c.style.top = `${-PAD_TOP}px`;
    c.style.width = `${size.w}px`;
    c.style.height = `${size.h}px`;
    c.width = Math.max(1, Math.round(size.w * k.dpr));
    c.height = Math.max(1, Math.round(size.h * k.dpr));
  }, []);

  // A line on screen: the entrance once per session and version, later Home visits at rest.
  useLayoutEffect(() => {
    if (!line) return;
    const css = getComputedStyle(document.documentElement);
    look.current.rgb = css.getPropertyValue("--hint-accent-rgb").trim() || "159 117 255";
    look.current.panel = css.getPropertyValue("--skin-panel").trim() || css.getPropertyValue("--bg").trim() || "#0b0b0b";
    fit();
    if (claimEntrance(line.version)) run("in", line.kind);
    else rest(line.kind);
    return () => cancelAnimationFrame(raf.current);
  }, [line, run, rest, fit]);

  // Back from hidden (minimised, other desktop): the resting shimmer picks up again.
  useEffect(() => {
    if (!line || line.kind !== "field") return;
    const back = () => { if (!document.hidden && anim.current.phase === "rest") rest(line.kind); };
    document.addEventListener("visibilitychange", back);
    return () => document.removeEventListener("visibilitychange", back);
  }, [line, rest]);

  // A new width (window size, sidebar) redraws the drawing at its new size.
  useEffect(() => {
    const s = strip.current;
    if (!line || line.kind !== "field" || !s) return;
    const ro = new ResizeObserver(() => { fit(); drawField(); });
    ro.observe(s);
    return () => ro.disconnect();
  }, [line, fit, drawField]);

  useEffect(() => () => cancelAnimationFrame(raf.current), []);

  if (!line) return null;

  const answer = (starred: boolean) => {
    if (anim.current.phase === "out") return;
    if (starred) void api.openUrl(REPO_URL).catch(() => {});
    if (!line.dev) void api.starAskAnswer(starred).catch(() => {});
    run("out", line.kind);
  };

  return (
    <div ref={wrap} className="sl-wrap">
      {line.kind === "field" && <canvas ref={canvas} className="sl-glyphs" aria-hidden="true" />}
      <div ref={strip} className={`sl-strip sl-${line.kind}`} role="status">
        <span ref={surface} className="sl-surface" />
        {line.kind === "plain" && <span ref={bar} className="sl-bar" />}
        <span ref={(el) => { parts.current[0] = el; }} className="sl-gh">
          <GitHubMark size={16} />
          <span className="sl-badge"><Star size={9} strokeWidth={2} fill="currentColor" aria-hidden="true" /></span>
        </span>
        <span ref={(el) => { parts.current[1] = el; }} className="sl-text">
          <span>Updated to {line.version}.</span> Enjoying Spechy?
        </span>
        <span ref={(el) => { parts.current[2] = el; }} className="sl-acts">
          <button type="button" className="ch-btn ch-quiet" onClick={() => answer(false)}>Not now</button>
          <button type="button" className="ch-btn ch-hero sl-hero" onClick={() => answer(true)}>
            <Star size={14} strokeWidth={2.2} aria-hidden="true" />
            Star on GitHub
            <span className="sl-ext"><ArrowUpRight size={13} strokeWidth={2.2} aria-hidden="true" /></span>
          </button>
        </span>
      </div>
    </div>
  );
}
