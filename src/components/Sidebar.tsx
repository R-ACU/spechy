import { useRef } from "react";
import { AudioLines } from "lucide-react";
import { t, useStore } from "../lib/store";
import { useSlidingIndicator } from "../lib/slidingIndicator";
import { isHidden, NAV_BOTTOM, NAV_MAIN, type NavEntry } from "../lib/nav";

export default function Sidebar({ collapsed, activeId }: { collapsed: boolean; activeId: string }) {
  const { navigate, settings } = useStore();
  const lang = settings.appLanguage;
  const navRef = useRef<HTMLElement>(null);
  const indicatorRef = useRef<HTMLDivElement>(null);
  // Pages switched off in Settings > Sidebar are left out; Home and Settings always stay.
  const shown = (list: NavEntry[]) => list.filter((e) => !isHidden(settings.sidebarHidden, e.id));
  const main = shown(NAV_MAIN);
  const bottom = shown(NAV_BOTTOM);
  // Switching a page on or off moves the others: the highlight jumps along instead of gliding.
  const layout = [...main, ...bottom].map((e) => e.id).join(",");
  useSlidingIndicator(navRef, indicatorRef, ".nav-item.active", activeId, layout);

  const item = ({ id, label, Icon }: NavEntry) => (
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
