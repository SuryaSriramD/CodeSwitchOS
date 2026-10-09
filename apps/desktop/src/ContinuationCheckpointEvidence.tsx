import { useRef, useState } from "react";
import type { DirectChatApi } from "./direct-chat-api";
import { validateCheckpointEvidence, type CheckpointEvidenceObservation, type CheckpointEvidenceRequest } from "./continuation-checkpoint-evidence";

/** Selected Context preview; it never becomes conversation input or a Save owner. */
export function ContinuationCheckpointEvidence({ api, request, observationGeneration, enabled }: {
  api: DirectChatApi;
  request: CheckpointEvidenceRequest | null;
  observationGeneration: number;
  enabled: boolean;
}) {
  const key = JSON.stringify([request, observationGeneration, enabled]);
  const current = useRef({ key, read: api.readCheckpointEvidence, epoch: 0 });
  if (current.current.key !== key || current.current.read !== api.readCheckpointEvidence) {
    current.current = { key, read: api.readCheckpointEvidence, epoch: current.current.epoch + 1 };
  }
  const epoch = current.current.epoch;
  const [result, setResult] = useState<{ key: string; epoch: number; read: DirectChatApi["readCheckpointEvidence"]; loading?: boolean; value?: CheckpointEvidenceObservation; error?: string }>();
  const shown = result?.epoch === epoch && result.key === key && result.read === api.readCheckpointEvidence ? result : undefined;
  const read = async () => {
    const method = api.readCheckpointEvidence;
    if (!request || !enabled || !method || shown?.loading) return;
    setResult({ key, epoch, read: method, loading: true });
    try {
      const value = validateCheckpointEvidence(await method(request), request);
      if (current.current.epoch === epoch && current.current.key === key && current.current.read === method) setResult({ key, epoch, read: method, value });
    } catch {
      if (current.current.epoch === epoch && current.current.key === key && current.current.read === method) setResult({ key, epoch, read: method, error: "The original saved context could not be read. Refresh this conversation before trying again." });
    }
  };
  return <section className="dc-checkpoint-note" aria-label="Saved checkpoint context">
    <button type="button" disabled={!enabled || !request || !api.readCheckpointEvidence || shown?.loading} onClick={() => { void read(); }}>
      {shown?.loading ? "Reading saved context…" : "Preview saved context"}
    </button>
    {(!enabled || !request || !api.readCheckpointEvidence) && <p>Refresh the original conversation to view its saved context.</p>}
    {shown?.error && <p role="alert">{shown.error}</p>}
    {shown?.value?.state === "unavailable" && <p role="status">{shown.value.reason}</p>}
    {shown?.value?.state === "available" && <details open>
      <summary>Saved context · read only</summary>
      <pre>{shown.value.evidence.content}</pre>
      <p>{shown.value.evidence.recordedOmittedTurns} turns were recorded as omitted.</p>
      <ul>{[...shown.value.evidence.recordedOmissions, ...shown.value.evidence.omissions].map((text, index) => <li key={index}>{text}</li>)}</ul>
    </details>}
  </section>;
}
