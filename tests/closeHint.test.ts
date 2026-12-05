// Close-window hint: card and notch geometry, the motion timeline, the busy check. Run: npm test.
// The rule itself (10 min open, 1 min away, 3 times, a day apart, ended) is tested in Rust
// (src-tauri/src/close_hint.rs).
import { test } from "node:test";
import assert from "node:assert/strict";
import { CARD_H, CARD_RADIUS, CARD_W, NOTCH, cubicBezier, duration, frameAt, placeCard, restFrame, windowBusy } from "../src/lib/closeHint";
import { defaultSettings } from "../src/lib/fallback";

/** The title bar's X: 44 x 32, 4 px from the right edge, centred in the 48 px bar. */
const closeButton = (w: number) => ({ left: w - 48, top: 8, right: w - 4, bottom: 40 });

test("the notch tip sits exactly under the X centre, its base on the straight top edge", () => {
  for (const w of [600, 900, 1180, 1280, 1920, 2561]) {
    const x = closeButton(w);
    const p = placeCard(x, w);
    const xc = (x.left + x.right) / 2;
    assert.equal(p.tipX, xc, `${w}: tip on the X centre`);
    // The square's centre (card right edge - notchRight - side/2) is the X centre too.
    assert.equal(p.left + p.width - p.notchRight - NOTCH / 2, xc);
    const half = NOTCH * Math.SQRT1_2;
    assert.ok(xc + half <= p.left + p.width - CARD_RADIUS, `${w}: base clear of the right corner`);
    assert.ok(xc - half >= p.left + CARD_RADIUS, `${w}: base clear of the left corner`);
    assert.ok(p.left + p.width <= w - 4, `${w}: never closer than 4 px to the edge`);
    assert.equal(p.left % 8, 0, `${w}: left edge on the glyph grid`);
    assert.ok(p.width >= CARD_W - 8 && p.width <= CARD_W + 8, `${w}: about ${CARD_W} wide, ${p.width}`);
    assert.equal(p.height, CARD_H);
  }
});

test("the card keeps clear of every title bar button and their hover areas", () => {
  const w = 1280;
  const x = closeButton(w);
  const p = placeCard(x, w);
  assert.equal(p.top, 60, "as in the mockup: 20 px under the button");
  assert.ok(p.tipY >= x.bottom + 8, `the notch tip stays ${p.tipY - x.bottom} px below the buttons`);
  // Halftone's dot grid is 9 px.
  assert.equal(placeCard(x, w, 9).left % 9, 0);
});

test("a measured button anywhere moves the card with it", () => {
  // A narrower close button or extra padding: the tip still follows the real centre.
  const x = { left: 700, top: 10, right: 736, bottom: 42 };
  const p = placeCard(x, 760);
  assert.equal(p.tipX, 718);
  assert.equal(p.top, 62);
  assert.ok(p.left + p.width <= 756);
});

test("cubic-bezier matches its end points and CSS linear", () => {
  const lin = cubicBezier(0, 0, 1, 1);
  for (const t of [0, 0.25, 0.5, 0.9, 1]) assert.ok(Math.abs(lin(t) - t) < 1e-4, `${t}`);
  const ease = cubicBezier(0.42, 0, 0.58, 1);
  assert.ok(Math.abs(ease(0.5) - 0.5) < 1e-4);
  assert.equal(ease(-1), 0);
  assert.equal(ease(2), 1);
});

test("condense: ripple first, then the cells, then the surface, the text and the count", () => {
  const at = (ms: number) => frameAt("field", "in", ms, false);
  assert.deepEqual([at(0).ripple, at(0).condense, at(0).surface, at(0).content], [0, 0, 0, 0]);
  const mid = at(400);
  assert.ok(mid.ripple > 0.5 && mid.condense < 0.1 && mid.surface === 0, "mid ripple");
  const condensing = at(760);
  assert.ok(condensing.condense > 0.5 && condensing.surface < 0.5 && condensing.content === 0, "mid condense");
  const end = at(duration("field", "in", false));
  assert.deepEqual(end, restFrame("field"));
  // Leaving runs it backwards: text, surface, cells, ripple; the field is clear at the end.
  const out = (ms: number) => frameAt("field", "out", ms, false);
  assert.ok(out(200).content === 0 && out(200).surface > 0.5 && out(200).condense === 1);
  const gone = out(duration("field", "out", false));
  assert.deepEqual([gone.ripple, gone.condense, gone.surface, gone.content], [0, 0, 0, 0]);
});

test("themes without a field scale the card in from the notch and never touch a field", () => {
  const first = frameAt("plain", "in", 0, false);
  assert.ok(first.card === 0 && first.scale < 1 && first.cardY < 0);
  const done = frameAt("plain", "in", duration("plain", "in", false), false);
  assert.deepEqual(done, restFrame("plain"));
  for (const ms of [0, 100, 300, 900]) {
    const f = frameAt("plain", "in", ms, false);
    assert.equal(f.ripple + f.condense, 0);
  }
  assert.equal(frameAt("plain", "out", 180, false).card, 0);
});

test("reduced motion: a plain fade, the field rim at once, no count-up", () => {
  const f = frameAt("field", "in", 0, true);
  assert.equal(f.ripple, 1);
  assert.equal(f.count, 1);
  assert.equal(f.card, 0);
  assert.equal(frameAt("field", "in", 200, true).card, 1);
  assert.equal(frameAt("field", "out", 180, true).ripple, 0);
});

test("dialogs, Settings and a game round count as busy", () => {
  const doc = (hit: string | null) => ({ querySelector: (s: string) => (hit && s.includes(hit) ? {} : null) }) as unknown as Document;
  assert.equal(windowBusy(doc(null)), false);
  for (const sel of [".dialog-backdrop", ".set-backdrop", "[aria-modal='true']", ".gm-stage"]) assert.equal(windowBusy(doc(sel)), true, sel);
});

test("fresh settings have no close hint shown yet", () => {
  assert.deepEqual(defaultSettings.closeHint, { shown: 0, lastShownMs: 0, ended: false });
});
