import { api } from "./ipc";
import { setThemePreview } from "../themes/preview";

/** What the title bar's X does, and the close hint's "Close now" with it: end a theme try-on and
 *  destroy the window (frees the WebView; tray, hotkeys and dictation keep running). */
export function closeMainWindow(): void {
  setThemePreview(null);
  void api.closeWindow().catch(() => {});
}
