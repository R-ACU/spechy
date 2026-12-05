// GitHub star line on Home: motion timeline, session entrance, Developer channel, and its own
// glyphs (sweep and underline, drawn in the document, never on the global field). Run: npm test. The rule itself (fresh install,
// existing install, same version, updated, Not now, max two, Star ends it) is tested in Rust
// (src-tauri/src/star_ask.rs).
import { test } from "node:test";
import assert from "node:assert/strict";
import {
  claimEntrance, clearStarLineDev, devStarLine, lineDuration, lineFrameAt, lineRest, onStarLineDev, REPO_URL, showStarLineDev,
} from "../src/lib/starLine";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { fieldHighlights, isLit, setFieldHighlight, type FieldHighlight } from "../src/themes/fieldHighlight";
import { cellValue, drawingSize, PAD_TOP, PAD_X, sweepValue, underlineValue } from "../src/lib/starLineGlyphs";
import { GLYPH_CELL } from "../src/themes/fieldLook";
import { defaultSettings } from "../src/lib/fallback";

test("field: the sweep runs first, then the surface resolves, the text rises, the underline stays", () => {
  const at = (ms: number) => lineFrameAt("field", "in", ms, false);
  assert.deepEqual([at(0).sweep, at(0).surface, at(0).content, at(0).underline], [0, 0, 0, 0]);
  const mid = at(320);
  assert.ok(mid.sweep > 0.3 && mid.sweep < 0.7 && mid.surface === 0 && mid.content === 0, "mid sweep");
  assert.ok(at(700).sweep === 1 && at(700).surface > 0 && at(700).content === 0, "resolving");
  assert.deepEqual(at(lineDuration("field", "in", false)), lineRest("field"));
  assert.equal(lineRest("field").underline, 1, "the glyph underline stays at rest");
  assert.equal(lineRest("field").bar, 0, "no bar over a field");
});

test("field: leaving runs it backwards and then gives the space back", () => {
  const out = (ms: number) => lineFrameAt("field", "out", ms, false);
  assert.ok(out(200).content === 0 && out(200).surface > 0 && out(200).sweep === 1);
  assert.ok(out(600).underline === 0 && out(600).sweep < 1 && out(600).collapse === 0);
  const end = out(lineDuration("field", "out", false));
  assert.deepEqual([end.sweep, end.underline, end.surface, end.content, end.collapse], [0, 0, 0, 0, 1]);
});

test("plain themes: a thin purple bar fills, no field involved", () => {
  for (const ms of [0, 200, 500, 900]) {
    const f = lineFrameAt("plain", "in", ms, false);
    assert.equal(f.sweep + f.underline, 0);
  }
  assert.equal(lineFrameAt("plain", "in", 200, false).bar, 0, "the bar starts after the line");
  assert.ok(lineFrameAt("plain", "in", 550, false).bar > 0.3);
  assert.deepEqual(lineFrameAt("plain", "in", 900, false), lineRest("plain"));
  assert.equal(lineFrameAt("plain", "out", lineDuration("plain", "out", false), false).collapse, 1);
});

test("reduced motion: a plain fade and the rest state of the field at once", () => {
  assert.equal(lineFrameAt("field", "in", 0, true).sweep, 1);
  assert.equal(lineFrameAt("field", "in", 0, true).content, 0);
  assert.equal(lineFrameAt("field", "in", 200, true).content, 1);
  const gone = lineFrameAt("field", "out", 180, true);
  assert.deepEqual([gone.sweep, gone.content, gone.collapse], [0, 0, 1]);
});

test("the entrance plays once per session and version; the Developer line plays it again", () => {
  assert.equal(claimEntrance("9.9.1"), true);
  assert.equal(claimEntrance("9.9.1"), false, "a later Home visit shows it at rest");
  let heard = 0;
  const off = onStarLineDev(() => { heard += 1; });
  showStarLineDev("9.9.1");
  assert.equal(devStarLine(), "9.9.1");
  assert.equal(claimEntrance("9.9.1"), true, "dev replays the entrance");
  clearStarLineDev();
  assert.equal(devStarLine(), null);
  off();
  assert.equal(heard, 2);
});

