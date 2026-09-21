import { useEffect, useRef, useState } from "react";
import { RefreshCw, ShieldCheck, TriangleAlert } from "lucide-react";
import { WorkerInputRequests } from "./WorkerInputRequests";
import type {
  ApprovalRequestView, ApprovalTurnView, CoordinatorApi, ToolDecision,
  ToolDecisionInput, ToolDecisionReceipt,
} from "@codeswitchos/shared";

// Retain exact unresolved IPC requests through navigation. This stores only UI
// intent in memory; durable receipts and all authority belong to the core owner.
const pendingByApi = new WeakMap<CoordinatorApi, Map<string, ToolDecisionInput>>();
const choiceText: Record<ToolDecision, string> = { approveOnce: "Approve once", deny: "Deny", stop: "Stop task" };
const responseText: Record<ApprovalRequestView["response"], string> = {
  none: "No response sent", intent: "Decision saved; response pending", claimed: "Response submission started",
  written: "Response written", uncertain: "Response delivery uncertain",
};
const receiptText: Record<ToolDecisionReceipt["state"], string> = {
  queued: "Decision queued", applying: "Saving decision", applied: "Decision saved",
  rejected: "Decision could not be applied", reconciliationRequired: "Decision outcome needs reconciliation; no response will be replayed", retryRequired: "Decision needs an exact retry",
};
const text = (value: unknown): string | null => typeof value === "string"
  ? value.slice(0, 32768).replace(/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f]/g, "") : null;
function Review({ request }: { request: ApprovalRequestView }) {
  const review = request.review && typeof request.review === "object" && !Array.isArray(request.review)
    ? request.review as Record<string, unknown> : {};
  if (request.detailsOmitted) return <p>Request details are unavailable. This request cannot be approved here.</p>;
  const command = text(review.command);
  const cwd = text(review.cwd);
  const reason = text(review.reason);
  const files = Array.isArray(review.files) ? review.files.slice(0, 128) : [];
  return <div className="tool-review">
    {command !== null && <><h4>Command</h4><pre>{command}</pre></>}
    {cwd !== null && <p><strong>Working directory:</strong> <code>{cwd}</code></p>}
    {reason && <p>{reason}</p>}
    {files.map((file: unknown, index) => {
      if (!file || typeof file !== "object" || Array.isArray(file)) return null;
      const item = file as Record<string, unknown>;
      return <div key={index}><h4>{text(item.kind)} · {text(item.path) ?? "File change"}</h4><pre>{text(item.diff) ?? "Diff unavailable"}</pre></div>;
    })}
    <small>Sensitive values may be redacted. Your decision is bound to the original exact request.</small>
  </div>;
}

