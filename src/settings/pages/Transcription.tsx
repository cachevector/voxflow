import { useEffect, useState } from "react";
import { commands, events } from "@/shared/tauri";
import type { SpeechCapabilities, SpeechPreparationProgress } from "@/shared/types";
import type { PageProps } from "../App";
import { Row, Section, Select, Toggle } from "../components/Field";

export default function Transcription({ settings, update }: PageProps) {
  const [capabilities, setCapabilities] = useState<SpeechCapabilities | null>(null);
  const [progress, setProgress] = useState<SpeechPreparationProgress | null>(null);
  const [preparing, setPreparing] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const refresh = () => commands.getSpeechCapabilities().then(setCapabilities).catch(console.error);
  useEffect(() => {
    refresh();
    let unlisten: (() => void) | undefined;
    events.onSpeechPreparationProgress(setProgress).then((value) => { unlisten = value; });
    return () => unlisten?.();
  }, []);

  const prepare = async () => {
    setError(null); setPreparing(true);
    try {
      await commands.prepareSpeechModels();
      update({ speech: { ...settings.speech, preparation_version: 1 } });
      await refresh();
    }
    catch (error) { setError(String(error)); }
    finally { setPreparing(false); }
  };

  const locales = capabilities?.supported_english_locales ?? ["en-US"];
  return (
    <Section title="On-device speech">
      {error && <p role="alert" className="text-sm text-red-500">{error}</p>}
      <Row label="Engine" hint="Automatic tries Apple and uses the installed local model only if Apple fails. Engine selection remains provisional until real-voice benchmarks pass.">
        <Select
          value={settings.speech.engine}
          onChange={(engine) => update({ speech: { ...settings.speech, engine: engine as PageProps["settings"]["speech"]["engine"] } })}
          options={[
            { value: "automatic", label: "Automatic (evaluation)" },
            { value: "apple", label: "Apple only" },
            { value: "whisper", label: "Whisper only" },
            ...(capabilities?.whisperkit_available ? [{ value: "whisperkit", label: "WhisperKit (evaluation)" }] : []),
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
      <Row label="Local Whisper model" hint="Model selection is provisional until real US English evaluation passes. Install a newly selected model explicitly.">
        <Select value={settings.speech.fallback_model_id} onChange={fallback_model_id => update({ speech: { ...settings.speech, fallback_model_id, preparation_version: 0 } })} options={[{ value: "base.en", label: "Base English (141 MB)" }, { value: "small.en", label: "Small English (465 MB) — recommended" }, { value: "large-v3-turbo-q5_0", label: "Turbo Q5 (547 MB) — slower, ~1 s per dictation" }]} />
      </Row>
      <Row label="Installed model" hint="Save your selection before preparing it">
        <span className="text-xs text-neutral-500">{capabilities?.fallback_model_ready ? "Ready" : "Not prepared"}</span>
      </Row>
      <label className="block text-sm">Example sentence (optional)
        <textarea maxLength={300} value={settings.speech.example_sentence} onChange={e => update({ speech: { ...settings.speech, example_sentence: e.target.value } })} className="mt-2 w-full rounded border bg-transparent p-3" placeholder="I checked the Cloudflare deployment before opening the pull request." />
      </label>
      <p className="text-xs text-neutral-500">A short sentence in your own style can guide local Whisper. Vocabulary corrections are applied separately.</p>
      <Row label="Prewarm on launch" hint="Keep local models warm for lower first-dictation latency.">
        <Toggle checked={settings.speech.prewarm_on_launch} onChange={(prewarm_on_launch) => update({ speech: { ...settings.speech, prewarm_on_launch } })} />
      </Row>
      {(!capabilities?.fallback_model_ready || capabilities?.preparation_required) && (
        <button type="button" disabled={preparing} onClick={prepare} className="rounded-lg bg-accent px-3 py-2 text-sm text-white disabled:opacity-50">
          {preparing ? progress?.message ?? "Preparing…" : "Prepare on-device models"}
        </button>
      )}
      {preparing && <button onClick={() => commands.cancelModelInstall()}>Cancel installation</button>}
      {preparing && progress && (
        <div className="h-2 overflow-hidden rounded-full bg-neutral-200 dark:bg-neutral-800">
          <div className="h-full bg-accent transition-all" style={{ width: `${Math.max(2, progress.fraction * 100)}%` }} />
        </div>
      )}
      <p className="text-xs text-neutral-500">Audio stays in memory and transcription stays on this Mac. No cloud service is used.</p>
    </Section>
  );
}
