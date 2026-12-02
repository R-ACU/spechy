import { useStore } from "../../lib/store";
import { Toggle } from "../../components/ui";
import { Chord, Group, Row } from "./parts";

export default function SystemSection() {
  const { settings, update } = useStore();

  return (
    <>
      <Group label="App settings">
        <Row label="Launch app at login" sub="Start Spechy in the background when Windows starts.">
          <Toggle on={settings.launchAtLogin} onChange={(v) => void update({ launchAtLogin: v })} />
        </Row>
        <Row
          label="Return to the starting window"
          sub="Paste into the app where you started dictating, even if you switched windows. Off: paste wherever you are when it finishes."
        >
          <Toggle on={settings.returnToStartWindow} onChange={(v) => void update({ returnToStartWindow: v })} />
        </Row>
        <Row
          label="Dictation reminder"
          extra={<span className="set-hold set-hold-inline">Hold <Chord chord={settings.hotkeys.pushToTalk} /> to dictate</span>}
          sub="Shown in apps you have used Spechy in before."
        >
          <Toggle on={settings.dictationReminder} onChange={(v) => void update({ dictationReminder: v })} />
        </Row>
      </Group>

      <Group label="Sound">
        <Row label="Dictation and notification sounds" sub="A short chime when recording starts and stops.">
          <Toggle on={settings.sounds} onChange={(v) => void update({ sounds: v })} />
        </Row>
        <Row label="Mute music while dictating" sub="Silence other apps while you speak and bring them back when you stop.">
          <Toggle on={settings.muteWhileDictating} onChange={(v) => void update({ muteWhileDictating: v })} />
        </Row>
      </Group>
    </>
  );
}
