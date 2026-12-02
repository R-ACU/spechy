// Settings > Pill: the look of the floating pill, its size and when it shows.
// The style cards show pictures from the native renderer (`pill_styles`), so they never
// drift from the real pill. Moving the size slider or picking a style shows the real pill
// at the bottom of the screen for a moment (`pill_preview`, recording look, no microphone);
// leaving the page ends it. The style list comes from the backend: a new style needs no
// change here.
// Keyboard: arrow keys, Home and End move between cards, Enter or Space applies.
import { useEffect, useRef, useState, type KeyboardEvent } from "react";
import { Check } from "lucide-react";
import { api, type PillStyleCard } from "../../lib/ipc";
import { safeCall, safeVoid } from "../../lib/mock";
import { useStore } from "../../lib/store";
import { Toggle } from "../../components/ui";
import { Group, Row } from "./parts";

const PILL_MIN = 40;
const PILL_MAX = 150;
/** How long the preview pill stays: while the slider is held, after letting go, after a pick. */
const WHILE_HELD_MS = 30_000;
const AFTER_RELEASE_MS = 900;
const AFTER_KEY_MS = 1500;
const AFTER_PICK_MS = 1600;

/** Pictures are drawn once per device pixel ratio and kept: coming back shows them at once. */
let cardCache: { dpr: number; cards: PillStyleCard[] } | null = null;

function useStyleCards() {
  const dpr = Math.min(4, Math.max(1, window.devicePixelRatio || 1));
  const [cards, setCards] = useState<PillStyleCard[] | null>(() => (cardCache?.dpr === dpr ? cardCache.cards : null));
  useEffect(() => {
    if (cards) return;
    let dead = false;
    void safeCall(() => api.pillStyles(dpr), "pillStyles", [] as PillStyleCard[]).then((loaded) => {
      if (loaded.length) cardCache = { dpr, cards: loaded };
      if (!dead) setCards(loaded);
    });
    return () => { dead = true; };
  }, [cards, dpr]);
  return { cards: cards ?? [], dpr };
}

