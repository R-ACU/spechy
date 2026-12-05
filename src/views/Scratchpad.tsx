// The scratchpad: a free text page. The scratchpad chord (Hotkeys.scratchpad, default
// Ctrl+Win+X) appends every dictation as a new paragraph at the end (pipeline.rs), and an
// open page follows along through the scratchpad event. Typing autosaves after 500 ms.
import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { isTauri } from "@tauri-apps/api/core";
import { Copy, Trash2 } from "lucide-react";
import { api, events } from "../lib/ipc";
import { safeCall } from "../lib/mock";
import { t, useStore } from "../lib/store";
import { Button, Dialog } from "../components/ui";
import { Chord } from "./settings/parts";

const SAVE_DELAY_MS = 500;

function plural(n: number, word: string) {
  return `${n.toLocaleString("en-US")} ${word}${n === 1 ? "" : "s"}`;
}

export default function Scratchpad() {
  const { settings, toast } = useStore();
  const lang = settings.appLanguage;
  const [text, setText] = useState("");
  const [confirmClear, setConfirmClear] = useState(false);
  const area = useRef<HTMLTextAreaElement>(null);
  /** What the page shows right now. */
  const shown = useRef("");
  /** What the database held when the page last heard from it: the base of the next save. */
  const saved = useRef("");
  /** Typed but not confirmed saved yet; a dictation arriving now must not replace it. */
  const dirty = useRef(false);
  /** A dictation arrived while typing was unsaved: read the stored text once the save is in. */
  const refetch = useRef(false);
  const timer = useRef<number | null>(null);
  /** Caret to put back after the backend replaced the text (a dictation landed at the end). */
  const caret = useRef<[number, number] | null>(null);
  const reveal = useRef(false);

  const show = (next: string) => {
    shown.current = next;
    setText(next);
  };

  /** Text from the backend: keeps the caret, and an unfocused page scrolls to the new end. */
  const showStored = (next: string) => {
    const el = area.current;
    if (el && document.activeElement === el) caret.current = [el.selectionStart, el.selectionEnd];
    else reveal.current = next.length > shown.current.length;
    show(next);
  };

  useLayoutEffect(() => {
    const el = area.current;
    if (!el) return;
    if (caret.current) {
      el.setSelectionRange(caret.current[0], caret.current[1]);
      caret.current = null;
    }
    if (reveal.current) {
      el.scrollTop = el.scrollHeight;
      reveal.current = false;
    }
  }, [text]);

  const save = useCallback((next: string) => {
    timer.current = null;
    api.setScratchpad(next, saved.current)
      .then((stored) => {
        saved.current = stored;
        if (shown.current === next) {
          dirty.current = false;
          // A dictation that came in meanwhile was kept at the end.
          if (stored !== next) showStored(stored);
        }
        if (refetch.current && !dirty.current) {
          refetch.current = false;
          void api.getScratchpad().then((latest) => {
            if (dirty.current || latest === shown.current) return;
            saved.current = latest;
            showStored(latest);
          }).catch(() => {});
        }
      })
      .catch((error: unknown) => {
        if (isTauri()) {
          toast({ kind: "error", message: typeof error === "string" ? error : "Could not save the scratchpad." });
        } else {
          // Browser preview: there is no backend, the page is the store.
          saved.current = next;
          if (shown.current === next) dirty.current = false;
        }
      });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [toast]);

  useEffect(() => {
    void safeCall(() => api.getScratchpad(), "scratchpad", "").then((stored) => {
      if (dirty.current) return;
      saved.current = stored;
      show(stored);
    });
    let off: (() => void) | undefined;
    let dead = false;
    events.onScratchpad((stored) => {
      if (dirty.current) {
        refetch.current = true;
        return;
      }
      saved.current = stored;
      showStored(stored);
    })
      .then((f) => { if (dead) f(); else off = f; })
      .catch(() => {});
    // Leaving the page (or closing the window) within the autosave delay still saves.
    const flush = () => {
      if (timer.current === null) return;
      window.clearTimeout(timer.current);
      timer.current = null;
      void api.setScratchpad(shown.current, saved.current).catch(() => {});
    };
    window.addEventListener("pagehide", flush);
    return () => {
      dead = true;
      off?.();
      window.removeEventListener("pagehide", flush);
      flush();
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const edit = (next: string, now = false) => {
    show(next);
    dirty.current = true;
    if (timer.current !== null) window.clearTimeout(timer.current);
    if (now) save(next);
    else timer.current = window.setTimeout(() => save(next), SAVE_DELAY_MS);
  };

  const copyAll = () => {
    api.copyToClipboard(text)
      .then(() => toast({ kind: "success", message: "Scratchpad copied" }))
      .catch(() => {
        if (navigator.clipboard) {
          navigator.clipboard.writeText(text).then(
            () => toast({ kind: "success", message: "Scratchpad copied" }),
            () => toast({ kind: "error", message: "Could not copy the scratchpad" }),
          );
        } else {
          toast({ kind: "error", message: "Could not copy the scratchpad" });
        }
      });
  };

  const words = text.trim() ? text.trim().split(/\s+/).length : 0;
  const empty = !text.trim();

  return (
    <div className="page scr-page">
      <div className="page-head scr-head">
        <h1 className="page-title">{t("Scratchpad", lang)}</h1>
        <div className="head-tools">
          <Button variant="secondary" size="sm" onClick={copyAll} disabled={empty}>
            <Copy size={15} />Copy all
          </Button>
          <Button variant="ghost" size="sm" onClick={() => setConfirmClear(true)} disabled={!text}>
            <Trash2 size={15} />Clear
          </Button>
        </div>
      </div>
      <p className="muted scr-lead">
        <span className="set-hold">Hold <Chord chord={settings.hotkeys.scratchpad} /> and speak.</span>{" "}
        Your words land here instead of the app you are in.
      </p>

      <textarea
        ref={area}
        className="scr-area"
        value={text}
        onChange={(e) => edit(e.target.value)}
        placeholder="Nothing here yet. Dictate with the shortcut above, or just type."
        spellCheck={false}
        aria-label="Scratchpad"
      />

      <div className="scr-foot">
        {plural(words, "word")} &middot; {plural(text.length, "character")}
      </div>

      {confirmClear && (
        <Dialog title="Clear scratchpad" onClose={() => setConfirmClear(false)} width={420}>
          <p className="muted">This removes everything in the scratchpad. It cannot be undone.</p>
          <div className="dialog-actions">
            <Button variant="ghost" onClick={() => setConfirmClear(false)}>Cancel</Button>
            <Button variant="danger" onClick={() => { edit("", true); setConfirmClear(false); }}>Clear</Button>
          </div>
        </Dialog>
      )}
    </div>
  );
}
