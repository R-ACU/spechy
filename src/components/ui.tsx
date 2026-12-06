// Shared primitives used by every view. Styles live in src/styles.css (.btn, .toggle, .listbox, .dialog, ...).
import { Fragment, useEffect, useId, useLayoutEffect, useRef, useState, type CSSProperties, type ReactNode, type RefObject } from "react";
import { createPortal } from "react-dom";
import { Check, ChevronDown, X } from "lucide-react";

export function Button({ variant = "primary", size, className = "", ...rest }: React.ButtonHTMLAttributes<HTMLButtonElement> & { variant?: "primary" | "secondary" | "ghost" | "danger"; size?: "sm" }) {
  return <button className={`btn btn-${variant} ${size === "sm" ? "btn-sm" : ""} ${className}`} {...rest} />;
}

export function IconButton({ label, className = "", ...rest }: React.ButtonHTMLAttributes<HTMLButtonElement> & { label: string }) {
  return <button className={`icon-btn ${className}`} aria-label={label} title={label} {...rest} />;
}

export function Toggle({ on, onChange, disabled, label }: { on: boolean; onChange: (v: boolean) => void; disabled?: boolean; label?: string }) {
  return <button type="button" role="switch" aria-checked={on} aria-label={label} disabled={disabled} className={`toggle ${on ? "on" : ""}`} onClick={() => onChange(!on)} />;
}

export function Tabs<T extends string>({ value, onChange, items, tools }: { value: T; onChange: (v: T) => void; items: { id: T; label: string }[]; tools?: ReactNode }) {
  return (
    <div className="tabs" role="tablist">
      {items.map((t) => (
        <button key={t.id} role="tab" aria-selected={value === t.id} className={`tab ${value === t.id ? "active" : ""}`} onClick={() => onChange(t.id)}>
          {t.label}
        </button>
      ))}
      {tools && <div className="tabs-tools">{tools}</div>}
    </div>
  );
}

/** Gap between the anchor and its popup, and the minimum distance to the window edge. */
const POP_GAP = 6;
const POP_EDGE = 8;

/**
 * Places a dropdown popup (rendered through a portal into <body>) with position: fixed next to its
 * anchor. It opens on the side with room (below first), never leaves the window and caps its height
 * at the free space, so opening it can never grow a scroll container or add a scrollbar.
 * `cap` is the tallest the popup may get, `natural` (optional) a fixed preferred height; otherwise the
 * popup's own content height is measured. `width`: "anchor" = as wide as the anchor, "content" = at
 * least the anchor, wider when the options need it, a number = that many pixels aligned to `align`.
 */
export function usePopover(open: boolean, anchor: RefObject<HTMLElement | null>, popup: RefObject<HTMLElement | null>, opts: { cap: number; natural?: number; width?: "anchor" | "content" | number; align?: "left" | "right" }): CSSProperties {
  const [style, setStyle] = useState<CSSProperties>({ position: "fixed", visibility: "hidden", top: 0, left: 0 });
  const { cap, natural, width = "anchor", align = "left" } = opts;

  useLayoutEffect(() => {
    if (!open) { setStyle({ position: "fixed", visibility: "hidden", top: 0, left: 0 }); return; }
    const place = () => {
      const a = anchor.current, m = popup.current;
      if (!a || !m) return;
      const r = a.getBoundingClientRect();
      const vw = document.documentElement.clientWidth, vh = document.documentElement.clientHeight;
      const below = vh - r.bottom - POP_GAP - POP_EDGE;
      const above = r.top - POP_GAP - POP_EDGE;
      const want = Math.min(cap, natural ?? m.scrollHeight + (m.offsetHeight - m.clientHeight));
      const down = want <= below || below >= above;
      const maxHeight = Math.max(80, Math.min(cap, down ? below : above));
      const maxWidth = vw - 2 * POP_EDGE;
      const w = typeof width === "number" ? Math.min(width, maxWidth) : width === "anchor" ? Math.min(r.width, maxWidth) : undefined;
      const minWidth = width === "content" ? Math.min(r.width, maxWidth) : undefined;
      // Real width for the horizontal clamp: fixed widths are known, "content" is measured.
      const realW = w ?? Math.min(maxWidth, Math.max(minWidth ?? 0, m.scrollWidth + (m.offsetWidth - m.clientWidth)));
      let left = align === "right" ? r.right - realW : r.left;
      left = Math.max(POP_EDGE, Math.min(left, vw - POP_EDGE - realW));
      setStyle({
        position: "fixed",
        left,
        ...(down ? { top: r.bottom + POP_GAP } : { bottom: vh - r.top + POP_GAP }),
        maxHeight,
        maxWidth,
        ...(w !== undefined ? { width: w } : { width: "max-content", minWidth }),
      });
    };
    place();
    // Follow the anchor when the page behind scrolls or the window resizes; scrolling inside the popup is ignored.
    const onScroll = (e: Event) => { if (popup.current && e.target instanceof Node && popup.current.contains(e.target)) return; place(); };
    window.addEventListener("resize", place);
    window.addEventListener("scroll", onScroll, true);
    return () => { window.removeEventListener("resize", place); window.removeEventListener("scroll", onScroll, true); };
  }, [open, cap, natural, width, align]);

  return style;
}

