// Settings > Sidebar: which pages can be switched off and how the stored list changes. Run: npm test.
import { test } from "node:test";
import assert from "node:assert/strict";
import { HIDEABLE, isHidden, NAV_BOTTOM, NAV_MAIN, withVisibility } from "../src/lib/nav";
import { defaultSettings } from "../src/lib/fallback";

test("every page but Home and Settings can be switched off, Scratchpad after Snippets", () => {
  assert.deepEqual(HIDEABLE.map((e) => e.id), ["insights", "dictionary", "snippets", "scratchpad", "style", "games", "help"]);
  const main = NAV_MAIN.map((e) => e.id);
  assert.equal(main.indexOf("scratchpad"), main.indexOf("snippets") + 1);
  assert.deepEqual(NAV_BOTTOM.map((e) => e.id), ["settings", "help"]);
});

test("a fresh install and older settings show every page", () => {
  assert.deepEqual(defaultSettings.sidebarHidden, []);
  for (const e of [...NAV_MAIN, ...NAV_BOTTOM]) {
    assert.equal(isHidden(defaultSettings.sidebarHidden, e.id), false);
    assert.equal(isHidden(undefined, e.id), false, "a settings file without the list");
  }
});

test("Home and Settings stay whatever is stored", () => {
  assert.equal(isHidden(["home", "settings", "style"], "home"), false);
  assert.equal(isHidden(["home", "settings", "style"], "settings"), false);
  assert.equal(isHidden(["home", "settings", "style"], "style"), true);
});

test("switching keeps sidebar order, drops duplicates and unknown ids", () => {
  let hidden = withVisibility([], "games", false);
  hidden = withVisibility(hidden, "style", false);
  hidden = withVisibility(hidden, "help", false);
  assert.deepEqual(hidden, ["style", "games", "help"]);
  assert.deepEqual(withVisibility(hidden, "style", false), ["style", "games", "help"], "no duplicate");
  assert.deepEqual(withVisibility(hidden, "games", true), ["style", "help"]);
  assert.deepEqual(withVisibility(["nope", "home", "settings", "help"], "insights", false), ["insights", "help"]);
});

test("the scratchpad chord has a default in the browser preview too", () => {
  assert.equal(defaultSettings.hotkeys.scratchpad, "Ctrl+Win+X");
});
