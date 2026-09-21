import { useEffect, useId, useRef, useState } from "react";
import type {
  CoordinatorApi,
  DependencyArtifact,
  DependencyCommand,
  DependencyEdgeView,
  DependencyInvalidationReason,
  DependencyOverview,
  DependencyOwnerView,
  DependencyRetryRequest,
  PrepareDependencyRequest,
} from "@codeswitchos/shared";
import {
  dependencyKey,
  sameDependency,
  validateDependencyArtifacts,
  validateDependencyLookup,
  validateDependencyOverview,
  validateDependencyOwner,
  validateDependencyReceipt,
  validateDependencyRetry,
} from "./dependency-inputs-validation";

type Pending<T> = {
  request: T;
  inFlight: boolean;
  absentTerminal: boolean
};
type Retained = {
  change: Pending<DependencyCommand> | null;
  prepare: Pending<PrepareDependencyRequest> | null;
  retries: Map<string, Pending<DependencyRetryRequest>>;
  owners: Map<string, DependencyOwnerView>;
  overview: DependencyOverview | null;
  epoch: number;
  ownerEpoch: number;
  notice: string | null;
};
const retained = new WeakMap<CoordinatorApi, Retained>();
function cacheFor(api: CoordinatorApi): Retained {
  let cache = retained.get(api);
  if (!cache) {
    cache = {
      change: null,
      prepare: null,
      retries: new Map(),
      owners: new Map(),
      overview: null,
      epoch: 0,
      ownerEpoch: 0,
      notice: null
    };
    retained.set(api, cache);
  }
  return cache;
}
const errorText = (e: unknown) => e instanceof Error ? e.message : "Dependency input could not be read. Original requests remain retained.";