/** `icon` sits before the label (also on the button), `disabled` shows the option greyed and not pickable, `divider` draws a line above it. */
export interface ListboxOption { value: string; label: string; hint?: string; icon?: ReactNode; disabled?: boolean; divider?: boolean }

/** Custom dropdown (native <select> renders an unstylable OS list on Windows). Keyboard: Enter/Space open, arrows move, Enter selects, Escape closes.
 *  The list is portalled into <body> and placed by usePopover, so it never overflows the window or shifts the layout.
 *  `menuWidth="content"` lets the list grow wider than the button when its options need it. */
export function Listbox({ value, options, onChange, placeholder = "Select", className = "", menuWidth = "anchor" }: { value: string; options: ListboxOption[]; onChange: (v: string) => void; placeholder?: string; className?: string; menuWidth?: "anchor" | "content" }) {
  const [open, setOpen] = useState(false);
  const [focus, setFocus] = useState(0);
  const ref = useRef<HTMLDivElement>(null);
  const btnRef = useRef<HTMLButtonElement>(null);
  const menuRef = useRef<HTMLDivElement>(null);
  const id = useId();
  const current = options.find((o) => o.value === value);
  const pos = usePopover(open, btnRef, menuRef, { cap: menuWidth === "content" ? 420 : 260, width: menuWidth });

  useEffect(() => {
    if (!open) return;
    const onDoc = (e: MouseEvent) => {
      const t = e.target as Node;
      if (!ref.current?.contains(t) && !menuRef.current?.contains(t)) setOpen(false);
    };
    document.addEventListener("mousedown", onDoc);
    return () => document.removeEventListener("mousedown", onDoc);
  }, [open]);

  // Keep the selected option (on open) and the arrow-key focus in view; mouse hover never scrolls.
  const byKey = useRef(true);
  useEffect(() => {
    if (open && byKey.current) menuRef.current?.querySelector(".listbox-opt.focus, .listbox-opt.selected")?.scrollIntoView({ block: "nearest" });
  }, [open, focus]);

  const openMenu = () => { byKey.current = true; setFocus(Math.max(0, options.findIndex((o) => o.value === value))); setOpen(true); };
  /** Next pickable option from `from` in direction `step`, or `from` when there is none. */
  const step = (from: number, dir: 1 | -1) => {
    for (let i = from + dir; i >= 0 && i < options.length; i += dir) if (!options[i].disabled) return i;
    return from;
  };
  const onKey = (e: React.KeyboardEvent) => {
    if (!open) {
      if (e.key === "Enter" || e.key === " " || e.key === "ArrowDown") { e.preventDefault(); openMenu(); }
      return;
    }
    // Stop here so the settings panel does not close along with the list.
    if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); setOpen(false); }
    else if (e.key === "ArrowDown") { e.preventDefault(); byKey.current = true; setFocus((f) => step(f, 1)); }
    else if (e.key === "ArrowUp") { e.preventDefault(); byKey.current = true; setFocus((f) => step(f, -1)); }
    else if (e.key === "Enter" || e.key === " ") { e.preventDefault(); const o = options[focus]; if (o && !o.disabled) { onChange(o.value); setOpen(false); } }
  };

  return (
    <div className={`listbox ${className}`} ref={ref} onKeyDown={onKey}>
      <button ref={btnRef} type="button" className="listbox-btn" aria-haspopup="listbox" aria-expanded={open} aria-controls={id} onClick={() => (open ? setOpen(false) : openMenu())}>
        <span className="listbox-cur">{current?.icon}{current ? <span className="listbox-cur-text">{current.label}</span> : <span className="faint">{placeholder}</span>}</span>
        <ChevronDown size={16} style={{ flex: "none", color: "var(--text-2)" }} />
      </button>
      {open && createPortal(
        <div className="listbox-menu" role="listbox" id={id} ref={menuRef} style={pos}>
          {options.map((o, i) => (
            <Fragment key={o.value}>
              {o.divider && <div className="listbox-sep" role="separator" />}
              <div role="option" aria-selected={o.value === value} aria-disabled={o.disabled || undefined} data-value={o.value} className={`listbox-opt ${o.value === value ? "selected" : ""} ${i === focus && !o.disabled ? "focus" : ""} ${o.disabled ? "off" : ""}`} onMouseEnter={() => { if (!o.disabled) { byKey.current = false; setFocus(i); } }} onClick={() => { if (o.disabled) return; onChange(o.value); setOpen(false); }}>
                {o.icon ? (
                  <>
                    <span className="listbox-opt-l">{o.icon}{o.label}</span>
                    {o.value === value ? <Check size={14} /> : o.hint && <span className="listbox-opt-hint">{o.hint}</span>}
                  </>
                ) : (
                  <>
                    <span>{o.label}{o.hint && <span className="faint" style={{ marginLeft: 8, fontSize: 12 }}>{o.hint}</span>}</span>
                    {o.value === value && <Check size={14} />}
                  </>
                )}
              </div>
            </Fragment>
          ))}
        </div>,
        document.body,
      )}
    </div>
  );
}

