// The one-time notice (src-tauri/src/notice.rs): Spechy pulled the window where a dictation
// started back to the front. "Disable" switches return_to_start_window off; it closes itself.
import { StrictMode, useEffect, useRef, useState } from "react";
import { createRoot } from "react-dom/client";
import { invoke } from "@tauri-apps/api/core";
import { X } from "lucide-react";
import "./notice.css";

const STAY_MS = 15000;

function Notice() {
  const [phase, setPhase] = useState<"in" | "on" | "out">("in");
  const hover = useRef(false);

  const close = () => {
    setPhase("out");
    window.setTimeout(() => void invoke("notice_close"), 230);
  };
  const disable = async () => {
    try { await invoke("notice_disable_return"); } finally { close(); }
  };

  useEffect(() => {
    const raf = requestAnimationFrame(() => setPhase("on"));
    // Stays while the pointer rests on it.
    let left = STAY_MS;
    const tick = window.setInterval(() => {
      if (hover.current) return;
      left -= 250;
      if (left <= 0) { window.clearInterval(tick); close(); }
    }, 250);
    return () => { cancelAnimationFrame(raf); window.clearInterval(tick); };
  }, []);

  return (
    <div
      className={`nt ${phase === "on" ? "on" : phase === "out" ? "out" : ""}`}
      role="status"
      onMouseEnter={() => { hover.current = true; }}
      onMouseLeave={() => { hover.current = false; }}
    >
      <div className="nt-text">
        <span className="nt-title">Spechy jumped back to the window where you started dictating.</span>
        <span className="nt-sub">Turn it off to paste wherever you are when it finishes.</span>
      </div>
      <button type="button" className="nt-btn" onClick={() => void disable()}>Disable</button>
      <button type="button" className="nt-x" aria-label="Close" onClick={close}><X size={14} strokeWidth={1.8} /></button>
    </div>
  );
}

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <Notice />
  </StrictMode>,
);
