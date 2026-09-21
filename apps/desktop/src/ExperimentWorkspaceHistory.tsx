import { useEffect, useRef, useState } from "react";
import type { CoordinatorApi, ExperimentWorkspacePhase, ExperimentWorkspaceView } from "@codeswitchos/shared";
import { validateExperimentWorkspace } from "./experiment-workspace-validation";

type Api = Pick<CoordinatorApi, "transport" | "getExperimentWorkspace">;
type Saved = { view: ExperimentWorkspaceView; readAt: string };
// One bounded snapshot per API, weakly retained across navigation. This cache
// preserves known facts; it is neither a live owner nor an execution capability.
const saved = new WeakMap<Api, Saved>();
const labels: Record<ExperimentWorkspacePhase, string> = {
  intent: "Workspace intent saved", allocationStarted: "Allocation may have started",
  allocationObserved: "Allocation evidence saved", preparationStarted: "Preparation may have started",
  preparedEvidence: "Preparation evidence saved", reconciliationRequired: "Reconciliation required",
  stoppedBeforeEffects: "Stop before effects recorded",
};

export function ExperimentWorkspaceHistory({ api, browser }: { api: Api; browser: boolean }) {
  const owner = { api, browser };
  const current = useRef(owner); current.current = owner;
  const serial = useRef(0); const inFlight = useRef(false);
  const [state, setState] = useState<{ owner: typeof owner; snapshot: Saved | null; loading: boolean; failed: boolean } | null>(null);
  const matches = (candidate: typeof owner) => candidate.api === current.current.api && candidate.browser === current.current.browser;
  const disabled = browser || api.transport !== "native";
  useEffect(() => {
    serial.current += 1; inFlight.current = false;
    setState({ owner: { api, browser }, snapshot: browser || api.transport !== "native" ? null : saved.get(api) ?? null, loading: false, failed: false });
    return () => { serial.current += 1; inFlight.current = false; };
  }, [api, browser]);
  const visible = state && matches(state.owner) ? state : null;
  const refresh = async () => {
    if (disabled || inFlight.current) return;
    const ticket = ++serial.current; inFlight.current = true;
    setState({ owner, snapshot: saved.get(api) ?? null, loading: true, failed: false });
    try {
      const incoming = await api.getExperimentWorkspace();
      if (ticket !== serial.current || !matches(owner)) return;
      const view = validateExperimentWorkspace(incoming, saved.get(api)?.view ?? null);
      const snapshot = { view, readAt: new Date().toISOString() };
      saved.set(api, snapshot);
      setState({ owner, snapshot, loading: false, failed: false });
    } catch {
      if (ticket === serial.current && matches(owner)) setState({ owner, snapshot: saved.get(api) ?? null, loading: false, failed: true });
    } finally { if (ticket === serial.current && matches(owner)) inFlight.current = false; }
  };
  const view = visible?.snapshot?.view; const r = view?.reserved; const j = view?.journal;
  return <section className="card" aria-label="Experiment workspace history">
    <h2>Experiment workspace history</h2>
    <p>Saved allocation and fixture preparation observations for the app’s reserved experiment.</p>
    <button className="button secondary" disabled={disabled || visible?.loading} onClick={() => void refresh()}>
      {visible?.loading ? "Reading workspace history…" : "Refresh workspace history"}
    </button>
    {disabled ? <p>Workspace history is available in the desktop app.</p> : <>
      {!view && !visible?.failed && <p>Refresh to read the saved workspace journal.</p>}
      {visible?.failed && <p role="alert">Workspace history could not be verified. Previously verified history and original IDs are retained; no reservation or workspace has been reset.</p>}
      {view && <>
        <p>Saved facts last read <time dateTime={visible!.snapshot!.readAt}>{new Date(visible!.snapshot!.readAt).toLocaleString()}</time>.</p>
        {(visible?.loading || visible?.failed) && <p>Showing the last verified workspace history.</p>}
        {view.state === "empty" ? <h3>No saved reservation or workspace journal</h3> : <>
          <h3>{j ? labels[j.phase] : "Reservation saved; no workspace journal"}</h3>
          {!j && <p>A missing journal does not establish whether an owner exists, whether effects occurred, or whether the workspace is safe to reuse.</p>}
          <dl className="account-facts">
            <div><dt>Experiment</dt><dd><code>{r!.identity.experimentId}</code></dd></div>
            <div><dt>Original reservation command</dt><dd><code>{r!.commandId}</code></dd></div>
            <div><dt>Volume</dt><dd><code>{r!.identity.volumeId}</code></dd></div>
            <div><dt>Workspace</dt><dd><code>{r!.identity.workspaceId}</code></dd></div>
          </dl>
          <p>Reserved disk policy budget: 256 MiB. This is not a measurement of allocated disk space.</p>
          {j && <>
            <p>Journal revision {j.revision}. {j.stopRequested ? "Stop recorded." : "No Stop recorded in this journal snapshot."}</p>
            <p>Allocation may have started: {j.allocationMayHaveStarted ? "yes" : "not recorded"}. Preparation may have started: {j.preparationMayHaveStarted ? "yes" : "not recorded"}.</p>
            <p>Saved progress and Stop records do not prove that native work has finished or that retained resources are released.</p>
            <details><summary>Workspace journal source and observations</summary>
              <p>Command <code>{j.source.commandId}</code></p>
              <p>Event <code>{j.source.eventId}</code> · sequence {j.source.eventSequence} · source revision {j.source.revision}.</p>
              <p>Allocation digest: {j.allocationDigest ? <code>{j.allocationDigest}</code> : "not recorded"}.</p>
              <p>Preparation digest: {j.preparationDigest ? <code>{j.preparationDigest}</code> : "not recorded"}.</p>
              {j.preparationFixtureManifestDigest && <p>Preparation fixture digest: <code>{j.preparationFixtureManifestDigest}</code></p>}
              <p>These digests summarize saved backend observations. They do not establish current physical state or qualification.</p>
            </details>
          </>}
          <details><summary>Original reservation source</summary>
            <p>Command <code>{r!.source.commandId}</code></p>
            <p>Event <code>{r!.source.eventId}</code> · sequence {r!.source.eventSequence} · source revision {r!.source.revision}.</p>
            <p>Original core <code>{r!.identity.coreInstance}</code> · generation {r!.identity.coreGeneration}.</p>
            <p>Reservation digest: <code>{r!.identity.reservationDigest}</code></p>
            <p>Candidate digest: <code>{r!.identity.candidateTemplateDigest}</code></p>
            <p>Fixture digest: <code>{r!.identity.fixtureManifestDigest}</code></p>
          </details>
        </>}
        <details><summary>Read provenance</summary>
          <p>Reader core <code>{view.readCoreInstance}</code> · generation {view.readCoreGeneration}.</p>
          <p>A different reader after restart does not recreate the original workspace owner.</p>
        </details>
      </>}
    </>}
    <p className="fine-print">Read-only history. Execution and qualification remain unavailable. This panel starts no work and offers no cleanup or release operation.</p>
  </section>;
}
