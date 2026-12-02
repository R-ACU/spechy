import { useEffect, useState } from "react";
import { api } from "../../lib/ipc";
import { safeCall } from "../../lib/mock";
import { useStore } from "../../lib/store";
import { Button, Dialog, Toggle } from "../../components/ui";
import { Group, Row } from "./parts";

export default function DataPrivacy() {
  const { toast, settings, update } = useStore();
  const [dir, setDir] = useState("");
  const [confirm, setConfirm] = useState(false);

  useEffect(() => { void safeCall(() => api.getDataDir(), "dataDir", "").then(setDir); }, []);

  const exportData = async () => {
    try { const path = await api.exportData(); toast({ kind: "success", message: `Exported to ${path}` }); }
    catch { toast({ kind: "error", message: "Export failed" }); }
  };

  const clear = async () => {
    try { await api.clearHistory(); toast({ kind: "success", message: "History cleared" }); }
    catch { toast({ kind: "error", message: "Could not clear the history" }); }
    setConfirm(false);
  };

  return (
    <>
      <Group>
        <Row
          label="Local storage, your choice of provider"
          sub={<>Cloud providers receive audio for transcription and text for cleanup. Release builds do not save raw recordings. History, dictionary and snippets live in <code className="set-path">{dir || "the app data folder"}</code>.</>}
        >
          <Button variant="secondary" size="sm" onClick={() => void api.openDataDir().catch(() => {})}>Open folder</Button>
        </Row>
        <Row
          label="Use screen context"
          sub="Spechy reads names and file names from the window you dictate into (title, the text field, visible labels) and briefly from windows you looked at in the last few minutes (browsers by their title only), so they come out spelled right. Those words go to your transcription and cleanup provider with the dictation. They stay in memory for five minutes and are never saved; password fields and private browser windows are skipped. Windows only."
        >
          <Toggle on={settings.useScreenContext} onChange={(v) => void update({ useScreenContext: v })} />
        </Row>
        <Row
          label="Suggest words from your edits"
          sub="For about 20 seconds after Spechy pastes, it notices when you change a single word it wrote and offers the pair in Dictionary. Nothing is added on its own, only the word pair is kept, password fields are skipped. Windows only."
        >
          <Toggle on={settings.suggestWords} onChange={(v) => void update({ suggestWords: v })} />
        </Row>
        <Row label="Export data" sub="Writes a JSON file with history, dictionary, snippets and settings. API keys are excluded.">
          <Button variant="secondary" size="sm" onClick={() => void exportData()}>Export data</Button>
        </Row>
        <Row label="Clear history" sub="Removes every dictation from this machine. Cannot be undone.">
          <Button variant="danger" size="sm" onClick={() => setConfirm(true)}>Clear history</Button>
        </Row>
      </Group>

      {confirm && (
        <Dialog title="Clear history" onClose={() => setConfirm(false)} width={420}>
          <p className="muted">Every dictation will be deleted from this machine. This cannot be undone.</p>
          <div className="dialog-actions">
            <Button variant="ghost" onClick={() => setConfirm(false)}>Cancel</Button>
            <Button variant="danger" onClick={() => void clear()}>Clear history</Button>
          </div>
        </Dialog>
      )}
    </>
  );
}
