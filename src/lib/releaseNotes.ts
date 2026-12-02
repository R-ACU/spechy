// "What's new" before an update: the Markdown body of the GitHub release, parsed into a small,
// safe tree (headings, lists, paragraphs; bold, italic, code, links). Nothing from the network is
// ever inserted as HTML: tags are stripped and React escapes every text node. Links keep only
// http(s) targets and open in the browser (components/ReleaseNotes.tsx).

export type Inline =
  | { kind: "text"; text: string }
  | { kind: "strong"; children: Inline[] }
  | { kind: "em"; children: Inline[] }
  | { kind: "code"; text: string }
  | { kind: "link"; href: string; children: Inline[] };

export type Block =
  | { kind: "heading"; level: number; inline: Inline[] }
  | { kind: "list"; items: Inline[][] }
  | { kind: "paragraph"; inline: Inline[] };

/** Sections that make sense on the release page but not inside the app (it updates itself). */
const SKIPPED_SECTION = /^(downloads?|install(ation|ing)?|checksums?|sha-?256(sums)?|assets)\b/i;
/** A first heading that only repeats the label the app shows anyway. */
const REDUNDANT_TITLE = /^(what'?s new|release notes|changelog|changes)( in .*)?$/i;
/** GitHub's generated footer, e.g. "**Full Changelog**: https://github.com/.../compare/a...b". */
const FULL_CHANGELOG = /^\W*full changelog\b/i;

const MAX_INPUT = 20_000;

function safeHref(url: string): string | null {
  const trimmed = url.trim();
  if (!/^https?:\/\/[^\s]+$/i.test(trimmed)) return null;
  try {
    const parsed = new URL(trimmed);
    return parsed.protocol === "https:" || parsed.protocol === "http:" ? parsed.href : null;
  } catch {
    return null;
  }
}

function pushText(out: Inline[], text: string) {
  if (!text) return;
  const last = out[out.length - 1];
  if (last && last.kind === "text") last.text += text;
  else out.push({ kind: "text", text });
}

/** Inline Markdown: `code`, **bold**, __bold__, *italic*, [text](url), bare https links, \escapes. */
export function parseInline(source: string, allowLinks = true): Inline[] {
  const out: Inline[] = [];
  let i = 0;
  let plain = "";
  const flush = () => { pushText(out, plain); plain = ""; };
  while (i < source.length) {
    const rest = source.slice(i);
    const ch = source[i];
    if (ch === "\\" && i + 1 < source.length && /[\\`*_[\]()#+\-.!<>]/.test(source[i + 1])) {
      plain += source[i + 1];
      i += 2;
      continue;
    }
    if (ch === "`") {
      const end = source.indexOf("`", i + 1);
      if (end > i + 1) {
        flush();
        out.push({ kind: "code", text: source.slice(i + 1, end) });
        i = end + 1;
        continue;
      }
    }
    const bold = /^(\*\*|__)(?=\S)([\s\S]*?\S)\1/.exec(rest);
    if (bold) {
      flush();
      out.push({ kind: "strong", children: parseInline(bold[2], allowLinks) });
      i += bold[0].length;
      continue;
    }
    const em = /^\*(?=[^\s*])([^*]*?[^\s*])\*(?!\*)/.exec(rest);
    if (em && !/\w/.test(source[i - 1] ?? "")) {
      flush();
      out.push({ kind: "em", children: parseInline(em[1], allowLinks) });
      i += em[0].length;
      continue;
    }
    if (ch === "[") {
      const link = /^\[([^\]]+)\]\(([^()\s]+)(?:\s+"[^"]*")?\)/.exec(rest);
      if (link) {
        flush();
        const href = allowLinks ? safeHref(link[2]) : null;
        const children = parseInline(link[1], false);
        if (href) out.push({ kind: "link", href, children });
        else for (const child of children) child.kind === "text" ? pushText(out, child.text) : out.push(child);
        i += link[0].length;
        continue;
      }
    }
    if ((ch === "h" || ch === "H") && !/\w/.test(source[i - 1] ?? "")) {
      const bare = /^https?:\/\/[^\s<>()]+[^\s<>().,;:!?'"]/i.exec(rest);
      if (bare) {
        const href = allowLinks ? safeHref(bare[0]) : null;
        flush();
        if (href) out.push({ kind: "link", href, children: [{ kind: "text", text: bare[0] }] });
        else pushText(out, bare[0]);
        i += bare[0].length;
        continue;
      }
    }
    plain += ch;
    i += 1;
  }
  flush();
  return out;
}

/** Removes HTML: comments, script and style blocks with their content, then tags. `<https://...>` autolinks survive as bare links. */
function stripHtml(text: string): string {
  return text
    .replace(/<!--[\s\S]*?(-->|$)/g, "")
    .replace(/<(script|style|iframe|noscript)\b[\s\S]*?(<\/\1\s*>|$)/gi, "")
    .replace(/<(https?:\/\/[^\s<>]+)>/gi, "$1")
    .replace(/<\/?[a-zA-Z][^<>]*>/g, "");
}

/** Parses a release body into blocks. Unknown syntax degrades to plain text, never to markup. */
export function parseReleaseNotes(markdown: string | null | undefined): Block[] {
  if (!markdown) return [];
  const lines = stripHtml(markdown.slice(0, MAX_INPUT).replace(/\r\n?/g, "\n")).split("\n");
  const blocks: Block[] = [];
  let paragraph: string[] = [];
  let list: string[] | null = null;
  let fence = false;
  let skipLevel = 0; // inside a skipped section: its heading level, 0 when none

  const endParagraph = () => {
    const text = paragraph.join(" ").trim();
    paragraph = [];
    if (text && !skipLevel && !FULL_CHANGELOG.test(text)) blocks.push({ kind: "paragraph", inline: parseInline(text) });
  };
  const endList = () => {
    if (list && !skipLevel) {
      const items = list.map((item) => item.trim()).filter(Boolean).map((item) => parseInline(item));
      if (items.length) blocks.push({ kind: "list", items });
    }
    list = null;
  };

  for (const raw of lines) {
    if (/^\s*(```|~~~)/.test(raw)) { endParagraph(); endList(); fence = !fence; continue; }
    if (fence) continue;
    const line = raw.replace(/^\s{0,3}>\s?/, "");
    if (!line.trim()) { endParagraph(); if (list) list.push(""); continue; }
    if (/^\s*([-*_])(\s*\1){2,}\s*$/.test(line)) { endParagraph(); endList(); continue; }

    const heading = /^\s{0,3}(#{1,6})\s+(.*?)\s*#*\s*$/.exec(line);
    if (heading) {
      endParagraph(); endList();
      const level = heading[1].length;
      const text = heading[2].trim();
      if (skipLevel && level > skipLevel) continue;
      skipLevel = SKIPPED_SECTION.test(text) ? level : 0;
      if (!skipLevel && text) blocks.push({ kind: "heading", level, inline: parseInline(text) });
      continue;
    }

    const item = /^\s*(?:[-*+]|\d{1,3}[.)])\s+(.*)$/.exec(line);
    if (item) {
      endParagraph();
      if (!list) list = [];
      // A blank line between items is fine; drop the empty markers it left.
      while (list.length && !list[list.length - 1]) list.pop();
      list.push(item[1]);
      continue;
    }

    if (list && list.length && list[list.length - 1] && /^\s+\S/.test(raw)) {
      list[list.length - 1] += " " + line.trim();
      continue;
    }
    endList();
    paragraph.push(line.trim());
  }
  endParagraph();
  endList();

  const first = blocks[0];
  if (first?.kind === "heading" && REDUNDANT_TITLE.test(plainText(first.inline).trim())) blocks.shift();
  // Headings left without content (everything under them was skipped) go too.
  return blocks.filter((block, index) => {
    if (block.kind !== "heading") return true;
    const next = blocks[index + 1];
    return !!next && (next.kind !== "heading" || next.level > block.level);
  });
}

export function plainText(inline: Inline[]): string {
  return inline.map((node) => (node.kind === "text" || node.kind === "code" ? node.text : plainText(node.children))).join("");
}

/** Cuts at a word boundary and marks the cut with an ellipsis. */
export function clip(text: string, max: number): string {
  const clean = text.replace(/\s+/g, " ").trim();
  if (clean.length <= max) return clean;
  const cut = clean.slice(0, max - 1);
  const space = cut.lastIndexOf(" ");
  return (space > max * 0.5 ? cut.slice(0, space) : cut).replace(/[\s,.;:(]+$/, "") + "…";
}

/**
 * The short form for the bell: an item that starts with a bold lead ("**New installer.** ...")
 * becomes its lead, any other item its first words.
 */
export function itemSummary(item: Inline[], max = 64): string {
  const lead = item[0];
  if (lead?.kind === "strong") {
    const text = plainText(lead.children).trim().replace(/[.,:;]+$/, "");
    if (text) return clip(text, max);
  }
  return clip(plainText(item), max);
}

export interface Highlights { items: string[]; total: number }

/** The first `count` points of the notes (list items, or paragraphs when there is no list). */
export function highlights(blocks: Block[], count = 3): Highlights {
  const items = blocks.flatMap((block) => (block.kind === "list" ? block.items : []));
  const source = items.length ? items : blocks.flatMap((block) => (block.kind === "paragraph" ? [block.inline] : []));
  const summaries = source.map((item) => itemSummary(item)).filter(Boolean);
  return { items: summaries.slice(0, count), total: summaries.length };
}
