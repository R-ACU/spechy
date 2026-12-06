// Settings > Providers > Cleanup: how much the cleanup may change, as a four-stop slider with
// a live example and what each level touches. Design: _dev/mockups/cleanup-levels, variant 3.
//
// Motion: while dragging the thumb follows the pointer 1:1 (transform only, no React render per
// move); on release it springs into the nearest stop. A click on the rail, a label or an arrow
// key glides there. The example changes word by word: a word that is struck through draws its
// line, new words fade in, removed ones go. Reduced motion: no glide or spring, only fades.
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { Check, Minus } from "lucide-react";
import type { PolishLevel } from "../../lib/ipc";

export const LEVELS: { id: PolishLevel; name: string; desc: string }[] = [
  { id: "off", name: "Off", desc: "Pastes exactly what Whisper heard. Dictionary and snippets still apply." },
  { id: "light", name: "Light", desc: "Punctuation, capitals and filler sounds. Every word stays as heard." },
  { id: "balanced", name: "Balanced", desc: "Also swaps a word Whisper misheard for the one the sentence needs." },
  { id: "thorough", name: "Thorough", desc: "Also drops repeats and smooths sentences. Nothing new is added." },
];

/** What each level touches: the chip is on from that level index upwards. */
const DOES: [string, number][] = [["Punctuation", 1], ["Filler sounds", 1], ["Misheard words", 2], ["Repeats", 3]];

type Look = "plain" | "del" | "ins" | "miss";
/** One word of the example: its look per level (off, light, balanced, thorough), null = not there. `glue` = no space before. */
interface Word { id: string; text: string; at: (Look | null)[]; glue?: boolean }

const P: Look[] = ["plain", "plain", "plain", "plain"];
const HEARD = "um I'll send you the fiber tomorrow tomorrow so you can read it in peace";
const EXAMPLE: Word[] = [
  { id: "um", text: "um", at: ["plain", "del", null, null] },
  { id: "ill", text: "I'll", at: P },
  { id: "send", text: "send", at: P },
  { id: "you", text: "you", at: P },
  { id: "the", text: "the", at: P },
  { id: "fiber", text: "fiber", at: ["miss", "miss", "del", null] },
  { id: "file", text: "file", at: [null, null, "ins", "ins"] },
  { id: "tom1", text: "tomorrow", at: P },
  { id: "tom2", text: "tomorrow", at: ["plain", "plain", "plain", "del"] },
  { id: "comma", text: ",", at: [null, "plain", "plain", "plain"], glue: true },
  ...["so", "you2", "can", "read", "it", "in", "peace"].map((w) => ({ id: w, text: w.replace(/\d$/, ""), at: P })),
  { id: "dot", text: ".", at: [null, "plain", "plain", "plain"], glue: true },
];

const reduced = () => typeof matchMedia === "function" && matchMedia("(prefers-reduced-motion: reduce)").matches;
const LAST = LEVELS.length - 1;

/** Transitions for the thumb and the fill; set inline so dragging can switch them off. */
const GLIDE = "transform 220ms var(--ease-glide)";
// A soft spring: overshoots a few pixels, then settles in the stop.
const SPRING = "transform 360ms cubic-bezier(0.3, 1.45, 0.55, 1)";

