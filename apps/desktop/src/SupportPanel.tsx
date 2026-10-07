import { useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";

type Phase = "preview" | "choosingDestination" | "saved" | "cancelled" | "uncertain";
export interface SupportPreview { reportId: string; sha256: string; byteLength: number; content: string; phase: Phase }
export interface SupportStatus { reportId: string; phase: Phase; fileName: string | null; detail: string | null }
export interface SupportApi {
  preview(): Promise<SupportPreview>;
  save(request: { reportId: string; sha256: string }): Promise<SupportStatus>;
  inspect(reportId: string): Promise<SupportStatus>;
}
const nativeApi: SupportApi = {
  preview: () => invoke("preview_support_bundle"),
  save: request => invoke("save_support_bundle", { request }),
  inspect: reportId => invoke("inspect_support_bundle", { reportId }),
};

/** Explicit preview/save only; mounting and polling never create an export. */
export function SupportPanel({ api = nativeApi }: { api?: SupportApi }) {
  const [preview, setPreview] = useState<SupportPreview | null>(null);
  const [status, setStatus] = useState<SupportStatus | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const claimed = useRef(new Set<string>());
  const inFlight = useRef(false);
  async function run(action: () => Promise<void>) {
    if (inFlight.current) return;
    inFlight.current = true; setBusy(true); setError(null);
    try { await action(); }
    catch { setError("The support reply is unavailable. If you started a save, inspect its status and the chosen destination before creating a new preview."); }
    finally { inFlight.current = false; setBusy(false); }
  }
  function create() {
    void run(async () => {
      const next = await api.preview();
      setPreview(next); setStatus({ reportId: next.reportId, phase: next.phase, fileName: null, detail: null });
    });
  }
  function save() {
    if (inFlight.current || !preview || claimed.current.has(preview.reportId)) return;
    const original = preview;
    // Preserve this handle even if the native reply is lost. A status read is
    // the only retry offered; no effect is repeated by an error boundary.
    claimed.current.add(original.reportId);
    void run(async () => {
      setStatus({ reportId: original.reportId, phase: "choosingDestination", fileName: null, detail: null });
      const result = await api.save({ reportId: original.reportId, sha256: original.sha256 });
      if (result.reportId !== original.reportId) throw new Error("Mismatched support reply");
      setStatus(result);
    });
  }
  function inspect() {
    if (!preview) return;
    const original = preview;
    void run(async () => {
      const result = await api.inspect(original.reportId);
      if (result.reportId !== original.reportId) throw new Error("Mismatched support status");
      setStatus(result);
    });
  }
  return <section className="support-settings" aria-labelledby="support-heading">
    <h3 id="support-heading">Support report</h3>
    <p>Review a small report of app, platform and startup information before saving it locally. It excludes account data, paths, private content and raw logs. Nothing is uploaded.</p>
    <button className="button secondary" disabled={busy || status?.phase === "choosingDestination"} onClick={create}>{preview ? "Create new preview" : "Preview support report"}</button>
    {preview && <>
      <p>{preview.byteLength.toLocaleString()} bytes · Report {preview.reportId}</p>
      <details open><summary>Exact report and omissions</summary><pre tabIndex={0} style={{ maxHeight: 320, overflow: "auto", whiteSpace: "pre-wrap", overflowWrap: "anywhere" }}>{preview.content}</pre></details>
      <p style={{ overflowWrap: "anywhere" }}>SHA-256: {preview.sha256}</p>
      <button className="button secondary" disabled={busy || status?.phase !== "preview" || claimed.current.has(preview.reportId)} onClick={save}>Save reviewed report…</button>
      <button className="button secondary" disabled={busy} onClick={inspect}>Check save status</button>
    </>}
    {status && status.phase !== "preview" && <p role="status">{status.phase === "saved" ? `Saved ${status.fileName ?? "support report"}.` : status.phase === "cancelled" ? "Save cancelled. Create a new preview to save again." : status.phase === "choosingDestination" ? "Save started. Check its status if the reply is interrupted." : status.detail ?? "The save outcome is uncertain. Inspect the chosen destination."}</p>}
    {error && <p role="alert">{error}</p>}
  </section>;
}
