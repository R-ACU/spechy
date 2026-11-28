import { useRef } from "react";
import { AudioLines, BarChart3, BookMarked, CircleHelp, Gamepad2, LayoutGrid, Scissors, Settings, Type } from "lucide-react";
import type { LucideIcon } from "lucide-react";
import { t, useStore } from "../lib/store";
import { useSlidingIndicator } from "../lib/slidingIndicator";

const main: { id: string; label: string; Icon: LucideIcon }[] = [
  { id: "home", label: "Home", Icon: LayoutGrid },
  { id: "insights", label: "Insights", Icon: BarChart3 },
  { id: "dictionary", label: "Dictionary", Icon: BookMarked },
  { id: "snippets", label: "Snippets", Icon: Scissors },
  { id: "style", label: "Style", Icon: Type },
  { id: "games", label: "Games", Icon: Gamepad2 },
];

const bottom: { id: string; label: string; Icon: LucideIcon }[] = [
  { id: "settings", label: "Settings", Icon: Settings },
  { id: "help", label: "Help", Icon: CircleHelp },
];

export default function Sidebar({ collapsed, activeId }: { collapsed: boolean; activeId: string }) {
  const { navigate, settings } = useStore();
  const lang = settings.appLanguage;
  const navRef = useRef<HTMLElement>(null);
  const indicatorRef = useRef<HTMLDivElement>(null);
  useSlidingIndicator(navRef, indicatorRef, ".nav-item.active", activeId);

  const item = ({ id, label, Icon }: { id: string; label: string; Icon: LucideIcon }) => (
    <button
      key={id}
      className={`nav-item ${activeId === id ? "active" : ""}`}
      onClick={() => navigate(id)}
      title={collapsed ? t(label, lang) : undefined}
      aria-current={activeId === id ? "page" : undefined}
    >
      {/* The settings cog turns when Settings opens and back when it closes. */}
      <Icon size={19} strokeWidth={1.8} className={id === "settings" ? "nav-gear" : undefined} />
      <span className="nav-label">{t(label, lang)}</span>
    </button>
  );

  return (
    <nav ref={navRef} className={`sidebar ${collapsed ? "collapsed" : ""}`} aria-label="Main">
      <div ref={indicatorRef} className="nav-indicator" aria-hidden="true" />
      <div className="brand">
        <AudioLines size={24} strokeWidth={2.2} />
        <span className="brand-name">Spechy</span>
      </div>
      <div className="nav-group">{main.map(item)}</div>
      <div className="nav-spacer" />
      <div className="nav-divider" />
      <div className="nav-group">{bottom.map(item)}</div>
    </nav>
  );
}
