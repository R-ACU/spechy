// "What's new" before an update: release notes from GitHub are parsed into a safe tree and
// shortened for the bell. Run: npm test.
import { test } from "node:test";
import assert from "node:assert/strict";
import { clip, highlights, itemSummary, parseInline, parseReleaseNotes, plainText, type Block } from "../src/lib/releaseNotes";

const NOTES_0_1_18 = `## What's new

- **ASCII is the new default theme.** Fresh installs start with the animated character field.
- **No more flash of another theme on start.** The window now appears only once your own theme is drawn.
- **Paste your clipboard by voice.** Say "paste clipboard" while dictating.
- **A friendlier onboarding.** The animated theme runs behind it.

## Fixes

- **Updates wait for your dictation.** "Update now" during a dictation no longer shows an error.
- The practice box in the onboarding takes your dictation even when the focus is on a button.

## Download

[Spechy-Setup.exe](https://github.com/R-ACU/spechy/releases/latest/download/Spechy-Setup.exe) for Windows 10 and 11 (x64).
`;

const kinds = (blocks: Block[]) => blocks.map((b) => b.kind);

test("parses headings, lists and paragraphs and drops the redundant title and the Download section", () => {
  const blocks = parseReleaseNotes(NOTES_0_1_18);
  assert.deepEqual(kinds(blocks), ["list", "heading", "list"]);
  const [first, heading, second] = blocks;
  assert.equal(first.kind === "list" && first.items.length, 4);
  assert.equal(heading.kind === "heading" && plainText(heading.inline), "Fixes");
  assert.equal(second.kind === "list" && second.items.length, 2);
  assert.ok(!JSON.stringify(blocks).includes("Spechy-Setup.exe"), "download section is gone");
});

test("inline bold, italic, code and links", () => {
  const nodes = parseInline("**Bold** then *soft* and `main.rs`, see [docs](https://example.com/a?b=1) or https://github.com/R-ACU/spechy.");
  assert.deepEqual(nodes.map((n) => n.kind), ["strong", "text", "em", "text", "code", "text", "link", "text", "link", "text"]);
  const links = nodes.filter((n) => n.kind === "link");
  assert.equal(links[0].kind === "link" && links[0].href, "https://example.com/a?b=1");
  assert.equal(links[1].kind === "link" && links[1].href, "https://github.com/R-ACU/spechy");
  assert.equal(nodes[nodes.length - 1].kind === "text" && (nodes[nodes.length - 1] as { text: string }).text, ".");
});

test("unsafe links become plain text, HTML is stripped, never passed through", () => {
  const nodes = parseInline("[click](javascript:alert(1)) [file](file:///C:/x) [mail](mailto:a@b.c)");
  assert.ok(nodes.every((n) => n.kind !== "link"), JSON.stringify(nodes));
  assert.equal(plainText(nodes), "[click](javascript:alert(1)) file mail");

  const blocks = parseReleaseNotes(`<script>alert("x")</script>\n<img src=x onerror=alert(1)>Hello <b>world</b>\n<!-- hidden\ncomment -->\n- <a href="https://evil.example">item</a>`);
  const json = JSON.stringify(blocks);
  assert.ok(!/[<>]/.test(json), json);
  assert.ok(!json.includes("hidden"));
  assert.equal(plainText((blocks[0] as { inline: never }).inline), "Hello world");
  assert.ok(!json.includes("alert"));
  assert.equal(blocks[1].kind === "list" && plainText(blocks[1].items[0]), "item");
});

test("autolinks in angle brackets survive, Full Changelog footer goes", () => {
  const blocks = parseReleaseNotes("See <https://example.com/x>.\n\n**Full Changelog**: https://github.com/R-ACU/spechy/compare/v0.1.18...v0.1.19");
  assert.equal(blocks.length, 1);
  const p = blocks[0];
  assert.ok(p.kind === "paragraph" && p.inline.some((n) => n.kind === "link" && n.href === "https://example.com/x"));
});

test("list continuation lines, numbered lists, escapes and fences", () => {
  const blocks = parseReleaseNotes("1. First point\n   continues here\n2) Second \\*not italic\\*\n\n```\ncode block\n```\nAfter");
  assert.deepEqual(kinds(blocks), ["list", "paragraph"]);
  const list = blocks[0];
  assert.ok(list.kind === "list");
  assert.equal(plainText(list.items[0]), "First point continues here");
  assert.equal(plainText(list.items[1]), "Second *not italic*");
  assert.ok(!JSON.stringify(blocks).includes("code block"));
});

test("empty, blank and missing notes give nothing", () => {
  assert.deepEqual(parseReleaseNotes(""), []);
  assert.deepEqual(parseReleaseNotes(null), []);
  assert.deepEqual(parseReleaseNotes(undefined), []);
  assert.deepEqual(parseReleaseNotes("  \n\n "), []);
  assert.deepEqual(parseReleaseNotes("## Download\n\n[Setup](https://x.y/Setup.exe)"), []);
  assert.deepEqual(highlights([]), { items: [], total: 0 });
});

test("highlights take the bold lead of the first three points", () => {
  const h = highlights(parseReleaseNotes(NOTES_0_1_18));
  assert.deepEqual(h.items, ["ASCII is the new default theme", "No more flash of another theme on start", "Paste your clipboard by voice"]);
  assert.equal(h.total, 6);
});

test("items without a bold lead are clipped at a word", () => {
  const item = parseInline("The practice box in the onboarding takes your dictation even when the focus is on a button.");
  const short = itemSummary(item, 40);
  assert.ok(short.length <= 40, short);
  assert.ok(short.endsWith("\u2026"));
  assert.equal(short, "The practice box in the onboarding\u2026");
  assert.equal(itemSummary(parseInline("**Hotkeys keep working,** even here")), "Hotkeys keep working");
  assert.equal(clip("short", 10), "short");
});

test("notes without a list fall back to paragraphs", () => {
  const h = highlights(parseReleaseNotes("Small fixes for the pill.\n\nFaster start."), 3);
  assert.deepEqual(h.items, ["Small fixes for the pill.", "Faster start."]);
  assert.equal(h.total, 2);
});

test("a section heading followed by a sub heading stays", () => {
  const blocks = parseReleaseNotes("## New\n### Pill\n- Three styles");
  assert.deepEqual(kinds(blocks), ["heading", "heading", "list"]);
});