export default function PillSection() {
  const { settings, update } = useStore();
  const updateRef = useRef(update);
  updateRef.current = update;
  const { cards, dpr } = useStyleCards();
  const current = cards.some((c) => c.id === settings.pillStyle) ? settings.pillStyle : "halftone";

  // ---- size: live preview while dragging, saved shortly after the last change
  const [pillScale, setPillScale] = useState(settings.pillScale);
  const pending = useRef<number | null>(null);
  const saveTimer = useRef<number | null>(null);
  const held = useRef(false);
  const grab = useRef<AbortController | null>(null);

  // Follow changes made elsewhere, never while a change of ours is waiting to be saved.
  useEffect(() => { if (pending.current === null) setPillScale(settings.pillScale); }, [settings.pillScale]);

  const save = () => {
    if (saveTimer.current) window.clearTimeout(saveTimer.current);
    saveTimer.current = null;
    const v = pending.current;
    pending.current = null;
    if (v !== null) void updateRef.current({ pillScale: v });
  };

  // Leaving the page: keep what was set and take the preview pill away.
  useEffect(() => () => {
    grab.current?.abort();
    save();
    void safeVoid(() => api.pillPreview(0));
  }, []);

  const onScale = (v: number) => {
    setPillScale(v);
    pending.current = v;
    void safeVoid(() => api.pillPreview(held.current ? WHILE_HELD_MS : AFTER_KEY_MS, v));
    if (saveTimer.current) window.clearTimeout(saveTimer.current);
    saveTimer.current = window.setTimeout(save, 150);
  };

  const onGrab = () => {
    held.current = true;
    void safeVoid(() => api.pillPreview(WHILE_HELD_MS, pillScale));
    // Whichever comes first ends the hold; both listeners go away together.
    grab.current?.abort();
    const done = new AbortController();
    grab.current = done;
    const release = () => {
      done.abort();
      held.current = false;
      void safeVoid(() => api.pillPreview(AFTER_RELEASE_MS));
    };
    window.addEventListener("pointerup", release, { signal: done.signal });
    window.addEventListener("pointercancel", release, { signal: done.signal });
  };

  // ---- style cards
  const [focusIdx, setFocusIdx] = useState(0);
  const gridRef = useRef<HTMLDivElement>(null);
  const cardRefs = useRef<(HTMLButtonElement | null)[]>([]);
  useEffect(() => {
    const i = cards.findIndex((c) => c.id === current);
    if (i >= 0) setFocusIdx(i);
  }, [cards, current]);

  const pick = (id: string) => {
    void safeVoid(() => api.pillPreview(AFTER_PICK_MS, pillScale, id));
    if (id !== settings.pillStyle) void update({ pillStyle: id });
  };

  const move = (to: number) => {
    const i = Math.max(0, Math.min(cards.length - 1, to));
    setFocusIdx(i);
    cardRefs.current[i]?.focus();
  };

  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    const grid = gridRef.current;
    const cols = grid ? Math.max(1, getComputedStyle(grid).gridTemplateColumns.split(" ").filter(Boolean).length) : 1;
    const keys: Record<string, number> = {
      ArrowRight: focusIdx + 1,
      ArrowLeft: focusIdx - 1,
      ArrowDown: focusIdx + cols,
      ArrowUp: focusIdx - cols,
      Home: 0,
      End: cards.length - 1,
    };
    if (!(e.key in keys)) return;
    e.preventDefault();
    const next = keys[e.key];
    if (next >= 0 && next < cards.length) move(next);
  };

  return (
    <>
      <div className="set-group">
        <h3 className="set-group-label">Style</h3>
        <div className="pl-grid th-grid" role="radiogroup" aria-label="Pill style" ref={gridRef} onKeyDown={onKeyDown}>
          {cards.map((c, i) => {
            const selected = c.id === current;
            return (
              <button
                key={c.id}
                ref={(el) => { cardRefs.current[i] = el; }}
                type="button"
                role="radio"
                aria-checked={selected}
                tabIndex={i === focusIdx ? 0 : -1}
                className="th-card"
                onClick={() => { setFocusIdx(i); pick(c.id); }}
                onFocus={() => setFocusIdx(i)}
              >
                <div className="th-preview-wrap pl-stage" aria-hidden="true">
                  {c.image && <img src={c.image} alt="" draggable={false} style={{ width: c.width / dpr }} />}
                </div>
                <div className="th-meta">
                  <div className="th-name-row">
                    <span className="th-name">{c.name}</span>
                    {selected && <Check size={15} strokeWidth={2.2} className="th-check" aria-hidden="true" />}
                  </div>
                  <div className="th-line">{c.line}</div>
                </div>
              </button>
            );
          })}
        </div>
      </div>

      <Group label="Size">
        <Row label="Pill size" sub="Drag to see the pill at the bottom of your screen.">
          <div className="set-slider">
            <input
              type="range"
              className="set-range"
              min={PILL_MIN}
              max={PILL_MAX}
              step={5}
              value={pillScale}
              aria-label="Pill size in percent"
              onPointerDown={onGrab}
              onChange={(e) => onScale(Number(e.target.value))}
            />
            <span className="set-slider-value">{pillScale}%</span>
          </div>
        </Row>
      </Group>

      <Group label="Behavior">
        <Row label="Show pill at all times" sub="Keep a small pill on screen, not only while dictating.">
          <Toggle on={settings.showPillAlways} onChange={(v) => void update({ showPillAlways: v })} />
        </Row>
        <Row label="Live transcript in the pill" sub="Show the words while you speak instead of only the level meter.">
          <Toggle on={settings.liveTranscript} onChange={(v) => void update({ liveTranscript: v })} />
        </Row>
      </Group>
    </>
  );
}
