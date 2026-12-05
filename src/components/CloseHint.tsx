// "Close the window to free up <N> MB of RAM": a card under the title bar's X, in the hint's own
// purple. In ASCII and Halftone it condenses out of the field (the field draws the purple cells
// itself, see themes/fieldHighlight.ts); every other theme gets a card that scales in from the
// notch tip with a fine purple edge. When it shows is decided by the backend (close_hint.rs): this
// component reports how long the window has been open and away, and asks when focus comes back.
import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { isTauri } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import type { UnlistenFn } from "@tauri-apps/api/event";
import { MemoryStick } from "lucide-react";
import { api, type Phase } from "../lib/ipc";
import { closeMainWindow } from "../lib/closeWindow";
import {
  duration, frameAt, onCloseHintRequest, placeCard, restFrame, REST_MS, windowBusy,
  type HintFrame, type HintKind, type HintPhase, type HintRequest, type Placement,
} from "../lib/closeHint";
import { setFieldHighlight } from "../themes/fieldHighlight";
import { themeById } from "../themes/registry";
import { usePreviewTheme } from "../themes/preview";

/** This hint's key in the field highlights. */
const HIGHLIGHT = "close-hint";
const busyPhase = (p: Phase) => p === "recording" || p === "transcribing" || p === "polishing";
const stillMotion = () => window.matchMedia("(prefers-reduced-motion: reduce)").matches;

/** The close button's rect, measured from the title bar (never assumed). */
function closeButtonRect(): DOMRect | null {
  const el = document.querySelector<HTMLElement>(".titlebar .win-close");
  return el ? el.getBoundingClientRect() : null;
}

