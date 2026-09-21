import { ImportedHistoryContext } from "./ImportedHistoryContext";
import { useEffect, useRef, useState } from "react";
import { FileSearch, LockKeyhole, RefreshCw } from "lucide-react";
import type {
  Agent,
  AppSnapshot,
  ContextPackage,
  ContextPreviewRequest,
  CoordinatorApi,
  EvidenceEvent,
} from "@codeswitchos/shared";

/** Preview never delivers context, starts inference, or changes a delivery cursor. */
export function ContextPreview(props: { api: CoordinatorApi; snapshot: AppSnapshot }) {
  return <><ImportedHistoryContext {...props} /><SimulationContextPreview {...props} /></>;
}

function SimulationContextPreview({
  api,
  snapshot,
}: {
  api: CoordinatorApi;
  snapshot: AppSnapshot;
}) {
  const team = snapshot.team;
  const agents = team ? [team.supervisor, ...team.workers] : [];
  const [selected, setSelected] = useState(team?.supervisor.id ?? "");
  const [maxBytes, setMaxBytes] = useState(32_768);
  const recipient = agents.find((agent) => agent.id === selected) ?? agents[0];
  const sourceKey = JSON.stringify([
    api.transport,
    snapshot.project?.id,
    team?.id,
    snapshot.revision,
    team?.supervisor.generation,
    team?.plan.status,
    team?.plan.revision,
    recipient?.id,
    recipient?.assignmentId,
    recipient?.generation,
  ]);
  const [exclusionSelection, setExclusionSelection] = useState({
    sourceKey,
    ids: [] as string[],
  });
  const excluded =
    exclusionSelection.sourceKey === sourceKey ? exclusionSelection.ids : [];
  const requestKey = JSON.stringify([
    sourceKey,
    maxBytes,
    [...excluded].sort(),
  ]);
  const [preview, setPreview] = useState<{
    key: string;
    result: ContextPackage;
  } | null>(null);
  const [error, setError] = useState<{ key: string; message: string } | null>(
    null,
  );
  const [pendingKey, setPendingKey] = useState<string | null>(null);
  const sequence = useRef(0);
  const pendingRequest = useRef<string | null>(null);
  const evidence = scopedEvidence(snapshot, recipient);
  const pending = pendingKey === requestKey;
  const currentPreview = preview?.key === requestKey ? preview.result : null;
  const currentError = error?.key === requestKey ? error.message : null;

  useEffect(() => {
    sequence.current += 1;
    pendingRequest.current = null;
    setPreview(null);
    setError(null);
    setExclusionSelection({ sourceKey, ids: [] });
    setPendingKey(null);
    return () => {
      sequence.current += 1;
    };
  }, [sourceKey]);

  const resetPreview = () => {
    sequence.current += 1;
    pendingRequest.current = null;
    setPreview(null);
    setError(null);
    setPendingKey(null);
  };
  const compile = async () => {
    if (
      !recipient ||
      !snapshot.project ||
      pendingRequest.current === requestKey ||
      api.transport !== "native"
    )
      return;
    const requestSequence = ++sequence.current;
    const request: ContextPreviewRequest = {
      recipientId: recipient.id,
      expectedRevision: snapshot.revision,
      maxBytes,
      excludedEventIds: [...excluded],
    };
    pendingRequest.current = requestKey;
    setPendingKey(requestKey);
    setError(null);
    setPreview(null);
    try {
      const result = await api.previewContext(request);
      if (requestSequence !== sequence.current) return;
      validateContext(result, snapshot, recipient, evidence, request);
      setPreview({ key: requestKey, result });
    } catch (cause) {
      if (requestSequence === sequence.current)
        setError({
          key: requestKey,
          message: cause instanceof Error ? cause.message : String(cause),
        });
    } finally {
      if (requestSequence === sequence.current) {
        pendingRequest.current = null;
        setPendingKey(null);
      }
    }
  };

  if (!team || !snapshot.project)
    return (
      <section className="empty-panel">
        <FileSearch size={28} />
        <h2>Create a team plan first</h2>
        <p>
          Context packages include the objective, agent roster, and authorized
          project evidence.
        </p>
      </section>
    );
  return (
    <section className="context-inspector" aria-label="Context preview">
      <div className="context-explanation">
        <h2>Inspect the next context package</h2>
        <p>
          Choose an agent and optional evidence. Required policy, dependency
          evidence, and the team roster stay included. Previewing does not
          deliver anything to an agent.
        </p>
        <p className="context-scope-label">
          Simulation evidence only · source revision {snapshot.revision}
        </p>
        {api.transport !== "native" && (
          <p
            className="context-native-only"
            role="status"
            aria-label="Native compiler required"
          >
            <LockKeyhole size={16} />
            The context compiler runs in the native desktop app. Browser preview
            cannot compile or send a package.
          </p>
        )}
      </div>
      <div className="context-controls">
        <label>
          Recipient
          <select
            aria-label="Context recipient"
            value={recipient?.id ?? ""}
            onChange={(event) => {
              resetPreview();
              setSelected(event.target.value);
            }}
          >
            {agents.map((agent) => (
              <option key={agent.id} value={agent.id}>
                {agent.name} · {agent.role}
              </option>
            ))}
          </select>
        </label>
        <label>
          Package limit
          <select
            aria-label="Context byte limit"
            value={maxBytes}
            onChange={(event) => {
              resetPreview();
              setMaxBytes(Number(event.target.value));
            }}
          >
            <option value={8192}>8 KiB</option>
            <option value={16384}>16 KiB</option>
            <option value={32768}>32 KiB</option>
            <option value={65536}>64 KiB</option>
          </select>
        </label>
        <button
          className="button primary"
          disabled={pending || api.transport !== "native"}
          onClick={() => void compile()}
        >
          {pending ? (
            <RefreshCw size={14} className="spin" />
          ) : (
            <FileSearch size={14} />
          )}
          {pending ? "Compiling…" : "Compile preview"}
        </button>
      </div>
      {currentError && (
        <div className="error-banner" role="alert">
          {currentError}
        </div>
      )}
      <div className="context-columns">
        <fieldset className="context-evidence">
          <legend>Current-team evidence · {evidence.length}</legend>
          <p>
            Uncheck optional items to exclude their text. Required dependencies
            stay included.
          </p>
          <p className="context-evidence-scope">
            Earlier teams and records without verified source information are
            excluded from this list.
          </p>
          {evidence.length === 0 && <p>No evidence has been recorded yet.</p>}
          {evidence.map((event) => (
            <label className="context-evidence-item" key={event.id}>
              <input
                type="checkbox"
                aria-label={`Include ${event.title} (event ${event.sequence})`}
                checked={!excluded.includes(event.id)}
                disabled={event.requiredContext === true}
                onChange={(change) => {
                  resetPreview();
                  setExclusionSelection({
                    sourceKey,
                    ids: change.target.checked
                      ? excluded.filter((id) => id !== event.id)
                      : [...excluded, event.id],
                  });
                }}
              />
              <span>
                <strong>{event.title}</strong>
                <small>
                  {event.kind} · {event.actorName} · #{event.sequence}
                </small>
                {event.requiredContext && (
                  <span className="context-required">
                    <LockKeyhole size={11} />
                    Required dependency
                  </span>
                )}
              </span>
            </label>
          ))}
        </fieldset>
        <div className="context-result" aria-busy={pending}>
          {currentPreview ? (
            <>
              <h3>Compiled · not delivered</h3>
              <p>
                For {recipient.name} · revision{" "}
                {currentPreview.manifest.binding.sourceRevision}
              </p>
              <p>
                {currentPreview.manifest.actualBytes.toLocaleString()} /{" "}
                {currentPreview.manifest.maxBytes.toLocaleString()} bytes ·{" "}
                {currentPreview.manifest.includedEventIds.length} included ·{" "}
                {currentPreview.manifest.omissions.length} omitted
              </p>
              <p>
                Token count depends on the destination provider. This preview
                enforces a byte limit.
              </p>
              <details>
                <summary>Omissions and package identity</summary>
                <code className="context-hash">
                  {currentPreview.manifest.contentHash}
                </code>
                {currentPreview.manifest.omissions.length ? (
                  <ul>
                    {currentPreview.manifest.omissions.map((item) => (
                      <li key={item.eventId}>
                        {evidence.find((event) => event.id === item.eventId)
                          ?.title ?? item.eventId}{" "}
                        (#{item.sequence}):{" "}
                        {item.reason === "userExcluded"
                          ? "excluded by you"
                          : "byte limit"}
                      </li>
                    ))}
                  </ul>
                ) : (
                  <p>No optional evidence omitted.</p>
                )}
              </details>
              <label>
                Exact compiled content
                <textarea
                  aria-label="Compiled context content"
                  readOnly
                  value={currentPreview.providerInput}
                  rows={20}
                  spellCheck={false}
                />
              </label>
            </>
          ) : (
            <div className="context-placeholder">
              <h3>{pending ? "Compiling package" : "No package compiled"}</h3>
              <p>
                {pending
                  ? "Reading the selected revision. Changing the recipient, byte limit, or evidence invalidates this request."
                  : "Inspect the simulation evidence for this agent. No delivery, inference, or export occurs."}
              </p>
            </div>
          )}
          <p
            className="sr-only"
            role="status"
            aria-label="Context compilation status"
          >
            {pending
              ? "Compiling context preview"
              : currentPreview
                ? `Context preview ready for ${recipient.name}; not delivered.`
                : "No context package compiled"}
          </p>
        </div>
      </div>
    </section>
  );
}

function scopedEvidence(snapshot: AppSnapshot, recipient?: Agent) {
  const routed = new Set(
    snapshot.deliveries
      .filter((delivery) => delivery.targetAgentId === recipient?.id)
      .map((delivery) => delivery.sourceEventId),
  );
  return snapshot.events.filter(
    (event) =>
      event.teamId === snapshot.team?.id &&
      event.conversationId === `simulation:${snapshot.team?.id}` &&
      event.sourceRevision != null &&
      (event.requiredContext === true ||
        recipient?.role === "supervisor" ||
        event.actorId === recipient?.id ||
        event.actorId === snapshot.team?.supervisor.id ||
        event.actorId === "core" ||
        routed.has(event.id)),
  );
}

/** Fail closed on an IPC result bound to other inputs; Rust remains the compiler authority. */
function validateContext(
  result: ContextPackage,
  snapshot: AppSnapshot,
  recipient: Agent,
  evidence: EvidenceEvent[],
  request: ContextPreviewRequest,
) {
  const { manifest, providerInput } = result;
  const binding = manifest.binding;
  const team = snapshot.team!;
  const excluded = new Set(request.excludedEventIds);
  const byId = new Map(evidence.map((event) => [event.id, event]));
  const seen = new Set<string>();
  const mismatch = () => {
    throw new Error(
      "Context result does not match the current project, recipient, or preview options. Refresh the workspace and compile again.",
    );
  };
  if (
    manifest.schemaVersion !== 2 ||
    binding.phase?.type !== "simulation" ||
    manifest.deliveryStatus !== "notDelivered" ||
    binding.simulation !== true ||
    binding.sourceRevision !== snapshot.revision ||
    binding.projectId !== snapshot.project?.id ||
    binding.teamId !== team.id ||
    binding.conversationId !== `simulation:${team.id}` ||
    binding.recipientId !== recipient.id ||
    binding.supervisorGeneration !== team.supervisor.generation ||
    binding.assignmentId !== (recipient.assignmentId ?? null) ||
    binding.assignmentGeneration !==
      (recipient.assignmentId ? recipient.generation : null) ||
    binding.approvedPlanRevision !==
      (team.plan.status === "approved" ? team.plan.revision : 0) ||
    binding.evidenceWatermark !== (snapshot.events.at(-1)?.sequence ?? 0) ||
    binding.policyRevision !== 0 ||
    binding.accountBindingId !== null ||
    binding.accountGeneration !== null ||
    binding.workspaceId !== null ||
    binding.workspaceGeneration !== null ||
    manifest.maxBytes !== request.maxBytes ||
    manifest.actualBytes !==
      new TextEncoder().encode(providerInput).byteLength ||
    manifest.actualBytes > request.maxBytes ||
    !/^[a-f0-9]{64}$/.test(manifest.contentHash)
  )
    mismatch();
  for (const id of manifest.includedEventIds) {
    if (!byId.has(id) || excluded.has(id) || seen.has(id)) mismatch();
    seen.add(id);
  }
  for (const omission of manifest.omissions) {
    if (
      seen.has(omission.eventId) ||
      byId.get(omission.eventId)?.requiredContext === true ||
      byId.get(omission.eventId)?.sequence !== omission.sequence ||
      (excluded.has(omission.eventId)
        ? omission.reason !== "userExcluded"
        : omission.reason !== "sizeBudget")
    )
      mismatch();
    seen.add(omission.eventId);
  }
  if (seen.size !== byId.size) mismatch();
}
