import { useEffect, useRef, useState } from "react";
import type { CoordinatorApi, OfflineRecoveryOperation, OfflineRecoveryRequest, OfflineRecoveryStatus } from "@codeswitchos/shared";
import { RestoredArtifacts, validRestoredGeneration } from "./RestoredArtifacts";
function valid(value: OfflineRecoveryStatus, request: OfflineRecoveryRequest): OfflineRecoveryStatus {
  if (!value || value.requestId !== request.requestId || value.operation !== request.operation || !["running", "succeeded", "cancelled", "failed"].includes(value.phase) || (value.message !== null && (typeof value.message !== "string" || value.message.length > 4096))) throw new Error("The original recovery response could not be verified. Refresh its status before continuing.");
  if (value.inspection !== undefined && value.inspection !== null && (value.operation !== "inspectRestored" || value.phase !== "succeeded" || !validRestoredGeneration(value.inspection))) throw new Error("The restored generation inspection could not be verified.");
  return value;
}
function saved(sessionId: string): OfflineRecoveryRequest | null {
  try { const value = JSON.parse(localStorage.getItem(`codeswitch.offlineRecovery.${sessionId}`) ?? "null") as OfflineRecoveryRequest | null;
    return value?.sessionId === sessionId && /^[0-9a-f-]{36}$/.test(value.requestId) && ["exportKey", "importKey", "activateRestored", "inspectRestored", "trashRestored"].includes(value.operation) ? value : null;
  } catch { return null; }
}
export function OfflineRecovery({ api, sessionId, disabled, onBusy }: { api: CoordinatorApi; sessionId: string; disabled: boolean; onBusy: (value: boolean) => void }) {
  const [request, setRequest] = useState<OfflineRecoveryRequest | null>(() => saved(sessionId));
  const [status, setStatus] = useState<OfflineRecoveryStatus | null>(null), [error, setError] = useState<string | null>(null), [reading, setReading] = useState(false);
  const [inspectionBusy, setInspectionBusy] = useState(false);
  const active = useRef(true), readingRef = useRef(false), command = useRef(request); command.current = request;
  const busy = !!request && (!status || status.phase === "running");
  const available = !!api.startOfflineRecoveryOperation && !!api.getOfflineRecoveryStatus;
  useEffect(() => { active.current = true; return () => { active.current = false; }; }, []);
  useEffect(() => { onBusy(busy || inspectionBusy); }, [busy, inspectionBusy, onBusy]);
  useEffect(() => { setRequest(saved(sessionId)); setStatus(null); setError(null); }, [sessionId]);
  async function refresh(original = command.current) {
    if (!original || !api.getOfflineRecoveryStatus || readingRef.current) return;
    readingRef.current = true; setReading(true);
    try { const next = valid(await api.getOfflineRecoveryStatus(original), original); if (active.current && command.current?.requestId === original.requestId) { setStatus(next); setError(null); } }
    catch (reason) { if (active.current && command.current?.requestId === original.requestId) setError(String(reason)); }
    finally { readingRef.current = false; if (active.current) setReading(false); }
  }
  useEffect(() => { if (!request || !busy || !available) return; void refresh(request); const timer = setInterval(() => void refresh(request), 700); return () => clearInterval(timer); }, [request, busy, available]);
  async function start(operation: OfflineRecoveryOperation) {
    if (busy || inspectionBusy || disabled || !api.startOfflineRecoveryOperation) return;
    const original: OfflineRecoveryRequest = { sessionId, requestId: crypto.randomUUID(), operation };
    // Persist only native command identity; passwords, keys and selected paths
    // never enter the renderer or recovery receipt.
    try { localStorage.setItem(`codeswitch.offlineRecovery.${sessionId}`, JSON.stringify(original)); } catch { setError("Recovery request identity could not be saved. Free local application storage before continuing."); return; }
    command.current = original; setRequest(original); setStatus(null); setError(null);
    try { const next = valid(await api.startOfflineRecoveryOperation(original), original); if (active.current && command.current?.requestId === original.requestId) { setStatus(next); setError(null); } }
    catch (reason) { if (active.current) setError(`${String(reason)} Refresh the original request; it will not be repeated automatically.`); }
  }
  if (!available) return null;
  return <section aria-label="Recovery keys and restored data" className="offline-recovery">
    <h3>Recovery keys and restored data</h3>
    <p>Protect the application encryption key with a recovery passphrase. Enter it in a secure macOS dialog; keep it separately from your backup.</p>
    <div className="button-row">
      <button className="button" disabled={disabled || busy || inspectionBusy} onClick={() => void start("exportKey")}>Export encrypted recovery key</button>
      <button className="button" disabled={disabled || busy || inspectionBusy} onClick={() => void start("importKey")}>Import recovery key</button>
    </div>
    <p>Activate verified restored data as a new copy. Your previous data is retained, and saved tasks do not restart automatically.</p>
    <button className="button" disabled={disabled || busy || inspectionBusy} onClick={() => void start("activateRestored")}>Activate restored data</button>
    <p>Inspect recovered files without resuming tasks. Older stores are retained until you explicitly move an inactive, reconciled generation to Trash.</p>
    <div className="button-row">
      <button className="button" disabled={disabled || busy || inspectionBusy} onClick={() => void start("inspectRestored")}>Inspect restored files</button>
      <button className="button" disabled={disabled || busy || inspectionBusy} onClick={() => void start("trashRestored")}>Review retained data</button>
    </div>
    {request && <div aria-live="polite"><p>{status?.message ?? (busy ? "Recovery is waiting for the original native operation. Complete or cancel its macOS dialog." : "Recovery operation ended.")}</p>
      <button className="button" disabled={reading} onClick={() => void refresh()}>Refresh recovery status</button>
      <details><summary>Original request</summary><code>{request.requestId}</code> · {status?.phase ?? "reply unknown"}</details>
    </div>}
    {error && <p role="alert">{error}</p>}
    {request && status?.operation === "inspectRestored" && status.phase === "succeeded" && status.inspection && <RestoredArtifacts key={`${sessionId}:${request.requestId}:${status.inspection.id}`} api={api} request={request} generation={status.inspection} disabled={disabled || busy} onBusy={setInspectionBusy}/>}
  </section>;
}