test("the button goes to the public repo, no star count, nothing asked on a fresh install", () => {
  assert.equal(REPO_URL, "https://github.com/R-ACU/spechy");
  assert.deepEqual(defaultSettings.starAsk, { pending: null, asked: 0, ended: false });
  assert.equal(defaultSettings.lastRunVersion, null);
});

test("field highlights are keyed, and only for things that stay put (the close hint)", () => {
  const hint = (ripple: number): FieldHighlight => ({ kind: "condense", cx: 1259, cy: 24, clear: { l: 1240, t: 6, r: 1278, b: 42 }, top: 44, ripple, condense: 0, card: { l: 968, t: 60, r: 1276, b: 180 }, rgb: "159 117 255" });
  setFieldHighlight("close-hint", hint(0.5));
  setFieldHighlight("other", hint(0));
  assert.deepEqual(fieldHighlights().map(isLit), [true, false], "a highlight at zero draws nothing");
  setFieldHighlight("close-hint", null);
  assert.equal(fieldHighlights().length, 1);
  setFieldHighlight("other", null);
  assert.equal(fieldHighlights().length, 0);
});

test("the star line never draws on the global field: it scrolls, the field is fixed", () => {
  const src = readFileSync(join(process.cwd(), "src/components/StarLine.tsx"), "utf8");
  assert.ok(!/fieldHighlight/.test(src), "StarLine must not use the field highlight");
  assert.ok(!/addEventListener\("scroll"/.test(src), "nothing tracked on scroll");
  assert.ok(/className="sl-glyphs"/.test(src), "its glyphs are a canvas inside the line's wrapper");
});

// A 760 x 52 line, as on Home.
const W = 760, H = 52, B = PAD_TOP + H;
const mid = PAD_X + W / 2;

test("glyphs: the drawing fits the page's side padding and the underline row sits right under the line", () => {
  assert.ok(PAD_X <= 32, "never wider than the page's smallest side padding");
  assert.deepEqual(drawingSize(W, H), { w: W + 2 * PAD_X, h: H + PAD_TOP + 18 });
  assert.equal((B + 3) % GLYPH_CELL.h, 0, "the underline row starts on the glyph grid");
  assert.ok(underlineValue(mid, B + 9, W, H, 1, 0) > 0.4, "lit 3 to 15 px under the line");
  assert.equal(underlineValue(mid, B + 1, W, H, 1, 0), 0, "not glued to the line");
  assert.equal(underlineValue(mid, B + 16, W, H, 1, 0), 0, "one row only");
  assert.equal(underlineValue(mid, PAD_TOP + 20, W, H, 1, 0), 0, "nothing inside the line at rest");
});

test("glyphs: the underline fades out at both ends and is gone without its driver", () => {
  assert.equal(underlineValue(PAD_X, B + 9, W, H, 1, 0), 0);
  assert.equal(underlineValue(PAD_X + W, B + 9, W, H, 1, 0), 0);
  assert.ok(underlineValue(PAD_X + 20, B + 9, W, H, 1, 0) < underlineValue(mid, B + 9, W, H, 1, 0));
  assert.equal(underlineValue(mid, B + 9, W, H, 0, 0), 0);
});

test("glyphs: the sweep fills the line behind its front and leaves nothing at rest", () => {
  const y = PAD_TOP + H / 2;
  assert.ok(sweepValue(PAD_X + 100, y, W, H, 0.5, 0) >= 0.74, "dense behind the front");
  assert.equal(sweepValue(PAD_X + W - 60, y, W, H, 0.5, 0), 0, "ahead of the front: nothing yet");
  assert.equal(sweepValue(PAD_X + 100, PAD_TOP - 20, W, H, 0.5, 0), 0, "never above the line");
  const front = PAD_X - 40 + 0.5 * (W + 80);
  assert.equal(sweepValue(front, PAD_TOP - 6, W, H, 0.5, 0), 0.95, "the front reaches just over the line");
  // At rest (sweep 0, underline 1) only the underline row is lit.
  for (let py = 0; py < drawingSize(W, H).h; py += 6) {
    const v = cellValue(mid, py, W, H, 0, 1, 0, 0.5);
    assert.equal(v > 0, py >= B + 3 && py < B + 15, `row at ${py}`);
  }
});
