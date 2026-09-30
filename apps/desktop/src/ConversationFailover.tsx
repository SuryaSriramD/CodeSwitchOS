import { useEffect, useRef, useState } from "react";
import type { DirectChatApi, FailoverPolicy } from "./direct-chat-api";

type PolicyRequest = { projectId: string; enabled: boolean; expectedRevision: number; commandId: string };

export function ConversationFailover({ api, projectId, policy, disabled, onChanged }: {
  api: DirectChatApi; projectId: string; policy?: FailoverPolicy; disabled: boolean; onChanged: () => void;
}) {
  const [saved, setSaved] = useState(policy), [busy, setBusy] = useState(false), [error, setError] = useState<string | null>(null);
  const [conflictRevision, setConflictRevision] = useState<number | null>(null);
  const pending = useRef<PolicyRequest | null>(null), inFlight = useRef(false), alive = useRef(true);
  const owner = useRef(projectId); owner.current = projectId;
  useEffect(() => { alive.current = true; return () => { alive.current = false; }; }, []);
  useEffect(() => {
    if (!pending.current && policy) {
      setSaved(previous => !previous || policy.revision >= previous.revision ? policy : previous);
      if (conflictRevision !== null && policy.revision > conflictRevision) { setConflictRevision(null); setError(null); }
    }
  }, [policy, conflictRevision]);
  if (!api.setFailoverPolicy || !saved) return null;
  async function update(enabled: boolean) {
    if (inFlight.current || disabled || conflictRevision !== null || (enabled && saved?.unavailableReason)) return;
    const request = pending.current ?? { projectId, enabled, expectedRevision: saved!.revision, commandId: crypto.randomUUID() };
    pending.current = request; inFlight.current = true; setBusy(true); setError(null);
    try {
      const result = await api.setFailoverPolicy!(request);
      if (result.enabled !== request.enabled || result.revision <= request.expectedRevision || result.maxAutomaticAttempts !== 1) throw new Error("The saved policy could not be confirmed. Retry the same update to check its result.");
      if (alive.current && owner.current === request.projectId) { pending.current = null; setSaved(result); onChanged(); }
    } catch (e) {
      if (alive.current && owner.current === request.projectId) {
        const message = e instanceof Error ? e.message : String(e);
        // This exact native CAS refusal confirms no mutation was committed.
        // Transport/unknown failures keep the original command for receipt recovery.
        if (message === "The project failover policy changed. Refresh it before saving.") {
          pending.current = null; setConflictRevision(request.expectedRevision); onChanged();
        }
        setError(message);
      }
    } finally {
      inFlight.current = false;
      if (alive.current && owner.current === request.projectId) setBusy(false);
    }
  }
  return <div className="dc-failover">
    <label className="dc-parallel-choice"><input type="checkbox" checked={saved.enabled} disabled={disabled || busy || !!pending.current || conflictRevision !== null || (!saved.enabled && !!saved.unavailableReason)} onChange={event => void update(event.target.checked)} />Automatic provider fallback</label>
    <small>For this project, a confirmed usage limit can continue with the other connected provider after verification. One attempt per request; existing permission and spending limits apply.</small>
    {saved.unavailableReason && <p role="status">{saved.unavailableReason}</p>}
    {error && <div role="alert"><p>{error}</p><button type="button" disabled={busy || disabled} onClick={() => { if (conflictRevision !== null) onChanged(); else void update(pending.current?.enabled ?? saved.enabled); }}>{conflictRevision !== null ? "Refresh policy" : "Retry policy update"}</button></div>}
  </div>;
}
