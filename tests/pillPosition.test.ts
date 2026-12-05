// Settings > Pill > Position: the slider value for saved and classic positions. Run: npm test.
import { test } from "node:test";
import assert from "node:assert/strict";
import { classicOffset, rangeForHeight, sliderOffset, MIN_OFFSET } from "../src/lib/pillPosition";
import { defaultSettings } from "../src/lib/fallback";

const range = { min: MIN_OFFSET, max: 520 };

test("settings without a position show the classic place for their size", () => {
  assert.equal(defaultSettings.pillOffset, null);
  assert.equal(sliderOffset(null, 70, range), 34);
  assert.equal(sliderOffset(undefined, 100, range), 48);
  assert.equal(classicOffset(150), 72);
});

test("a saved position ignores the pill size", () => {
  assert.equal(sliderOffset(240, 40, range), 240);
  assert.equal(sliderOffset(240, 150, range), 240);
});

test("the slider stays between the taskbar and the middle", () => {
  assert.equal(sliderOffset(0, 70, range), MIN_OFFSET);
  assert.equal(sliderOffset(5000, 70, range), 520);
  assert.deepEqual(rangeForHeight(1040), { min: MIN_OFFSET, max: 520 });
  assert.deepEqual(rangeForHeight(865.7), { min: MIN_OFFSET, max: 432 });
  assert.deepEqual(rangeForHeight(4), { min: MIN_OFFSET, max: MIN_OFFSET });
  assert.deepEqual(rangeForHeight(Number.NaN), { min: MIN_OFFSET, max: MIN_OFFSET });
});