export function ToolApprovals({ api }: { api: CoordinatorApi }) {
  const [turns, setTurns] = useState<ApprovalTurnView[]>([]);
  const [receipts, setReceipts] = useState<Record<string, ToolDecisionReceipt>>({});
  const [failure, setFailure] = useState<string | null>(null);
  const [historyFailure, setHistoryFailure] = useState<string | null>(null);
  const [ready, setReady] = useState(false);
  const [refresh, setRefresh] = useState(0);
  const [busy, setBusy] = useState(false);
  const [historyBusy, setHistoryBusy] = useState(false);
  const [nextCursor, setNextCursor] = useState<string | null>(null);
  const [clock, setClock] = useState(Date.now());
  const [, setPendingRevision] = useState(0);
  const mounted = useRef(true);
  const busyRef = useRef(false);
  const historyBusyRef = useRef(false);
  const liveSnapshotKnown = useRef(false);
  const sequence = useRef(0);
  const historySequence = useRef(0);
  const liveTurns = useRef<ApprovalTurnView[]>([]);
  const history = useRef(new Map<string, ApprovalTurnView>());
  const cursorInitialized = useRef(false);
  const latestReceipts = useRef(new Map<string, ToolDecisionReceipt>());
  const current = useRef(new Map<string, ApprovalTurnView>());
  let pending = pendingByApi.get(api);
  if (!pending) { pending = new Map(); pendingByApi.set(api, pending); }
  const retained = pending;

  useEffect(() => {
    mounted.current = true;
    return () => { mounted.current = false; sequence.current += 1; historySequence.current += 1; };
  }, []);

  useEffect(() => {
    if (api.transport !== "native") return;
    const timer = setInterval(() => setClock(Date.now()), 1000);
    return () => clearInterval(timer);
  }, [api]);

  const acceptReceipt = (receipt: ToolDecisionReceipt) => {
    if (receipt.commandId !== receipt.request.commandId) return;
    const prior = latestReceipts.current.get(receipt.commandId);
    if (prior && (prior.state === "applied" || prior.state === "rejected")) return;
    if (prior?.state === "reconciliationRequired" && receipt.state !== "applied" && receipt.state !== "rejected") return;
    if (prior && Object.keys(prior.request).some((key) =>
      prior.request[key as keyof ToolDecisionInput] !== receipt.request[key as keyof ToolDecisionInput])) return;
    latestReceipts.current.set(receipt.commandId, receipt);
    if (receipt.state === "queued" || receipt.state === "applying" || receipt.state === "retryRequired") {
      retained.set(receipt.commandId, receipt.request);
    } else retained.delete(receipt.commandId);
    setReceipts((old) => ({ ...old, [receipt.commandId]: receipt }));
    setPendingRevision((revision) => revision + 1);
  };
  const merge = (live: ApprovalTurnView[]) => {
    const liveById = new Map(live.map((turn) => [turn.dispatchId, turn]));
    const merged = new Map(history.current);
    for (const turn of live) merged.set(turn.dispatchId, turn);
    for (const [id, turn] of merged) {
      const prior = current.current.get(id);
      const facts = prior && turn.revision < prior.revision ? prior : turn;
      const owner = liveById.get(id);
      // A cached higher revision preserves facts, never an evicted live owner.
      // Only the latest successful live snapshot can supply actionable flags.
      const isLive = owner?.live === true;
      merged.set(id, {
        ...facts, live: isLive, phase: owner?.phase ?? facts.phase,
        commands: owner?.commands ?? [],
        requests: facts.requests.map((request) => {
          const fresh = owner?.requests.find((candidate) => candidate.approvalId === request.approvalId);
          const matches = fresh?.revision === request.revision && fresh.identityDigest === request.identityDigest;
          return { ...request,
            userDecisionAvailable: isLive && matches && fresh.userDecisionAvailable,
            approveOnceAvailable: isLive && matches && fresh.approveOnceAvailable,
          };
        }),
      });
    }
    current.current = merged;
    setTurns([...merged.values()]);
    for (const turn of live) for (const receipt of turn.commands) acceptReceipt(receipt);
    if (liveSnapshotKnown.current) for (const input of [...retained.values()]) {
      const owner = liveById.get(input.dispatchId);
      if (owner?.commands.some((receipt) => receipt.commandId === input.commandId)) continue;
      const request = owner?.requests.find((candidate) => candidate.approvalId === input.approvalId);
      if (!owner?.live || !request?.userDecisionAvailable || request.deadlineMs <= Date.now()
        || request.identityDigest !== input.identityDigest || request.revision !== input.expectedRevision) {
        // This snapshot cannot prove whether an earlier IPC request committed.
        // It does prove no matching actionable owner remains for its exact retry.
        acceptReceipt({ commandId: input.commandId, request: input, state: "reconciliationRequired", message: null });
      }
    }
  };

  useEffect(() => {
    if (api.transport !== "native") return;
    let live = true;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const id = ++sequence.current;
    const poll = async () => {
      try {
        const active = await api.getToolApprovals();
        if (!live || id !== sequence.current) return;
        liveSnapshotKnown.current = true;
        liveTurns.current = active;
        merge(active);
        setFailure(null); setReady(true); setClock(Date.now());
        timer = setTimeout(() => void poll(), 750);
      } catch {
        if (live && id === sequence.current) {
          setFailure("Tool requests could not be loaded. Refresh to check their saved state.");
        }
      }
    };
    void poll();
    return () => { live = false; clearTimeout(timer); };
    // Poll ownership belongs to this effect; changing view state must not start another poll.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [api, refresh]);

  useEffect(() => {
    if (api.transport !== "native") return;
    let live = true;
    const id = ++historySequence.current;
    void api.getToolApprovalHistory({ projectId: null, after: null, limit: 16 }).then((page) => {
      if (!live || id !== historySequence.current) return;
      for (const turn of page.turns) history.current.set(turn.dispatchId, turn);
      if (!cursorInitialized.current) {
        setNextCursor(page.nextCursor); cursorInitialized.current = true;
      }
      merge(liveTurns.current); setHistoryFailure(null);
    }).catch(() => {
      if (live && id === historySequence.current) {
        setHistoryFailure("Saved request history could not be loaded. Live requests remain available.");
      }
    });
    return () => { live = false; };
  }, [api, refresh]);

  const submit = async (request: ToolDecisionInput) => {
    if (busyRef.current) return;
    busyRef.current = true; setBusy(true);
    retained.set(request.commandId, request); setPendingRevision((revision) => revision + 1);
    try {
      const receipt = await api.decideToolRequest(request);
      if (receipt.commandId !== request.commandId || JSON.stringify(receipt.request) !== JSON.stringify(request)) {
        // Object key order is not contractual; compare the exact typed values.
        if (receipt.commandId !== request.commandId || Object.keys(request).some((key) =>
          receipt.request[key as keyof ToolDecisionInput] !== request[key as keyof ToolDecisionInput])) {
          throw new Error("Mismatched decision response");
        }
      }
      // Preserve the API-scoped retry even if navigation discards this response.
      if (receipt.commandId === request.commandId && (receipt.state === "applied" || receipt.state === "rejected" || receipt.state === "reconciliationRequired")) {
        retained.delete(request.commandId);
      }
      if (!mounted.current) return;
      acceptReceipt(receipt); setFailure(null); setRefresh((value) => value + 1);
    } catch {
      if (mounted.current) setFailure("The decision response is unknown. Retry the same decision to check its original result.");
    } finally {
      busyRef.current = false;
      if (mounted.current) setBusy(false);
    }
  };
  const decide = (turn: ApprovalTurnView, request: ApprovalRequestView, choice: ToolDecision) => void submit({
    dispatchId: turn.dispatchId, approvalId: request.approvalId,
    expectedRevision: request.revision, identityDigest: request.identityDigest,
    commandId: crypto.randomUUID(), choice,
  });
  const more = async () => {
    if (!nextCursor || historyBusyRef.current) return;
    historyBusyRef.current = true; setHistoryBusy(true);
    const id = ++historySequence.current;
    try {
      const page = await api.getToolApprovalHistory({ projectId: null, after: nextCursor, limit: 16 });
      if (!mounted.current || id !== historySequence.current) return;
      for (const turn of page.turns) history.current.set(turn.dispatchId, turn);
      setNextCursor(page.nextCursor); merge(liveTurns.current);
      setHistoryFailure(null);
    } catch {
      if (mounted.current) setHistoryFailure("Older requests could not be loaded. Their saved state has not changed.");
    } finally {
      historyBusyRef.current = false;
      if (mounted.current) setHistoryBusy(false);
    }
  };

  if (api.transport !== "native") return <><section className="empty-panel">
    <h2>Native tool requests</h2><p>Open the desktop app to review managed tool requests and saved decisions.</p>
  </section><WorkerInputRequests api={api} /></>;

  const unknown = [...retained.values()].filter((request) => !receipts[request.commandId]
    || receipts[request.commandId].state === "retryRequired");
  return <><section className="tool-approvals" aria-labelledby="tool-approval-heading">
    <div className="recovery-heading"><div><h2 id="tool-approval-heading">Tool requests and decisions</h2>
      <p>Review each effect within the task’s existing scope. A written response does not prove the tool succeeded.</p></div>
      <button className="button secondary" disabled={busy} onClick={() => setRefresh((value) => value + 1)}><RefreshCw size={15} aria-hidden /> Refresh requests</button>
    </div>
    {failure && <p className="error-banner" role="alert"><TriangleAlert size={16} aria-hidden />{failure}</p>}
    {historyFailure && <p className="error-banner" role="alert">{historyFailure}</p>}
    {!ready && !failure && <p role="status">Loading saved requests…</p>}
    {unknown.map((request) => <div className="tool-retry" key={request.commandId}>
      <p>{choiceText[request.choice]} for request <code>{request.approvalId}</code> needs confirmation of its saved result.</p>
      <button className="button secondary" disabled={busy} onClick={() => void submit(request)}>Retry same decision</button>
    </div>)}
    {ready && turns.every((turn) => turn.requests.length === 0) && <div className="empty-panel">
      <ShieldCheck size={26} aria-hidden /><h3>No recorded tool requests</h3><p>Requests appear here when an eligible managed task asks for a tool decision.</p>
    </div>}
    {turns.filter((turn) => turn.requests.length > 0).map((turn) => <section className="tool-turn" key={turn.dispatchId}>
      <header><h3>Task <code>{turn.actionId}</code></h3><span>{turn.live ? "Live task" : "Saved history · decisions unavailable"}</span></header>
      <p className="tool-project">Project <code>{turn.projectId}</code></p>
      {turn.error && <p role="alert">This task needs reconciliation. Its previous work remains recorded.</p>}
      {turn.requests.map((request) => {
        const unresolved = [...retained.values()].some((input) => input.dispatchId === turn.dispatchId && input.approvalId === request.approvalId);
        const commands = Object.values(receipts).filter((receipt) => receipt.request.dispatchId === turn.dispatchId && receipt.request.approvalId === request.approvalId);
        const alreadyApplied = commands.some((receipt) => receipt.state === "applied");
        const available = !failure && turn.live && request.userDecisionAvailable && request.validity === "pending" && !request.decision
          && !request.nativeResolved && request.deadlineMs > clock && !unresolved && !alreadyApplied;
        return <article className="tool-request" key={request.approvalId}>
          <div className="tool-request-state"><strong>{request.decision ? choiceText[request.decision] : request.validity === "interrupted" ? "Interrupted after restart" : request.validity === "invalidated" ? "Request closed" : request.deadlineMs <= clock ? "Request expired" : !turn.live ? "Saved request · no live owner" : "Awaiting a decision"}</strong>
            <span>{responseText[request.response]}</span></div>
          <Review request={request} />
          {request.nativeResolved && <p>The provider reported this request resolved.</p>}
          {commands.map((receipt) => <p role="status" key={receipt.commandId}>{receiptText[receipt.state]}</p>)}
          {available && !request.approveOnceAvailable && <p>Approval is unavailable under the current tool scope. You can deny the request or stop the task.</p>}
          {available && <div className="tool-actions">
            <button className="button primary" disabled={busy || request.detailsOmitted || !request.approveOnceAvailable} onClick={() => decide(turn, request, "approveOnce")}>Approve once</button>
            <button className="button secondary" disabled={busy} onClick={() => decide(turn, request, "deny")}>Deny</button>
            <button className="button secondary" disabled={busy} onClick={() => decide(turn, request, "stop")}>Stop task</button>
          </div>}
          {!available && request.validity === "pending" && !request.decision && <p>Further decisions are unavailable while this request is closed, expired, or being reconciled.</p>}
        </article>;
      })}
    </section>)}
    {nextCursor && <button className="button secondary" disabled={historyBusy} onClick={() => void more()}>Load older requests</button>}
  </section><WorkerInputRequests api={api} /></>;
}
