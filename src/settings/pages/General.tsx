import { useEffect, useState } from "react";
import type { PageProps } from "../App";
import { Row, Section, Toggle } from "../components/Field";
import { commands, events } from "@/shared/tauri";
import type { SpeechPreparationProgress } from "@/shared/types";

type Permissions = Awaited<ReturnType<typeof commands.getPermissionStatus>>;
export default function General({ settings, update }: PageProps) {
  const [permissions, setPermissions] = useState<Permissions | null>(null);
  const [ready, setReady] = useState(false);
  const [busy, setBusy] = useState(false);
  const [installing, setInstalling] = useState(false);
  const [recording, setRecording] = useState(false);
  const [practice, setPractice] = useState("");
  const [progress, setProgress] = useState<SpeechPreparationProgress | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    let disposed = false;
    const refresh = () => {
      commands.getPermissionStatus().then(value => { if (!disposed) setPermissions(value); }).catch(e => { if (!disposed) setError(String(e)); });
      commands.getSpeechCapabilities().then(value => { if (!disposed) setReady(value.ready && !value.preparation_required); }).catch(e => { if (!disposed) setError(String(e)); });
    };
    refresh();
    const timer = setInterval(refresh, 2000);
    const expiry = events.onPracticeExpired(() => { setRecording(false); setError("Practice recording reached the limit and stopped. Try a shorter phrase."); });
    const subscription = events.onSpeechPreparationProgress(value => { if (!disposed) setProgress(value); });
    return () => { disposed = true; clearInterval(timer); void subscription.then(unlisten => unlisten()); void expiry.then(unlisten => unlisten()); void commands.cancelPractice(); };
  }, []);
  const run = async (operation: () => Promise<void>) => {
    setError(null); setBusy(true);
    try { await operation(); } catch (e) { setError(String(e)); } finally { setBusy(false); }
  };
  const modelLabel = settings.speech.engine === "apple" ? "Apple speech assets" : settings.speech.engine === "whisperkit" ? "WhisperKit model" : `local ${settings.speech.fallback_model_id ?? "Whisper"} model`;
  const permitted = permissions?.accessibility_granted && permissions.microphone_authorization === 1;
  return <>
    {!settings.onboarding_complete && <Section title="Welcome to VoxFlow">
      <p className="text-sm text-neutral-500">Free dictation on your Mac. No account or cloud service. Install the model once, then use VoxFlow offline.</p>
      <ol className="list-decimal space-y-3 pl-5 text-sm">
        <li>Microphone: {permissions?.microphone_authorization === 1 ? "Allowed" : "Permission needed"}. <button className="text-accent underline" onClick={() => run(commands.requestMicrophone)}>Allow microphone</button></li>
        <li>Keyboard and paste access: {permissions?.accessibility_granted ? "Allowed" : "Permission needed"}. <button className="text-accent underline" onClick={() => run(commands.openAccessibilitySettings)}>Open keyboard access settings</button></li>
        <li>{ready ? "Local speech model prepared." : `Install the ${modelLabel} explicitly before practice.`}</li>
      </ol>
      {!ready && <button disabled={busy} onClick={() => run(async () => { setInstalling(true); try { await commands.prepareSpeechModels(); setReady(true); update({ speech: { ...settings.speech, preparation_version: 1 } }); } finally { setInstalling(false); } })} className="rounded bg-accent px-3 py-2 text-white disabled:opacity-50">{busy ? progress?.message ?? "Preparing…" : "Install speech model"}</button>}
      {installing && <button className="text-accent underline" onClick={() => commands.cancelModelInstall().catch(e => setError(String(e)))}>Cancel installation</button>}
      {progress && <progress className="w-full" aria-label="Model installation" value={progress.fraction} max={1} />}
      <p className="text-sm">Practice: say “Please check build forty-two before we deploy.” Your recording stays in memory and is not pasted.</p>
      <button disabled={busy || (!recording && (!ready || !permitted))} className="rounded border px-3 py-2 disabled:opacity-50" onClick={() => run(async () => {
        if (recording) { setRecording(false); const text = await commands.practiceStop(); if (!text.trim()) throw new Error("No speech recognized. Check your microphone and try again."); setPractice(text); }
        else { await commands.practiceStart(); setRecording(true); }
      })}>{recording ? "Stop practice" : "Start practice"}</button>
      {practice && <p className="rounded border p-3 text-sm" aria-live="polite">{practice}</p>}
      <button disabled={busy || recording || !ready || !permitted || !practice} className="rounded bg-accent px-3 py-2 text-white disabled:opacity-50" onClick={() => run(async () => { await commands.completeOnboarding(); update({ onboarding_complete: true }); })}>Finish setup</button>
    </Section>}
    {error && <p role="alert" className="text-sm text-red-500">{error}</p>}
    <Section title="General">
      <Row label="Launch at login"><Toggle checked={settings.launch_at_login} onChange={launch_at_login => update({ launch_at_login })} /></Row>
      <p className="text-xs text-neutral-500">The microphone runs only while recording. Bluetooth microphones may need a moment to become ready.</p>
    </Section>
  </>;
}