export function CleanupLevel({ value, onChange }: { value: PolishLevel; onChange: (v: PolishLevel) => void }) {
  const committed = Math.max(0, LEVELS.findIndex((l) => l.id === value));
  /** The level the slider points at right now (follows a drag before it is saved). */
  const [shown, setShown] = useState(committed);
  const [dragging, setDragging] = useState(false);
  const rail = useRef<HTMLDivElement>(null);
  const thumb = useRef<HTMLDivElement>(null);
  const fill = useRef<HTMLDivElement>(null);
  const width = useRef(0);
  const frac = useRef(committed / LAST);

  /** Move thumb and fill to `f` (0..1) with the given transition ("none" while dragging). */
  const place = (f: number, transition: string) => {
    frac.current = f;
    const t = reduced() ? "none" : transition;
    if (thumb.current) { thumb.current.style.transition = t; thumb.current.style.transform = `translateX(${f * width.current}px)`; }
    if (fill.current) { fill.current.style.transition = t; fill.current.style.transform = `scaleX(${f})`; }
    // Dots light up as the fill reaches them, also mid-drag (no React render per move).
    rail.current?.querySelectorAll(".pv2-cl-stop").forEach((dot, i) => dot.classList.toggle("past", i / LAST <= f + 0.001));
  };

  // Track the rail width; a resize jumps without motion.
  useLayoutEffect(() => {
    const el = rail.current;
    if (!el) return;
    const measure = () => { width.current = el.clientWidth; place(frac.current, "none"); };
    measure();
    const ro = new ResizeObserver(measure);
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  // A level saved elsewhere (or the first load) moves the thumb there.
  useEffect(() => {
    if (dragging) return;
    setShown(committed);
    if (Math.abs(frac.current - committed / LAST) > 0.001) place(committed / LAST, GLIDE);
  }, [committed]);

  const settle = (i: number, transition: string) => {
    place(i / LAST, transition);
    setShown(i);
    if (i !== committed) onChange(LEVELS[i].id);
  };

  const fracAt = (clientX: number) => {
    const r = rail.current!.getBoundingClientRect();
    return Math.max(0, Math.min(1, (clientX - r.left) / r.width));
  };

  const onPointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    if (e.button !== 0) return;
    e.preventDefault();
    const target = e.currentTarget;
    target.focus();
    target.setPointerCapture(e.pointerId);
    const onThumb = thumb.current?.contains(e.target as Node) ?? false;
    // Grabbing the thumb keeps the grab point; anywhere else counts as a click until it moves.
    const offset = onThumb ? frac.current - fracAt(e.clientX) : 0;
    const startX = e.clientX;
    let moved = false;
    const move = (ev: PointerEvent) => {
      if (!moved && Math.abs(ev.clientX - startX) < 3) return;
      if (!moved) { moved = true; setDragging(true); }
      const f = Math.max(0, Math.min(1, fracAt(ev.clientX) + offset));
      place(f, "none");
      const near = Math.round(f * LAST);
      setShown((s) => (s === near ? s : near));
    };
    const up = (ev: PointerEvent) => {
      target.removeEventListener("pointermove", move);
      target.removeEventListener("pointerup", up);
      target.removeEventListener("pointercancel", up);
      setDragging(false);
      if (moved) settle(Math.round(frac.current * LAST), SPRING);
      else if (!onThumb) settle(Math.round(fracAt(ev.clientX) * LAST), GLIDE);
    };
    target.addEventListener("pointermove", move);
    target.addEventListener("pointerup", up);
    target.addEventListener("pointercancel", up);
  };

  const onKeyDown = (e: React.KeyboardEvent) => {
    const next =
      e.key === "ArrowRight" || e.key === "ArrowUp" ? Math.min(LAST, shown + 1)
      : e.key === "ArrowLeft" || e.key === "ArrowDown" ? Math.max(0, shown - 1)
      : e.key === "Home" ? 0
      : e.key === "End" ? LAST
      : null;
    if (next === null) return;
    e.preventDefault();
    if (next !== shown) settle(next, GLIDE);
  };

  // The level shown before this one: words that were not there then fade in.
  const seen = useRef({ shown, before: -1 });
  if (seen.current.shown !== shown) seen.current = { shown, before: seen.current.shown };
  const before = seen.current.before;

  const level = LEVELS[shown];
  return (
    <div className="card pv2-cl">
      <div className="pv2-cl-top">
        <span className="pv2-cl-title">Cleanup</span>
        <span key={level.id} className="pv2-cl-desc">{level.desc}</span>
      </div>

      <div
        className={`pv2-cl-slider ${dragging ? "dragging" : ""}`}
        role="slider"
        tabIndex={0}
        aria-label="Cleanup"
        aria-valuemin={0}
        aria-valuemax={LAST}
        aria-valuenow={shown}
        aria-valuetext={level.name}
        onPointerDown={onPointerDown}
        onKeyDown={onKeyDown}
      >
        <div className="pv2-cl-rail" ref={rail}>
          <div className="pv2-cl-track" />
          <div className="pv2-cl-fill" ref={fill} />
          {LEVELS.map((l, i) => (
            <span key={l.id} className="pv2-cl-stop" style={{ left: `${(i / LAST) * 100}%` }} />
          ))}
          <div className="pv2-cl-thumb" ref={thumb}><span /></div>
        </div>
        <div className="pv2-cl-labels">
          {LEVELS.map((l, i) => (
            <span key={l.id} className={`pv2-cl-lab ${i === shown ? "on" : ""}`} style={{ left: `${(i / LAST) * 100}%` }}>{l.name}</span>
          ))}
        </div>
      </div>

      <div className="pv2-cl-ex">
        <div className="pv2-cl-heard"><span className="pv2-cl-tag">Heard</span>{HEARD}</div>
        <p className="pv2-cl-out" aria-live="polite">
          {EXAMPLE.map((w) => {
            const look = w.at[shown];
            if (!look) return null;
            return (
              <span key={w.id} className={`pv2-cl-w ${look} ${before >= 0 && !w.at[before] ? "enter" : ""}`}>
                {w.glue ? "" : " "}
                <span className="pv2-cl-wt">{w.text}</span>
              </span>
            );
          })}
        </p>
      </div>

      <div className="pv2-cl-does">
        {DOES.map(([label, from]) => {
          const on = shown >= from;
          return (
            <span key={label} className={`pv2-cl-chip ${on ? "on" : ""}`}>
              <span className="pv2-cl-ic" aria-hidden><Check size={13} className="yes" /><Minus size={13} className="no" /></span>
              {label}
              <span className="sr-only">{on ? " (on)" : " (off)"}</span>
            </span>
          );
        })}
      </div>
    </div>
  );
}