export default function CloseHint({ phase, theme: saved }: { phase: Phase; theme: string }) {
  const theme = usePreviewTheme() ?? saved;
  const backdrop = themeById(theme)?.backdrop;
  const kind: HintKind = backdrop === "glyph" || backdrop === "dot" ? "field" : "plain";

  const [shown, setShown] = useState<HintRequest | null>(null);
  const [place, setPlace] = useState<Placement | null>(null);

  // Everything the timers and listeners read lives in refs, so they never hold an old value.
  const live = useRef({ kind, grid: backdrop === "dot" ? 9 : 8, busy: busyPhase(phase) });
  live.current = { kind, grid: backdrop === "dot" ? 9 : 8, busy: busyPhase(phase) };
  const req = useRef<HintRequest | null>(null);
  const spot = useRef<Placement | null>(null);
  const anim = useRef<{ phase: HintPhase | "rest"; start: number; kind: HintKind; rgb: string }>({ phase: "in", start: 0, kind, rgb: "" });
  const raf = useRef(0);
  const restTimer = useRef(0);
  const hovered = useRef(false);

  const card = useRef<HTMLDivElement>(null);
  const surface = useRef<HTMLSpanElement>(null);
  const notch = useRef<HTMLSpanElement>(null);
  const row = useRef<HTMLDivElement>(null);
  const acts = useRef<HTMLDivElement>(null);
  const count = useRef<HTMLSpanElement>(null);

  const measure = useCallback((): Placement | null => {
    const r = closeButtonRect();
    return r ? placeCard({ left: r.left, top: r.top, right: r.right, bottom: r.bottom }, window.innerWidth, live.current.grid) : null;
  }, []);

  /** Paint one frame into the card and the field. */
  const paint = useCallback((f: HintFrame) => {
    const c = card.current, p = spot.current, mb = req.current?.mb ?? 0;
    if (!c || !p) return;
    c.style.opacity = String(f.card);
    c.style.transform = f.cardY || f.scale !== 1 ? `translateY(${f.cardY}px) scale(${f.scale})` : "";
    for (const el of [surface.current, notch.current]) if (el) el.style.opacity = String(f.surface);
    for (const el of [row.current, acts.current]) {
      if (!el) continue;
      el.style.opacity = String(f.content);
      el.style.transform = f.lift ? `translateY(${f.lift}px)` : "";
    }
    if (count.current) count.current.textContent = String(Math.round(mb * f.count));
    if (anim.current.kind !== "field") return;
    const r = closeButtonRect();
    if (!r) return;
    setFieldHighlight(HIGHLIGHT, {
      kind: "condense",
      cx: (r.left + r.right) / 2,
      cy: (r.top + r.bottom) / 2,
      clear: { l: r.left - 2, t: r.top - 2, r: r.right + 2, b: r.bottom + 2 },
      top: r.bottom + 4,
      ripple: f.ripple,
      condense: f.condense,
      card: { l: p.left, t: p.top, r: p.left + p.width, b: p.top + p.height },
      rgb: anim.current.rgb,
    });
  }, []);

  const finish = useCallback(() => {
    cancelAnimationFrame(raf.current);
    window.clearTimeout(restTimer.current);
    setFieldHighlight(HIGHLIGHT, null);
    req.current = null;
    spot.current = null;
    setShown(null);
    setPlace(null);
  }, []);

  const run = useCallback((next: HintPhase) => {
    if (!req.current) return;
    const a = anim.current;
    a.phase = next;
    a.start = performance.now();
    cancelAnimationFrame(raf.current);
    window.clearTimeout(restTimer.current);
    const still = stillMotion();
    const total = duration(a.kind, next, still);
    const step = (now: number) => {
      const ms = now - a.start;
      paint(frameAt(a.kind, next, ms, still));
      if (ms < total) { raf.current = requestAnimationFrame(step); return; }
      if (next === "out") { finish(); return; }
      a.phase = "rest";
      paint(restFrame(a.kind));
      // Ignored: it dissolves after a while, but never while the pointer rests on it.
      const wait = (ms: number) => {
        restTimer.current = window.setTimeout(() => (hovered.current ? wait(2000) : run("out")), ms);
      };
      wait(REST_MS);
    };
    step(a.start);
  }, [paint, finish]);

  const show = useCallback((r: HintRequest) => {
    if (req.current) return;
    const p = measure();
    if (!p) return;
    req.current = r;
    spot.current = p;
    anim.current.kind = live.current.kind;
    anim.current.rgb = getComputedStyle(document.documentElement).getPropertyValue("--hint-accent-rgb").trim() || "159 117 255";
    setPlace(p);
    setShown(r);
  }, [measure]);

  // A new hint: its first frame is painted before the browser shows it, then the entrance runs.
  useLayoutEffect(() => {
    if (shown) run("in");
  }, [shown, run]);

  // It leaves on its own when something else takes the window: a dictation, a dialog, a game round.
  useEffect(() => {
    if (!shown) return;
    const check = () => {
      if (anim.current.phase !== "out" && (live.current.busy || windowBusy())) run("out");
    };
    check();
    const t = window.setInterval(check, 500);
    return () => window.clearInterval(t);
  }, [shown, phase, run]);

  // The card moves with the X when the window changes size.
  useEffect(() => {
    if (!shown) return;
    const onResize = () => {
      const p = measure();
      if (!p) return;
      spot.current = p;
      setPlace(p);
      if (anim.current.phase === "rest") paint(restFrame(anim.current.kind));
    };
    window.addEventListener("resize", onResize);
    return () => window.removeEventListener("resize", onResize);
  }, [shown, measure, paint]);

  useEffect(() => () => {
    setFieldHighlight(HIGHLIGHT, null);
    window.clearTimeout(restTimer.current);
    cancelAnimationFrame(raf.current);
  }, []);

  // Settings > Developer asks through the request channel.
  useEffect(() => onCloseHintRequest(show), [show]);

  // When it shows: the window was open and not minimized for 10 minutes in one go, the user was
  // in another app for at least a minute, and focus comes back. The backend decides and counts.
  useEffect(() => {
    if (!isTauri()) return;
    const w = getCurrentWindow();
    let openSince: number | null = null;
    let awaySince: number | null = null;
    let dead = false;
    const refresh = async () => {
      try {
        const [visible, minimized] = await Promise.all([w.isVisible(), w.isMinimized()]);
        if (dead) return;
        if (!visible || minimized) openSince = null;
        else if (openSince === null) openSince = Date.now();
      } catch { /* the window is going away */ }
    };
    const onFocus = async (focused: boolean) => {
      await refresh();
      if (dead) return;
      if (!focused) { awaySince = Date.now(); return; }
      const away = awaySince;
      awaySince = null;
      if (away === null || openSince === null || req.current) return;
      const now = Date.now();
      try {
        const mb = await api.closeHintOffer(now - openSince, now - away, live.current.busy || windowBusy());
        if (!dead && mb != null) show({ mb, dev: false });
      } catch { /* a backend without the command */ }
    };
    const offs: Promise<UnlistenFn>[] = [
      w.onFocusChanged(({ payload }) => { void onFocus(payload); }),
      w.onResized(() => { void refresh(); }),
    ];
    void refresh();
    const poll = window.setInterval(() => { void refresh(); }, 60_000);
    return () => {
      dead = true;
      window.clearInterval(poll);
      for (const off of offs) void off.then((f) => f()).catch(() => {});
    };
  }, [show]);

  if (!shown || !place) return null;

  const gotIt = () => {
    if (!shown.dev) void api.closeHintEnd().catch(() => {});
    run("out");
  };
  const closeNow = async () => {
    if (!shown.dev) await api.closeHintEnd().catch(() => {});
    closeMainWindow();
    // Without a window to destroy (browser preview) it simply leaves.
    run("out");
  };

  return (
    <div
      ref={card}
      className={`ch-card ch-${anim.current.kind}`}
      role="status"
      style={{ left: place.left, top: place.top, width: place.width, height: place.height, transformOrigin: `${place.tipX - place.left}px -8px`, opacity: 0 }}
      onPointerEnter={() => { hovered.current = true; }}
      onPointerLeave={() => { hovered.current = false; }}
    >
      <span ref={surface} className="ch-surface" />
      <span ref={notch} className="ch-notch" style={{ right: place.notchRight }} />
      <div ref={row} className="ch-row">
        <span className="ch-chip"><MemoryStick size={20} strokeWidth={1.8} aria-hidden="true" /></span>
        <div>
          <div className="ch-kick">Close the window to free up</div>
          <div className="ch-num">
            <span className="ch-big">
              <span className="ch-count"><span className="ch-count-size" aria-hidden="true">{shown.mb}</span><span ref={count}>0</span></span> MB
            </span>
            <span className="ch-unit">of RAM</span>
          </div>
        </div>
      </div>
      <div ref={acts} className="ch-acts">
        <button type="button" className="ch-btn ch-quiet" onClick={gotIt}>Got it</button>
        <button type="button" className="ch-btn ch-hero" onClick={() => void closeNow()}>Close now</button>
      </div>
    </div>
  );
}
