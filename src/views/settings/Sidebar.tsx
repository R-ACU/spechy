// Settings > Sidebar: switch sidebar pages on or off. Only the navigation changes, every
// feature behind a hidden page keeps working. Stored as `sidebarHidden` (model.rs).
import { t, useStore } from "../../lib/store";
import { Toggle } from "../../components/ui";
import { HIDEABLE, isHidden, withVisibility } from "../../lib/nav";
import { Group, Row } from "./parts";

export default function SidebarSection() {
  const { settings, update } = useStore();
  const lang = settings.appLanguage;

  return (
    <>
      <p className="muted set-lead">Hiding a page only removes it from the sidebar, everything keeps working. Home and Settings always stay.</p>
      <Group>
        {HIDEABLE.map(({ id, label, Icon }) => (
          <Row
            key={id}
            label={
              <>
                <Icon size={18} strokeWidth={1.8} className="set-row-icon" aria-hidden="true" />
                {t(label, lang)}
              </>
            }
          >
            <Toggle
              on={!isHidden(settings.sidebarHidden, id)}
              label={`Show ${label} in the sidebar`}
              onChange={(visible) => void update({ sidebarHidden: withVisibility(settings.sidebarHidden, id, visible) })}
            />
          </Row>
        ))}
      </Group>
    </>
  );
}
