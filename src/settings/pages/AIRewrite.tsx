import type { PageProps } from "../App";
import { Row, Section, Select } from "../components/Field";
import { ProviderConfigEditor } from "../components/ProviderConfigEditor";

export default function AIRewrite({ settings, update }: PageProps) {
  return (
    <Section title="AI Rewrite">
      <Row
        label="Cloud cleanup"
        hint="Adaptive only calls Groq for prose formatting or detected disfluencies. Audio is never sent."
      >
        <Select
          value={settings.rewrite_policy}
          onChange={(rewrite_policy) => update({ rewrite_policy: rewrite_policy as PageProps["settings"]["rewrite_policy"] })}
          options={[
            { value: "off", label: "Off" },
            { value: "adaptive", label: "Adaptive (recommended)" },
            { value: "always", label: "Always" },
          ]}
        />
      </Row>

      <div>
        <label className="mb-1 block text-sm font-medium">
          Rewrite prompt
          <span className="ml-2 font-normal text-neutral-500">
            Technical vocabulary is always appended, even if you customize this.
          </span>
        </label>
        <textarea
          value={settings.rewrite_prompt}
          onChange={(e) => update({ rewrite_prompt: e.target.value })}
          rows={3}
          className="w-full rounded-lg border border-neutral-300 bg-transparent p-3 text-sm outline-none focus:border-accent dark:border-neutral-700"
        />
      </div>

      <ProviderConfigEditor
        config={settings.rewrite_provider}
        onChange={(rewrite_provider) => update({ rewrite_provider })}
      />
    </Section>
  );
}