export function DependencyInputs({ api, projectId }: {
  api: CoordinatorApi;
  projectId: string | null
}) {
  const cache = cacheFor(api);
  const [overview, setOverview] = useState<DependencyOverview | null>(null);
  const [fresh, setFresh] = useState(false);
  const [ownerFresh, setOwnerFresh] = useState(false);
  const [reading, setReading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [ownerNotice, setOwnerNotice] = useState<string | null>(null);
  const refreshButton = useRef<HTMLButtonElement>(null);
  const [, redraw] = useState(0);
  const mount = useRef({
    api,
    projectId,
    epoch: 0,
    active: false
  });
  const readSerial = useRef(0);
  const returnFocus = (trigger: HTMLButtonElement | undefined, ticket: typeof mount.current) => {
    if (trigger && document.activeElement === trigger && mount.current === ticket && ticket.active) {
      refreshButton.current?.focus();
    }
  };

  const visible = (ticket: typeof mount.current) => mount.current === ticket && ticket.active;
  const update = () => {
    if (mount.current.active && mount.current.api === api) redraw(v => v + 1);
  };
  const invalidate = () => {
    cache.epoch += 1;
    cache.ownerEpoch += 1;
    if (mount.current.api === api && mount.current.active) setFresh(false);
  };

  const refresh = async () => {
    if (api.transport !== "native" || !projectId) return;
    const ticket = mount.current, serial = ++readSerial.current, epoch = cache.epoch;
    setReading(true);
    try {
      const value = await api.getDependencyInputs({ expectedProjectId: projectId });
      const next = validateDependencyOverview(value, projectId, cache.overview?.projectId === projectId ? cache.overview : undefined);
      if (!visible(ticket) || serial !== readSerial.current || epoch !== cache.epoch) return;
      cache.overview = next;
      setOverview(next);
      setFresh(true);
      setError(null);
    } catch (e) {
      if (visible(ticket) && serial === readSerial.current) {
        setFresh(false);
        setError(errorText(e));
      }
    } finally {
      if (visible(ticket) && serial === readSerial.current) setReading(false);
    }
  };
  useEffect(() => {
    const ticket = {
      api,
      projectId,
      epoch: mount.current.epoch + 1,
      active: true
    };
    mount.current = ticket;
    setOverview(null);
    setOwnerNotice(null);
    setFresh(false);
    setOwnerFresh(false);
    setError(null);
    setReading(false);
    return () => {
      ticket.active = false;
      readSerial.current += 1;
    };
    // Scope is captured before each read; no response can retarget a command.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [api, projectId]);
  useEffect(() => {
    if (api.transport !== "native") return;
    let active = true;
    let timer: ReturnType<typeof setTimeout>;
    const poll = async () => {
      const epoch = cache.ownerEpoch;
      try {
        const raw = await api.getDependencyWorkspaceOwners();
        if (!Array.isArray(raw) || raw.length > 64) throw new Error("Invalid workspace owner list.");
        const next = raw.map(v => validateDependencyOwner(v, undefined, cache.owners.get(v.owner?.job?.jobId)));
        if (new Set(next.map(v => v.owner.job.jobId)).size !== next.length) throw new Error("Duplicate workspace owner.");
        if (!active || epoch !== cache.ownerEpoch) return;
        if ([...cache.owners.values()].some(old => old.owner.live && !next.some(v => v.owner.job.jobId === old.owner.job.jobId))) throw new Error("Original live owner disappeared from the status snapshot.");
        for (const view of next) {
          if (view.request.scope.selection.expectedProjectId !== projectId) continue;
          const old = cache.owners.get(view.owner.job.jobId);
          if (old && old.owner.phase === view.owner.phase
            && old.owner.live === view.owner.live
            && old.terminalUncertainty === view.terminalUncertainty
            && old.acknowledgementPending === view.acknowledgementPending
            && old.owner.error === view.owner.error) continue;
          const name = cache.overview?.edges.find(edge =>
            edge.scope.consumerAssignmentId === view.request.scope.consumerAssignmentId
          )?.consumerTitle ?? "Dependent repository";
          if (view.terminalUncertainty) setOwnerNotice(`${name}: preparation needs recovery. Use Stop before continuing.`);
          else if (view.acknowledgementPending) setOwnerNotice(`${name}: preparation save needs recovery.`);
          else if (view.owner.phase === "ready") setOwnerNotice(`${name}: repository prepared. Open Worker turns to review runtime availability and input.`);
          else if (view.owner.phase === "cancellationRequested") setOwnerNotice(`${name}: Stop requested. Waiting for preparation to end.`);
          else if (!view.owner.live) setOwnerNotice(`${name}: preparation session ended.`);
          else if (view.owner.error) setOwnerNotice(`${name}: ${view.owner.error}`);
        }
        const merged = new Map(cache.owners);
        for (const view of next) merged.set(view.owner.job.jobId, view);
        if (merged.size > 64) throw new Error("Workspace owner limit exceeded.");
        cache.owners = merged;
        if (cache.prepare && next.some(v => sameDependency(v.request, cache.prepare!.request))) cache.prepare = null;
        setOwnerFresh(true);
        update();
      } catch {
        if (active && epoch === cache.ownerEpoch) setOwnerFresh(false);
      } finally {
        if (active) timer = setTimeout(poll, 750);
      }
    };
    void poll();
    return () => {
      active = false;
      clearTimeout(timer);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [api, cache, projectId]);

  const change = async (request: DependencyCommand) => {
    if (cache.change?.inFlight || (cache.change && !sameDependency(cache.change.request, request))) return;
    const pending = cache.change ?? {
      request,
      inFlight: false,
      absentTerminal: false
    };
    pending.inFlight = true;
    pending.absentTerminal = false;
    cache.change = pending;
    invalidate();
    update();
    setError(null);
    try {
      const receipt = validateDependencyReceipt(await api.changeDependencyInput(pending.request), pending.request);
      if (cache.change === pending) cache.change = null;
      cache.notice = `Saved ${receipt.record.state} input for project ${request.scope.selection.expectedProjectId}; edge revision ${receipt.record.revision}.`;
      invalidate();
    } catch {
      if (mount.current.active && mount.current.api === api) setError("The selection reply is uncertain. Check the original command receipt before replacing it.");
    } finally {
      pending.inFlight = false;
      update();
    }
  };
  const recover = async (trigger: HTMLButtonElement) => {
    const ticket = mount.current;
    const pending = cache.change;
    if (!pending || pending.inFlight) return;
    pending.inFlight = true;
    update();
    try {
      const result = validateDependencyLookup(await api.getDependencyInputReceipt(pending.request), pending.request);
      if (result.receipt) {
        if (cache.change === pending) {
          returnFocus(trigger, ticket);
          cache.change = null;
        }
        cache.notice = `Recovered original ${result.receipt.record.state} receipt for project ${pending.request.scope.selection.expectedProjectId}. Refresh that project's current input separately.`;
        invalidate();
      } else {
        pending.absentTerminal = result.attempt === "terminal";
        cache.notice = pending.absentTerminal
          ? "The original attempt is terminal and no saved receipt exists. You may explicitly retire this request or retry its exact original scope."
          : "No saved receipt was observed. The original attempt is running or unavailable; this does not authorize replacing it.";
      }
    } catch (e) {
      if (mount.current.active && mount.current.api === api) setError(errorText(e));
    }
    finally {
      pending.inFlight = false;
      update();
    }
  };
  const prepare = async (request: PrepareDependencyRequest, trigger?: HTMLButtonElement) => {
    const ticket = mount.current;
    if (cache.prepare?.inFlight || (cache.prepare && !sameDependency(cache.prepare.request, request))) return;
    const pending = cache.prepare ?? {
      request,
      inFlight: false,
      absentTerminal: false
    };
    pending.inFlight = true;
    cache.prepare = pending;
    invalidate();
    update();
    setError(null);
    try {
      const result = validateDependencyOwner(await api.prepareDependencyWorkspace(pending.request), pending.request);
      const previous = cache.owners.get(result.owner.job.jobId);
      // A late command receipt cannot reverse a newer owner/Stop observation.
      if (!previous || result.owner.revision >= previous.owner.revision) cache.owners.set(result.owner.job.jobId, validateDependencyOwner(result, pending.request, previous));
      if (cache.prepare === pending) {
        returnFocus(trigger, ticket);
        cache.prepare = null;
      }
      cache.notice = `Preparation request ${result.owner.job.jobId} is saved. No worker runtime has started and no model input has been sent.`;
      invalidate();
    } catch {
      if (mount.current.active && mount.current.api === api) setError("The preparation reply is uncertain. Its exact artifact, scope and command are retained. Refresh owners or retry the original request.");
    } finally {
      pending.inFlight = false;
      update();
    }
  };
  const retryAck = async (view: DependencyOwnerView, trigger: HTMLButtonElement) => {
    const ticket = mount.current;
    const id = view.owner.job.jobId;
    const old = cache.retries.get(id);
    if (old?.inFlight || (!old && (!ownerFresh || !view.retryAvailable))) return;
    const pending = old ?? {
      request: {
        jobId: id,
        expectedRevision: view.owner.revision,
        commandId: crypto.randomUUID()
      },
      inFlight: false,
      absentTerminal: false
    };
    pending.inFlight = true;
    cache.retries.set(id, pending);
    cache.ownerEpoch += 1;
    update();
    try {
      validateDependencyRetry(await api.retryDependencyWorkspaceAck(pending.request), pending.request);
      returnFocus(trigger, ticket);
      cache.retries.delete(id);
      cache.ownerEpoch += 1;
      cache.notice = "Recovery of the original preparation save was requested. Wait for preparation status before continuing.";
      setOwnerFresh(false);
    } catch {
      if (mount.current.active && mount.current.api === api) setError("The save recovery reply is uncertain. Retry the original request to check its result.");
    } finally {
      pending.inFlight = false;
      update();
    }
  };

  if (api.transport !== "native") return null;
  const unresolved = cache.change;
  const pendingPreparation = cache.prepare;
  const scopeCurrent = mount.current.api === api && mount.current.projectId === projectId && overview?.projectId === projectId;
  const currentScope = (request: DependencyCommand | PrepareDependencyRequest) => fresh && scopeCurrent && overview?.edges.some(e => sameDependency(e.scope, request.scope));
  return <section className="workspace-preparation-panel" aria-label="Exact dependency inputs">
    <header>
      <h2>Exact dependency inputs</h2>
      <button
        ref={refreshButton}
        className="secondary-button"
        disabled={reading || !projectId}
        onClick={() => void refresh()}
      >Refresh dependency inputs</button>
    </header>
    <p>Choose a saved output version from the producing assignment before preparing the dependent assignment. Newer versions never replace your choice automatically.</p>
    <p>Preparation may wait until the producing assignment has safely stopped writing. Worker runtime checks and input confirmation are still required. Updating a repository after work begins is not yet supported.</p>
    {!projectId && <p>Select a saved project first.</p>}
    {projectId && !overview && <p>Refresh to see approved assignment dependencies and saved inputs.</p>}
    {error && <p role="alert">{error}</p>}
    {cache.notice && <p role="status">{cache.notice}</p>}
    <p role="status" aria-live="polite" aria-atomic="true">{ownerNotice}</p>
    {(!fresh || !scopeCurrent) && overview
      && <p>Saved input details are retained. Refresh before changing or preparing an input.</p>}
    {scopeCurrent && overview && !overview.edges.length && <p>The approved plan has no assignment dependencies.</p>}
    {scopeCurrent
      && overview?.edges.map(edge => <Edge
        key={dependencyKey(edge.scope)}
        api={api}
        edge={edge}
        enabled={fresh && scopeCurrent && !cache.change && !cache.prepare}
        onChange={request => void change(request)}
        onPrepare={request => void prepare(request)}
      />)}
    {unresolved
      && <article>
        <h3>Unresolved original selection</h3>
        <p>Project {unresolved.request.scope.selection.expectedProjectId} · Command {unresolved.request.commandId}</p>
        <button disabled={unresolved.inFlight} onClick={event => void recover(event.currentTarget)}>Check original selection receipt</button>
        <button
          disabled={unresolved.inFlight || !currentScope(unresolved.request)}
          onClick={() => void change(unresolved.request)}
        >Retry original selection</button>
        {unresolved.absentTerminal
          && <button
            disabled={unresolved.inFlight}
            onClick={event => {
              if (cache.change === unresolved && !unresolved.inFlight && unresolved.absentTerminal) {
                returnFocus(event.currentTarget, mount.current);
                cache.change = null;
                cache.notice = `Retired absent original command ${unresolved.request.commandId}. Refresh before creating a new request.`;
                invalidate();
                update();
              }
            }}
          >Retire absent original request</button>}
      </article>}
    {pendingPreparation
      && <article>
        <h3>Unresolved original preparation</h3>
        <p>Project {pendingPreparation.request.scope.selection.expectedProjectId} · Artifact {pendingPreparation.request.selected.artifact.artifactId} version {pendingPreparation.request.selected.artifact.revision}</p>
        <button
          disabled={pendingPreparation.inFlight || !currentScope(pendingPreparation.request)}
          onClick={event => void prepare(pendingPreparation.request, event.currentTarget)}
        >Retry original dependent preparation</button>
        <p>Preparation status will show whether this request completed. A saved record alone cannot resume preparation after the app restarts.</p>
      </article>}
    {[...cache.owners.values()].filter(v => v.request.scope.selection.expectedProjectId === projectId).map(view => <article key={view.owner.job.jobId}>
      <h3>Dependent workspace {view.owner.job.jobId}</h3>
      <p>Artifact {view.request.selected.artifact.artifactId} · exact version {view.request.selected.artifact.revision} · preparation {view.owner.phase}</p>
      {view.consumption
        && <p>Saved preparation {view.consumption.revision}: {view.consumption.phase}. Input snapshot {view.consumption.actualSnapshotId ?? "not observed"}.</p>}
      {view.owner.error && <p>{view.owner.error}</p>}
      {!ownerFresh && <p>Current preparation status is unavailable; use Stop in Preparation jobs below.</p>}
      {view.terminalUncertainty
        && <p>Preparation needs recovery and will not repeat automatically. Its files are retained; use Stop before taking further action.</p>}
      {(view.acknowledgementPending || cache.retries.has(view.owner.job.jobId))
        && <button
          disabled={Boolean(cache.retries.get(view.owner.job.jobId)?.inFlight)
            || (!cache.retries.has(view.owner.job.jobId) && (!ownerFresh || !view.retryAvailable))}
          onClick={event => void retryAck(view, event.currentTarget)}
        >{cache.retries.has(view.owner.job.jobId) ? "Retry original save recovery" : "Recover pending preparation save"}</button>}
      {ownerFresh && view.owner.live && view.owner.phase === "ready"
        && <p>The repository is prepared. Open Worker turns to check runtime availability and review the exact input before confirming. Preparation has not started a runtime or sent model input.</p>}
      {!view.owner.live && <p>This preparation session has ended. The saved record is available for inspection.</p>}
    </article>)}
  </section>;
}

function Edge({ api, edge, enabled, onChange, onPrepare }: {
  api: CoordinatorApi;
  edge: DependencyEdgeView;
  enabled: boolean;
  onChange: (request: DependencyCommand) => void;
  onPrepare: (request: PrepareDependencyRequest) => void;
}) {
  const headingId = useId();
  const [items, setItems] = useState<DependencyArtifact[]>([]);
  const [choice, setChoice] = useState("");
  const [cursor, setCursor] = useState<number | null>(null);
  const [loaded, setLoaded] = useState(false);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [reason, setReason] = useState<DependencyInvalidationReason>("contractChanged");
  const active = useRef(true);
  const inFlight = useRef(false);
  useEffect(() => {
    active.current = true;
    return () => {
      active.current = false;
    };
  }, []);
  const load = async (beforeRevision: number | null) => {
    if (inFlight.current || !enabled) return;
    inFlight.current = true;
    const request = { scope: edge.scope, beforeRevision };
    setLoading(true);
    setError(null);
    try {
      const result = validateDependencyArtifacts(await api.getDependencyArtifacts(request), request);
      if (!active.current) return;
      if (result.workspaceId !== edge.producerWorkspaceId) throw new Error("Producer workspace changed. Refresh the dependency input.");
      const next = beforeRevision === null ? result.items : [...items, ...result.items];
      if (next.length > 64 || new Set(next.map(a => a.pin.artifactId)).size !== next.length) throw new Error("Published version page overlaps or exceeds its bound. Refresh versions.");
      setItems(next);
      if (beforeRevision === null) setChoice("");
      setCursor(result.nextBeforeRevision);
      setLoaded(true);
    } catch (e) {
      if (active.current) setError(errorText(e));
    }
    finally {
      inFlight.current = false;
      if (active.current) setLoading(false);
    }
  };
  const receipt = edge.status.receipt;
  const selected = receipt?.record.selection;
  const selectedState = receipt?.record.state === "selected";
  const artifact = items.find(a => a.pin.artifactId === choice);
  const mutate = (operation: DependencyCommand["operation"]) => onChange({
    commandId: crypto.randomUUID(),
    scope: edge.scope,
    expectedRevision: receipt?.record.revision ?? 0,
    operation
  });
  return <article aria-labelledby={headingId}>
    <h3 id={headingId}>{edge.producerTitle} → {edge.consumerTitle}</h3>
    <p>Approved plan {edge.scope.approvedPlanRevision} · {edge.consumerTitle} revision {edge.scope.consumerAssignmentGeneration}</p>
    {receipt ? <p>Saved input: {receipt.record.state} · artifact {selected!.artifact.artifactId} version {selected!.artifact.revision} · selection revision {selected!.revision}.</p> : <p>No artifact version has been selected.</p>}
    {selected && <small>Exact snapshot {selected.artifact.snapshotId}</small>}
    {selectedState && !edge.status.selectedInputCurrent
      && <p>The saved input is no longer eligible for preparation. Refresh to check the approved plan and source version.</p>}
    <button disabled={!enabled || loading} onClick={() => void load(null)}>Read published versions from {edge.producerTitle}</button>
    {error && <p role="alert">{error}</p>}
    {loaded && !items.length && <p>No saved output is available from {edge.producerTitle} yet.</p>}
    {items.length > 0
      && <>
        <label>Exact artifact for {edge.consumerTitle}
          <select
            aria-label={`Exact artifact for ${edge.consumerTitle}`}
            value={choice}
            disabled={!enabled || loading || edge.consumerJobId !== null}
            onChange={e => setChoice(e.target.value)}
          >
            <option value="">Choose a version explicitly</option>
            {items.map(a => <option key={a.pin.artifactId} value={a.pin.artifactId} disabled={!a.lifecycleSettled}>Version {a.pin.revision} · {a.pin.artifactId} · {a.fileCount} files{!a.lifecycleSettled ? " · unsettled" : ""}</option>)}
          </select>
        </label>
        <button
          disabled={!enabled || !artifact?.lifecycleSettled || edge.consumerJobId !== null}
          aria-label={`Select exact artifact for ${edge.consumerTitle} from ${edge.producerTitle}`}
          onClick={() => artifact && mutate({ kind: "select", artifact: artifact.pin })}
        >Select exact artifact</button>
        {cursor !== null
          && <button disabled={!enabled || loading} onClick={() => void load(cursor)}>Read older published versions</button>}
      </>}
    {selected && selectedState
      && <div>
        <button
          disabled={!enabled}
          aria-label={`Withdraw selected input for ${edge.consumerTitle} from ${edge.producerTitle}`}
          onClick={() => mutate({ kind: "withdraw", expected: selected })}
        >Withdraw selected input</button>
        <label>Invalidation reason
          <select
            aria-label={`Invalidation reason for ${edge.consumerTitle} from ${edge.producerTitle}`}
            value={reason}
            onChange={e => setReason(e.target.value as DependencyInvalidationReason)}
            disabled={!enabled}
          >
            <option value="contractChanged">Contract changed</option><option value="sourceWithdrawn">Source withdrawn</option><option value="incorrectInput">Incorrect input</option>
          </select>
        </label>
        <button
          disabled={!enabled}
          aria-label={`Invalidate selected input for ${edge.consumerTitle} from ${edge.producerTitle}`}
          onClick={() => mutate({
            kind: "invalidate",
            expected: selected,
            reason
          })}
        >Invalidate selected input</button>
        <p>Withdrawing or invalidating this input prevents new work that depends on it. If a worker is active, use Stop and wait for recovery status before continuing.</p>
      </div>}
    {edge.consumerJobId ? <p>{edge.consumerTitle} already has a prepared or pending repository. Updating its input after preparation is not yet supported. Job {edge.consumerJobId}.</p> : <button
      disabled={!enabled || !selected || !edge.status.selectedInputCurrent || edge.captureSelectionRevision === 0}
      onClick={() => selected
        && onPrepare({
          scope: edge.scope,
          selected,
          preparation: {
            commandId: crypto.randomUUID(),
            selection: edge.scope.selection,
            approvedPlanRevision: edge.scope.approvedPlanRevision,
            approvedPlanHash: edge.scope.approvedPlanHash,
            assignmentId: edge.scope.consumerAssignmentId,
            assignmentGeneration: edge.scope.consumerAssignmentGeneration,
            expectedCaptureSelectionRevision: edge.captureSelectionRevision,
            expectedRevision: 0,
          }
        })}
    >Prepare first {edge.consumerTitle} repository</button>}
    {edge.consumption
      && <p>Saved input preparation: {edge.consumption.phase}, revision {edge.consumption.revision}; snapshot {edge.consumption.actualSnapshotId ?? "not observed"}. This record identifies the version used then; selecting a newer version does not update that repository.</p>}
  </article>;
}
