import { useEffect, useRef, useState } from "react";
import { RefreshCw, TriangleAlert } from "lucide-react";
import type { CoordinatorApi, RecoveryIssueCode, RecoveryStatus } from "@codeswitchos/shared";

const issueText: Record<RecoveryIssueCode, string> = {
  invalidRecord: "A saved record could not be read.",
  missingExecution: "The original execution record is missing.",
  missingContext: "The original context record is missing.",
  missingJournal: "The original delivery journal is missing.",
  invalidEvidence: "Saved delivery evidence could not be verified.",
  ineligibleHistory: "This record needs separate execution reconciliation.",
  invalidWorkerHistory: "Saved worker preparation, review or consent evidence could not be verified.",
};

const active = (status: RecoveryStatus) => status.phase === "running" || status.phase === "idle";

export function Recovery({ api }: { api: CoordinatorApi }) {
  const [status, setStatus] = useState<RecoveryStatus | null>(null);
  const [failure, setFailure] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [refresh, setRefresh] = useState(0);
  const latest = useRef<RecoveryStatus | null>(null);
  const request = useRef(0);
  const mounted = useRef(true);
  const busyRef = useRef(false);

  useEffect(() => {
    mounted.current = true;
    return () => { mounted.current = false; request.current += 1; };
  }, []);

  const accept = (next: RecoveryStatus) => {
    const previous = latest.current;
    const oldView = previous?.recovery;
    const newView = next.recovery;
    if (oldView) {
      if (!newView) return;
      if (newView.coreGeneration < oldView.coreGeneration) return;
      if (newView.coreGeneration === oldView.coreGeneration) {
        if (newView.coreInstance !== oldView.coreInstance || newView.revision < oldView.revision) return;
      }
    }
    latest.current = next;
    setStatus(next);
  };

  useEffect(() => {
    if (api.transport !== "native") return;
    let live = true;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const sequence = ++request.current;
    const poll = async () => {
      try {
        const next = await api.getRecoveryStatus();
        if (!live || sequence !== request.current) return;
        accept(next);
        setFailure(null);
        if (latest.current && active(latest.current)) timer = setTimeout(() => void poll(), 500);
      } catch {
        if (live && sequence === request.current) {
          setFailure("Recovery status could not be loaded. Refresh to check saved progress.");
        }
      }
    };
    void poll();
    return () => { live = false; clearTimeout(timer); };
  }, [api, refresh]);

  const retry = async () => {
    if (busyRef.current) return;
    busyRef.current = true;
    setBusy(true);
    const sequence = ++request.current;
    try {
      const next = await api.retryRecovery();
      if (!mounted.current || sequence !== request.current) return;
      accept(next);
      setFailure(null);
      setRefresh((value) => value + 1);
    } catch {
      if (mounted.current && sequence === request.current) {
        setFailure("Recovery could not continue. Refresh its status before retrying.");
      }
    } finally {
      busyRef.current = false;
      if (mounted.current) setBusy(false);
    }
  };

  if (api.transport !== "native") return (
    <section className="empty-panel">
      <h2>Saved history recovery</h2>
      <p>Open the desktop app to inspect recovery of encrypted project history.</p>
    </section>
  );

  const result = status?.recovery;
  const running = status && active(status);
  const needsAttention = result?.phase === "needsAttention";
  const title = !status ? "Loading recovery status…"
    : status.phase === "retryRequired" ? "History recovery was interrupted"
    : running ? "Checking saved work"
    : needsAttention ? "Some saved work needs review"
    : "Saved history checked";

  return (
    <section className="recovery-panel" aria-labelledby="recovery-heading">
      <div className="recovery-heading">
        <div>
          <h2 id="recovery-heading">{title}</h2>
          <p>Recovery checks saved delivery, worker preparation and consent evidence. Stopped work stays stopped.</p>
        </div>
        <button className="button secondary" disabled={busy} onClick={() => setRefresh((value) => value + 1)}>
          <RefreshCw size={15} aria-hidden /> Refresh recovery
        </button>
      </div>
      {failure && <p className="error-banner" role="alert"><TriangleAlert size={17} aria-hidden />{failure}</p>}
      {running && <p role="status">
        {result?.phase === "interruptingApprovals" ? "Closing requests from the previous session…"
          : result?.phase === "recoveringWorkerHistory" ? "Checking saved worker preparation, reviews and consent…"
            : "Restoring verified delivery history…"}
      </p>}
      {result && <>
        <dl className="recovery-counts">
          <div><dt>Records checked</dt><dd>{result.inspectedRecords}</dd></div>
          <div><dt>Requests interrupted</dt><dd>{result.interruptedApprovals}</dd></div>
          <div><dt>Deliveries recovered</dt><dd>{result.reconciledDeliveries}</dd></div>
          <div><dt>Worker histories checked</dt><dd>{result.reconciledWorkerHistories}</dd></div>
          <div><dt>Need review</dt><dd>{result.unresolvedRecords}</dd></div>
        </dl>
        {running && result.current && result.current.totalObservations > 0 && <p>
          Current delivery: {result.current.scannedObservations} of {result.current.totalObservations} saved observations checked.
        </p>}
        {result.issues.length > 0 && <div className="recovery-issues">
          <h3>Unresolved records</h3>
          <ul>{result.issues.map((issue, index) => <li key={`${issue.dispatchId}-${index}`}>
            <p>{issueText[issue.code] ?? "This saved record needs review."}</p>
            {issue.actionId && <small>Action <code>{issue.actionId}</code></small>}
          </li>)}</ul>
          {result.issuesTruncated && <p>Showing a limited sample. The total above includes all unresolved records.</p>}
        </div>}
      </>}
      {status?.phase === "retryRequired" && <div className="recovery-retry">
        <p role="alert">The last operation is saved. Retrying continues that operation without resending provider input.</p>
        <button className="button primary" disabled={busy} onClick={() => void retry()}>
          {busy ? "Retrying…" : "Retry history recovery"}
        </button>
      </div>}
      {status?.phase === "finished" && <p>
        {needsAttention ? "Affected work remains unavailable until its evidence and execution state are reconciled." : "No provider input was resent and no work was resumed."}
      </p>}
    </section>
  );
}
