import { useEffect, useState } from "react";
import { commands, events } from "@/shared/tauri";
import type { SpeechCapabilities, SpeechPreparationProgress } from "@/shared/types";
import type { PageProps } from "../App";
import { Row, Section, Select, Toggle } from "../components/Field";

export default function Transcription({ settings, update }: PageProps) {
  const [capabilities, setCapabilities] = useState<SpeechCapabilities | null>(null);
  const [progress, setProgress] = useState<SpeechPreparationProgress | null>(null);
  const [preparing, setPreparing] = useState(false);

  const refresh = () => commands.getSpeechCapabilities().then(setCapabilities).catch(console.error);
  useEffect(() => {
    refresh();
    let unlisten: (() => void) | undefined;
    events.onSpeechPreparationProgress(setProgress).then((value) => { unlisten = value; });
    return () => unlisten?.();
  }, []);

  const prepare = async () => {
    setPreparing(true);
    try {
      await commands.prepareSpeechModels();
      update({ speech: { ...settings.speech, preparation_version: 1 } });
      await refresh();
    }
    finally { setPreparing(false); }
  };

  const locales = capabilities?.supported_english_locales ?? ["en-US", "en-IN"];
  return (
    <Section title="On-device speech">
      <Row label="Engine" hint="Automatic uses Apple first and falls back to local Whisper when confidence is low.">
        <Select
          value={settings.speech.engine}
          onChange={(engine) => update({ speech: { ...settings.speech, engine: engine as PageProps["settings"]["speech"]["engine"] } })}
          options={[
            { value: "automatic", label: "Automatic (recommended)" },
            { value: "apple", label: "Apple only" },
            { value: "whisper", label: "Whisper only" },
          ]}
        />
      </Row>
      <Row label="English locale" hint="System matches your Mac's English locale and otherwise uses en-US.">
        <Select
          value={settings.speech.preferred_locale}
          onChange={(preferred_locale) => update({ speech: { ...settings.speech, preferred_locale } })}
          options={[{ value: "system", label: "System" }, ...locales.map((locale) => ({ value: locale, label: `${locale}${capabilities?.installed_locales.includes(locale) ? " · installed" : ""}` }))]}
        />
      </Row>
      <Row label="Whisper fallback" hint="large-v3-turbo-q5_0 · verified local model · about 547 MB">
        <span className="text-xs text-neutral-500">{capabilities?.fallback_model_ready ? "Ready" : "Not prepared"}</span>
      </Row>
      <Row label="Prewarm on launch" hint="Keep local models warm for lower first-dictation latency.">
        <Toggle checked={settings.speech.prewarm_on_launch} onChange={(prewarm_on_launch) => update({ speech: { ...settings.speech, prewarm_on_launch } })} />
      </Row>
      {(!capabilities?.fallback_model_ready || capabilities?.preparation_required) && (
        <button type="button" disabled={preparing} onClick={prepare} className="rounded-lg bg-accent px-3 py-2 text-sm text-white disabled:opacity-50">
          {preparing ? progress?.message ?? "Preparing…" : "Prepare on-device models"}
        </button>
      )}
      {preparing && progress && (
        <div className="h-2 overflow-hidden rounded-full bg-neutral-200 dark:bg-neutral-800">
          <div className="h-full bg-accent transition-all" style={{ width: `${Math.max(2, progress.fraction * 100)}%` }} />
        </div>
      )}
      <p className="text-xs text-neutral-500">Audio stays in memory and transcription stays on this Mac. Partial Apple results are kept internal so the waveform overlay remains compact.</p>
    </Section>
  );
}
