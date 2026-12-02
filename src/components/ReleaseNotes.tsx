// Renders parsed release notes (lib/releaseNotes.ts) as plain React elements: no innerHTML, every
// text node escaped by React. Links open in the default browser, never inside the app window.
import { Fragment, type MouseEvent, type ReactNode } from "react";
import { api } from "../lib/ipc";
import type { Block, Inline } from "../lib/releaseNotes";

function openLink(event: MouseEvent<HTMLAnchorElement>, href: string) {
  event.preventDefault();
  void api.openUrl(href).catch(() => {});
}

function renderInline(nodes: Inline[]): ReactNode {
  return nodes.map((node, index) => {
    switch (node.kind) {
      case "text": return <Fragment key={index}>{node.text}</Fragment>;
      case "strong": return <strong key={index}>{renderInline(node.children)}</strong>;
      case "em": return <em key={index}>{renderInline(node.children)}</em>;
      case "code": return <code key={index} className="rn-code">{node.text}</code>;
      case "link": return <a key={index} className="rn-link" href={node.href} title={node.href} rel="noreferrer"
        onClick={(event) => openLink(event, node.href)} onAuxClick={(event) => event.preventDefault()}>{renderInline(node.children)}</a>;
    }
  });
}

/** The full notes, shown in Help > Updates above the Update now button. */
export function ReleaseNotes({ blocks, version }: { blocks: Block[]; version: string }) {
  if (!blocks.length) return null;
  return <div className="rn" aria-label={`What's new in Spechy ${version}`}>
    <div className="rn-label">What's new in {version}</div>
    {blocks.map((block, index) => {
      if (block.kind === "heading") return <h3 key={index} className={`rn-heading ${block.level > 2 ? "minor" : ""}`}>{renderInline(block.inline)}</h3>;
      if (block.kind === "list") return <ul key={index} className="rn-list">
        {block.items.map((item, i) => <li key={i}>{renderInline(item)}</li>)}
      </ul>;
      return <p key={index} className="rn-paragraph">{renderInline(block.inline)}</p>;
    })}
  </div>;
}