/**
 * Modal dialog. `portal`: rendered into <body>, so no ancestor can capture its `position: fixed`
 * (the glass Settings panel of the field themes has a backdrop-filter, which turns it into the
 * containing block: a dialog inside got clipped to the panel and scrolled with the page). A portalled
 * dialog also owns Escape, so it closes only itself, not Settings behind it.
 */
export function Dialog({ title, onClose, children, width, className = "", portal = false }: { title: string; onClose: () => void; children: ReactNode; width?: number; className?: string; portal?: boolean }) {
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      if (portal) e.stopPropagation();
      onClose();
    };
    document.addEventListener("keydown", onKey, portal);
    return () => document.removeEventListener("keydown", onKey, portal);
  }, [onClose, portal]);
  const body = (
    <div className={`dialog-backdrop ${className}`} onMouseDown={(e) => { if (e.target === e.currentTarget) onClose(); }}>
      <div className="dialog" role="dialog" aria-modal="true" aria-label={title} style={width ? { width } : undefined}>
        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
          <h3>{title}</h3>
          <IconButton label="Close" onClick={onClose} style={{ marginTop: -12 }}><X size={16} /></IconButton>
        </div>
        {children}
      </div>
    </div>
  );
  return portal ? createPortal(body, document.body) : body;
}

/** Small context menu anchored to a button. Renders children as .menu-item buttons.
 *  With `anchor` it is portalled into <body> and placed by usePopover like the Listbox (never past
 *  the window edge, never shifts the layout, opens on the side with room); arrow keys move between
 *  the items. Without `anchor` it sits absolutely under its positioned parent (older menus). */
export function Menu({ open, onClose, children, align = "right", anchor }: { open: boolean; onClose: () => void; children: ReactNode; align?: "left" | "right"; anchor?: RefObject<HTMLElement | null> }) {
  const ref = useRef<HTMLDivElement>(null);
  const pos = usePopover(open && !!anchor, anchor ?? ref, ref, { cap: 320, width: "content", align });
  useEffect(() => {
    if (!open) return;
    const onDoc = (e: MouseEvent) => {
      const t = e.target as Node;
      if (!ref.current?.contains(t) && !anchor?.current?.contains(t)) onClose();
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") { if (anchor) e.stopPropagation(); onClose(); return; }
      if (!anchor || (e.key !== "ArrowDown" && e.key !== "ArrowUp")) return;
      const items = [...(ref.current?.querySelectorAll<HTMLButtonElement>(".menu-item:not(:disabled)") ?? [])];
      if (!items.length) return;
      e.preventDefault();
      const at = items.indexOf(document.activeElement as HTMLButtonElement);
      const next = at < 0 ? (e.key === "ArrowDown" ? 0 : items.length - 1) : (at + (e.key === "ArrowDown" ? 1 : items.length - 1)) % items.length;
      items[next].focus();
    };
    document.addEventListener("mousedown", onDoc);
    // Capture, so Escape closes only the menu and not the settings panel behind it.
    document.addEventListener("keydown", onKey, !!anchor);
    return () => { document.removeEventListener("mousedown", onDoc); document.removeEventListener("keydown", onKey, !!anchor); };
  }, [open, onClose, anchor]);
  if (!open) return null;
  if (anchor) return createPortal(<div ref={ref} className="menu menu-pop" role="menu" style={pos}>{children}</div>, document.body);
  return <div ref={ref} className="menu" style={{ top: "calc(100% + 4px)", [align]: 0 }}>{children}</div>;
}

export function Kbd({ children, className }: { children: ReactNode; className?: string }) {
  return <span className={className ? `kbd ${className}` : "kbd"}>{children}</span>;
}

export function formatTime(ms: number, lang: string = "en"): string {
  return new Date(ms).toLocaleTimeString(lang === "de" ? "de-DE" : "en-US", { hour: "2-digit", minute: "2-digit" });
}

export function dayLabel(ms: number, lang: string = "en"): string {
  const d = new Date(ms); const today = new Date();
  const same = (a: Date, b: Date) => a.getFullYear() === b.getFullYear() && a.getMonth() === b.getMonth() && a.getDate() === b.getDate();
  if (same(d, today)) return lang === "de" ? "HEUTE" : "TODAY";
  const y = new Date(today); y.setDate(today.getDate() - 1);
  if (same(d, y)) return lang === "de" ? "GESTERN" : "YESTERDAY";
  return d.toLocaleDateString(lang === "de" ? "de-DE" : "en-US", { weekday: "long", day: "numeric", month: "long" }).toUpperCase();
}

export function compactNumber(n: number): string {
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(1)}M`;
  if (n >= 10_000) return `${(n / 1000).toFixed(1)}K`;
  return n.toLocaleString("en-US");
}
