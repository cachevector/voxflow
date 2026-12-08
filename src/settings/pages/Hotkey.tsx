import type { PageProps } from "../App";
import { Row, Section, Select } from "../components/Field";
import { commands } from "@/shared/tauri";

export default function Hotkey({ settings, update }: PageProps) {
  return (
    <Section title="Hotkey">
      <Row label="Dictation mode">
        <Select
          value={settings.dictation_mode}
          onChange={(v) => update({ dictation_mode: v as PageProps["settings"]["dictation_mode"] })}
          options={[
            { value: "push_to_talk", label: "Push to talk — hold Option+Ctrl" },
            { value: "toggle", label: "Toggle — press Option+Ctrl to start/stop" },
          ]}
        />
      </Row>
      <Row label="Binding">
        <Select value={settings.hotkey.label} options={[{ value: "Option+Ctrl", label: "Option + Control" }, { value: "Fn", label: "Fn / Globe" }]} onChange={label => update({ hotkey: { ...settings.hotkey, label } })} />
      </Row>
      <p className="text-xs text-neutral-500">
        Enable VoxFlow under{" "}
        <strong>Privacy &amp; Security → Device Control and Data Access</strong> so the hotkey and automatic paste
        work system-wide. On older macOS versions, this permission is called Accessibility.
      </p>
      <button
        type="button"
        className="text-sm text-accent underline"
        onClick={() => commands.openAccessibilitySettings()}
      >
        Open keyboard access settings
      </button>
    </Section>
  );
}
