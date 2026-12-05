// The sidebar's pages, shared by the sidebar (components/Sidebar.tsx) and Settings > Sidebar.
// Which pages are switched off lives in the backend settings (`sidebarHidden`, model.rs).
import { BarChart3, BookMarked, CircleHelp, Gamepad2, LayoutGrid, Scissors, Settings, StickyNote, Type } from "lucide-react";
import type { LucideIcon } from "lucide-react";

export interface NavEntry { id: string; label: string; Icon: LucideIcon }

/** The main group, top to bottom. */
export const NAV_MAIN: NavEntry[] = [
  { id: "home", label: "Home", Icon: LayoutGrid },
  { id: "insights", label: "Insights", Icon: BarChart3 },
  { id: "dictionary", label: "Dictionary", Icon: BookMarked },
  { id: "snippets", label: "Snippets", Icon: Scissors },
  { id: "scratchpad", label: "Scratchpad", Icon: StickyNote },
  { id: "style", label: "Style", Icon: Type },
  { id: "games", label: "Games", Icon: Gamepad2 },
];

/** The group at the bottom. */
export const NAV_BOTTOM: NavEntry[] = [
  { id: "settings", label: "Settings", Icon: Settings },
  { id: "help", label: "Help", Icon: CircleHelp },
];

/** Always in the sidebar: Home, and Settings as the way back to switch pages on again. */
export const ALWAYS_SHOWN: readonly string[] = ["home", "settings"];

/** Every page that can be switched off, in sidebar order. */
export const HIDEABLE: NavEntry[] = [...NAV_MAIN, ...NAV_BOTTOM].filter((e) => !ALWAYS_SHOWN.includes(e.id));

/** Whether the sidebar leaves this page out. Home and Settings never, whatever is stored. */
export function isHidden(hidden: readonly string[] | undefined, id: string): boolean {
  return !ALWAYS_SHOWN.includes(id) && !!hidden?.includes(id);
}

/** The stored list after switching `id` on or off: sidebar order, no duplicates, only known pages. */
export function withVisibility(hidden: readonly string[] | undefined, id: string, visible: boolean): string[] {
  const next = new Set(hidden ?? []);
  if (visible) next.delete(id);
  else next.add(id);
  return HIDEABLE.map((e) => e.id).filter((x) => next.has(x));
}
