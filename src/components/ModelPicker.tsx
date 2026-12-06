// Searchable model dropdown for the provider settings, in the look of the Listbox: same
// surface, radii and rows. Recommended models sit on top with a grey hint, the full
// catalogue is loaded lazily from the backend (api.listModels, cached there for 10 minutes)
// and "Use another model id" takes any id. Never a native <select>.
// Design: _dev/mockups/cleanup-levels (model picker of variant 3).
import { Fragment, useEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Check, ChevronDown, Pencil, RefreshCw, Search } from "lucide-react";
import { api, type ModelInfo, type ModelSource } from "../lib/ipc";
import { MOCK, mockModels } from "../lib/fallback";
import { usePopover } from "./ui";

export interface Recommendation { id: string; note?: string }

type LoadState = "idle" | "loading" | "ready" | "error" | "offline";

/** Nobody answered at all (refused, unreachable, timed out): an expected state for a server
 *  the user runs, not an error worth a red raw message. */
const OFFLINE = /no connection|took too long|timed out|10061|refused/i;

interface Row { id: string; hint?: string }

/** Tallest the menu gets; when there is less room only the list shrinks. */
const MENU_HEIGHT = 372;

export function ModelPicker({
  value,
  onChange,
  source,
  recommended = [],
  placeholder = "Pick a model",
  audioOnly = false,
}: {
  value: string;
  onChange: (id: string) => void;
  source: ModelSource;
  recommended?: Recommendation[];
  placeholder?: string;
  /** Sort audio capable models to the top of the catalogue (transcription pickers). */
  audioOnly?: boolean;
}) {
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const [models, setModels] = useState<ModelInfo[]>([]);
  const [state, setState] = useState<LoadState>("idle");
  const [error, setError] = useState("");
  const [focus, setFocus] = useState(0);
  const [custom, setCustom] = useState<string | null>(null);
  const ref = useRef<HTMLDivElement>(null);
  const btnRef = useRef<HTMLButtonElement>(null);
  const menuRef = useRef<HTMLDivElement>(null);
  const searchRef = useRef<HTMLInputElement>(null);
  const byKey = useRef(false);
  // Portalled into <body> and placed by usePopover: opens on the side with room, never past the
  // window edge. `natural` is the full height, so the side does not depend on the load state.
  const pos = usePopover(open, btnRef, menuRef, { cap: MENU_HEIGHT, natural: MENU_HEIGHT, width: 360, align: "right" });

  const close = () => { setOpen(false); setQuery(""); setCustom(null); setFocus(0); };

  const load = async (refresh: boolean) => {
    setState("loading");
    setError("");
    try {
      setModels(await api.listModels(source, refresh));
      setState("ready");
    } catch (raw) {
      // TESTCODE (2026-12-06): the preview can script a backend error per source ("listModels custom_stt"), remove with the ?mock=1 catalogue.
      const scripted = MOCK ? window.__SPECHY_MOCK__?.[`listModels ${source}`] : undefined;
      const e = typeof scripted === "string" ? scripted : raw;
      if (MOCK && scripted === undefined) {
        // TESTCODE (2026-09-13, see fallback.ts): browser preview with ?mock=1 shows a sample catalogue.
        setModels(mockModels(source));
        setState("ready");
        return;
      }
      setError(String(e));
      setState(OFFLINE.test(String(e)) ? "offline" : "error");
    }
  };

  // Fetch once per opening as long as nothing has been loaded yet.
  useEffect(() => {
    if (open && state === "idle") void load(false);
    if (open) setTimeout(() => searchRef.current?.focus(), 0);
  }, [open]);

  // The catalogue belongs to one provider: forget it when the provider changes.
  useEffect(() => {
    setModels([]);
    setState("idle");
    setError("");
  }, [source]);

  useEffect(() => {
    if (!open) return;
    const onDoc = (e: MouseEvent) => {
      const t = e.target as Node;
      if (!ref.current?.contains(t) && !menuRef.current?.contains(t)) close();
    };
    document.addEventListener("mousedown", onDoc);
    return () => document.removeEventListener("mousedown", onDoc);
  }, [open]);

  const q = query.trim().toLowerCase();
  const matches = (id: string, name = "") => !q || id.toLowerCase().includes(q) || name.toLowerCase().includes(q);

  const recRows: Row[] = useMemo(
    () => recommended.filter((r) => matches(r.id)).map((r) => ({ id: r.id, hint: r.note })),
    [recommended, q],
  );
  const allRows: Row[] = useMemo(() => {
    const pinned = new Set(recommended.map((r) => r.id));
    let list = models.filter((m) => !pinned.has(m.id) && matches(m.id, m.name));
    if (audioOnly) list = [...list].sort((a, b) => Number(b.audio) - Number(a.audio));
    return list.map((m) => ({ id: m.id, hint: m.free ? "free" : undefined }));
  }, [models, recommended, q, audioOnly]);

  /** Every row the arrow keys walk through; the last one is "Use another model id". */
  const flat = useMemo(() => [...recRows, ...allRows], [recRows, allRows]);
  const otherIndex = flat.length;

  // Keep the arrow-key focus in view; mouse hover never scrolls.
  useEffect(() => {
    if (open && byKey.current) menuRef.current?.querySelector(".listbox-opt.focus")?.scrollIntoView({ block: "nearest" });
  }, [focus, open]);

  const pick = (id: string) => { onChange(id.trim()); close(); };

  const onKey = (e: React.KeyboardEvent) => {
    if (!open) {
      if (e.key === "Enter" || e.key === " " || e.key === "ArrowDown") { e.preventDefault(); setOpen(true); }
      return;
    }
    // Stop here so the settings panel does not close along with the menu.
    if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); if (custom !== null) setCustom(null); else close(); }
    else if (custom !== null) return;
    else if (e.key === "ArrowDown") { e.preventDefault(); byKey.current = true; setFocus((f) => Math.min(otherIndex, f + 1)); }
    else if (e.key === "ArrowUp") { e.preventDefault(); byKey.current = true; setFocus((f) => Math.max(0, f - 1)); }
    else if (e.key === "Enter") {
      e.preventDefault();
      if (focus === otherIndex) setCustom(value);
      else if (flat[focus]) pick(flat[focus].id);
    }
  };

  const hover = (i: number) => { byKey.current = false; setFocus(i); };

  const row = (r: Row, i: number) => (
    <div
      key={r.id}
      role="option"
      aria-selected={r.id === value}
      className={`listbox-opt ${r.id === value ? "selected" : ""} ${i === focus ? "focus" : ""}`}
      onMouseEnter={() => hover(i)}
      onClick={() => pick(r.id)}
    >
      <span className="mp-opt-id">{r.id}</span>
      {r.id === value ? <Check size={14} /> : r.hint && <span className="listbox-opt-hint">{r.hint}</span>}
    </div>
  );

  const loadedCount = recommended.length + models.filter((m) => !recommended.some((r) => r.id === m.id)).length;

  return (
    <div className="mp" ref={ref} onKeyDown={onKey}>
      <button ref={btnRef} type="button" className="mp-btn" aria-haspopup="listbox" aria-expanded={open} onClick={() => (open ? close() : setOpen(true))}>
        <span className="mp-btn-value">{value || <span className="faint">{placeholder}</span>}</span>
        <ChevronDown size={16} style={{ flex: "none", color: "var(--text-2)" }} />
      </button>

      {open && createPortal(
        <div className="mp-menu" role="listbox" ref={menuRef} style={pos}>
          <div className="mp-search">
            <Search size={15} />
            <input
              ref={searchRef}
              value={query}
              placeholder={state === "ready" && models.length ? `Search ${loadedCount} models` : "Search models"}
              spellCheck={false}
              autoComplete="off"
              aria-label="Search models"
              onChange={(e) => { setQuery(e.target.value); setFocus(0); }}
            />
            <button type="button" className="mp-refresh" aria-label="Refresh" title="Refresh" disabled={state === "loading"} onClick={() => void load(true)}>
              <RefreshCw size={14} className={state === "loading" ? "spin" : undefined} />
            </button>
          </div>
          <div className="listbox-sep" role="separator" />

          <div className="mp-list">
            {recRows.map((r, i) => row(r, i))}
            {(allRows.length > 0 || state !== "ready") && (
              <>
                {recRows.length > 0 && <div className="listbox-sep" role="separator" />}
                <div className="mp-label">All models</div>
              </>
            )}
            {state === "loading" && <div className="mp-msg">Loading models</div>}
            {state === "error" && <div className="mp-msg bad">Could not load models: {error}</div>}
            {state === "offline" && <div className="mp-msg">{source.startsWith("custom") ? "Server not running" : "No connection"}</div>}
            {state === "ready" && !flat.length && <div className="mp-msg">No model matches that search.</div>}
            {allRows.map((r, i) => <Fragment key={r.id}>{row(r, recRows.length + i)}</Fragment>)}
          </div>

          <div className="listbox-sep" role="separator" />
          {custom === null ? (
            <div
              role="option"
              aria-selected={false}
              className={`listbox-opt mp-other ${focus === otherIndex ? "focus" : ""}`}
              onMouseEnter={() => hover(otherIndex)}
              onClick={() => setCustom(value)}
            >
              <Pencil size={14} />Use another model id
            </div>
          ) : (
            <div className="mp-search mp-custom">
              <Pencil size={14} />
              <input
                autoFocus
                value={custom}
                placeholder="Model id, then Enter"
                spellCheck={false}
                aria-label="Model id"
                onChange={(e) => setCustom(e.target.value)}
                onKeyDown={(e) => { if (e.key === "Enter") { e.preventDefault(); if (custom.trim()) pick(custom); } }}
              />
            </div>
          )}
        </div>,
        document.body,
      )}
    </div>
  );
}
