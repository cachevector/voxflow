import { useEffect, useState } from "react";
import type { PageProps } from "../App";
import { Row, Section, Toggle } from "../components/Field";
import { commands } from "@/shared/tauri";
export default function Advanced({ settings, update }: PageProps) {
  const [models, setModels] = useState<Awaited<ReturnType<typeof commands.installedModels>>>([]);
  useEffect(() => { commands.installedModels().then(setModels).catch(e => setError(String(e))); }, []);
  const [report, setReport] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  return <Section title="Diagnostics">
    <Row label="Recording limit" hint="Recording stops automatically after 1–120 seconds"><input aria-label="Recording limit in seconds" type="number" min={1} max={120} value={settings.session_cap_seconds} onChange={e => update({ session_cap_seconds: Number(e.target.value) })} /></Row>
    <Row label="Restore clipboard after paste"><Toggle checked={settings.clipboard_restore} onChange={clipboard_restore => update({ clipboard_restore })} /></Row>
    <p className="text-sm text-neutral-500">VoxFlow sends no telemetry. Diagnostics contain no audio, transcripts, credentials, or field contents. Review the report before sharing it.</p>
    <button className="text-accent underline" onClick={() => commands.diagnostics().then(value => setReport(JSON.stringify(value, null, 2))).catch(e => setError(String(e)))}>Prepare diagnostic report</button>
    {report && <><pre className="overflow-auto rounded border p-3 text-xs">{report}</pre><button className="text-accent underline" onClick={() => navigator.clipboard.writeText(report).catch(e => setError(String(e)))}>Copy report</button></>}
    {error && <p role="alert">{error}</p>}
    <h3 className="font-medium">Installed speech models</h3>
    {models.map(model => <div key={model.id} className="text-sm">{model.id} · {(model.bytes / 1024 / 1024).toFixed(0)} MB {model.active ? "· selected or loaded" : <button className="ml-3 text-red-500 underline" onClick={() => { if (window.confirm(`Remove ${model.id}? It can be installed again later.`)) void commands.removeModel(model.id).then(() => commands.installedModels()).then(setModels).catch(e => setError(String(e))); }}>Remove</button>}</div>)}
    <button className="text-accent underline" onClick={() => commands.openReleases().catch(e => setError(String(e)))}>Open release downloads in browser</button>
  </Section>;
}
