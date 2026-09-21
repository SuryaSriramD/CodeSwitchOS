import { DependencyInputs } from "./DependencyInputs";
import { useEffect, useRef, useState } from "react";
import { ManagedRuntimeProbe } from "./ManagedRuntimeProbe";
import type {
  CoordinatorApi, PrepareAssignmentWorkspaceRequest, ProductionPlanView,
  ProjectBaselineView, WorkspaceCancelInput, WorkspaceExecutorView,
} from "@codeswitchos/shared";

const pendingStarts = new WeakMap<CoordinatorApi, Map<string, PrepareAssignmentWorkspaceRequest>>();
const pendingStops = new WeakMap<CoordinatorApi, Map<string, WorkspaceCancelInput>>();
function retained<T>(cache: WeakMap<CoordinatorApi, Map<string, T>>, api: CoordinatorApi) {
  let map = cache.get(api);
  if (!map) { map = new Map(); cache.set(api, map); }
  return map;
}
const stageLabels: Record<WorkspaceExecutorView["job"]["stage"], string> = {
  journaled: "Preparation recorded", authenticatingArchive: "Checking captured files",
  provisioning: "Creating encrypted storage", mounting: "Unlocking workspace storage",
  preparingRepository: "Preparing independent repository", registeringAllocation: "Recording workspace ownership",
  prepared: "Repository prepared",
};
function sameRequest(a: PrepareAssignmentWorkspaceRequest, b: PrepareAssignmentWorkspaceRequest) {
  return a.commandId === b.commandId && a.assignmentId === b.assignmentId
    && a.assignmentGeneration === b.assignmentGeneration && a.approvedPlanHash === b.approvedPlanHash
    && a.approvedPlanRevision === b.approvedPlanRevision && a.expectedRevision === b.expectedRevision
    && a.expectedCaptureSelectionRevision === b.expectedCaptureSelectionRevision
    && a.selection.expectedProjectId === b.selection.expectedProjectId
    && a.selection.expectedTeamId === b.selection.expectedTeamId
    && a.selection.expectedSelectionRevision === b.selection.expectedSelectionRevision;
}

export function ManagedWorkspaces({ api, projectId }: { api: CoordinatorApi; projectId: string | null }) {
  const [jobs, setJobs] = useState<WorkspaceExecutorView[]>([]);
  const [plan, setPlan] = useState<ProductionPlanView | null>(null);
  const [baseline, setBaseline] = useState<ProjectBaselineView | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [starting, setStarting] = useState<string | null>(null);
  const [stopping, setStopping] = useState<Set<string>>(() => new Set());
  const stopInFlight = useRef(new Set<string>());
  const [statusFresh, setStatusFresh] = useState(false);
  const [retryRevision, setRetryRevision] = useState(0);
  const latestJobs = useRef(jobs);
  const mutationRevision = useRef(0);
  const mounted = useRef(false);
  const starts = retained(pendingStarts, api);
  const stops = retained(pendingStops, api);

  useEffect(() => {
    if (api.transport !== "native") return;
    let active = true;
    mounted.current = true;
    let timer: ReturnType<typeof setTimeout>;
    const poll = async () => {
      const startedAt = mutationRevision.current;
      try {
        const next = await api.getWorkspacePreparations();
        if (!active || startedAt !== mutationRevision.current) return;
        // Live membership comes only from this fresh owner snapshot. Saved job facts cannot restore it.
        const filtered = next.map((view) => {
          const previous = latestJobs.current.find((v) => v.job.jobId === view.job.jobId);
          return previous && previous.job.revision > view.job.revision
            ? { ...view, job: previous.job } : view;
        });
        latestJobs.current = filtered; setJobs(filtered); setStatusFresh(true);
        for (const view of filtered) {
          const pending = starts.get(view.job.request.commandId);
          if (pending && sameRequest(pending, view.job.request)) starts.delete(pending.commandId);
        }
      } catch {
        if (active && startedAt === mutationRevision.current) {
          setError("Workspace status could not be refreshed. Saved jobs remain available after recovery.");
          // An observation failure is not proof the owner stopped. General Stop
          // remains available for its last known immutable job identity.
          setStatusFresh(false);
        }
      } finally { if (active) timer = setTimeout(poll, 750); }
    };
    void poll();
    return () => { active = false; mounted.current = false; clearTimeout(timer); };
  }, [api, starts]);

  useEffect(() => {
    setPlan(null); setBaseline(null);
    if (api.transport !== "native" || !projectId) return;
    let active = true;
    void Promise.all([api.getProductionPlan(), api.getProjectBaseline()]).then(([p, b]) => {
      if (!active) return;
      if (p.projectId !== projectId || b.projectId !== projectId) {
        setError("The selected project changed. Refresh its plan and captured files."); return;
      }
      setPlan(p); setBaseline(b);
    }).catch(() => { if (active) setError("The approved plan and captured files could not be loaded."); });
    return () => { active = false; };
  }, [api, projectId, retryRevision]);

  const start = async (request: PrepareAssignmentWorkspaceRequest) => {
    if (starting) return;
    starts.set(request.commandId, request); setStarting(request.commandId); setError(null);
    try {
      const view = await api.prepareAssignmentWorkspace(request);
      if (!sameRequest(view.job.request, request)) throw new Error("mismatched receipt");
      starts.delete(request.commandId);
      mutationRevision.current += 1;
      if (mounted.current) setJobs((previous) => {
        // A later status poll may already have observed owner shutdown. Refresh from the owner next.
        if (previous.some((v) => v.job.jobId === view.job.jobId)) return previous;
        const next = [...previous, view]; latestJobs.current = next; return next;
      });
    } catch {
      if (mounted.current) setError("The preparation reply is uncertain. Refresh or retry the original request; its workspace identity is retained.");
    } finally { if (mounted.current) { setStarting(null); setRetryRevision((v) => v + 1); } }
  };

  const stop = async (view: WorkspaceExecutorView) => {
    if (stopInFlight.current.has(view.job.jobId)) return;
    const request = stops.get(view.job.jobId) ?? {
      jobId: view.job.jobId, expectedRevision: view.revision, commandId: crypto.randomUUID(),
    };
    stops.set(view.job.jobId, request);
    stopInFlight.current.add(view.job.jobId); setStopping(new Set(stopInFlight.current)); setError(null);
    try {
      const receipt = await api.cancelWorkspacePreparation(request);
      if (receipt.request.commandId !== request.commandId || receipt.request.jobId !== request.jobId
        || receipt.request.expectedRevision !== request.expectedRevision) throw new Error("mismatched receipt");
      stops.delete(view.job.jobId);
      mutationRevision.current += 1;
    } catch {
      if (mounted.current) setError("The stop reply is uncertain. Retry the same stop request after refreshing status.");
    } finally {
      stopInFlight.current.delete(view.job.jobId);
      if (mounted.current) setStopping(new Set(stopInFlight.current));
    }
  };

  if (api.transport !== "native") return <section className="workspace-preparation-panel"><h2>Managed workspaces</h2><p>Open the desktop app to prepare encrypted worker repositories.</p></section>;
  const approved = plan?.selection && plan.team?.status === "approved" ? plan.team.approved : null;
  return <section className="workspace-preparation-panel">
    <header><h2>Managed workspaces</h2><button className="secondary-button" onClick={() => setRetryRevision((v) => v + 1)}>Refresh plan and capture</button></header>
    <p>Prepare an independent encrypted repository for each approved assignment. Each workspace has a 4 GiB sparse-image capacity. Preparation may request Keychain access.</p>
    <p>Provider execution requires separate qualification and per-turn admission. Ending an owner does not detach its volume or prove uncertain work has stopped.</p>
    {error && <p role="alert">{error}</p>}
    {!approved || !baseline?.selected ? <p>Approve a production plan and capture the project’s starting files in Plan review first.</p> : <div className="workspace-assignment-list">
      {approved.assignments.map((assignment) => {
        const existing = jobs.find((v) => v.job.teamId === plan!.team!.teamId && v.job.request.assignmentId === assignment.id
          && v.job.request.assignmentGeneration === assignment.generation);
        const pending = [...starts.values()].find((r) => r.assignmentId === assignment.id && r.assignmentGeneration === assignment.generation);
        return <article key={assignment.id}>
          <h3>{assignment.title}</h3><p>{assignment.provider} · Assignment generation {assignment.generation}</p>
          {!existing && assignment.dependsOn.length === 0 && <button className="primary-button" disabled={starting !== null} onClick={() => void start(pending ?? {
            commandId: crypto.randomUUID(), selection: {
              expectedProjectId: projectId!, expectedSelectionRevision: plan!.selection!.revision, expectedTeamId: plan!.team!.teamId,
            }, approvedPlanRevision: approved.revision, approvedPlanHash: approved.contentHash,
            assignmentId: assignment.id, assignmentGeneration: assignment.generation,
            expectedCaptureSelectionRevision: baseline.selectionRevision, expectedRevision: 0,
          })}>{pending ? "Retry original preparation" : `Prepare ${assignment.title}`}</button>}
          {!existing && assignment.dependsOn.length > 0 && <p>Select an exact artifact in Dependency inputs before preparing this assignment.</p>}
          {existing && <p>Preparation recorded below.</p>}
        </article>;
      })}
    </div>}
    {[...starts.values()].filter((r) => r.selection.expectedProjectId !== projectId).map((r) => <p key={r.commandId}>An earlier project has an unresolved preparation request. Reopen that project to inspect it.</p>)}
    <DependencyInputs api={api} projectId={projectId} />
    <h3>Preparation jobs</h3>
    {!jobs.length && <p>No workspace preparation has been recorded.</p>}
    {jobs.map((view) => <article className="workspace-job" key={view.job.jobId}>
      <h4>Assignment {view.job.request.assignmentId.slice(0, 8)}</h4>
      <p>{stageLabels[view.job.stage]} · {view.phase}</p>
      <small>Job {view.job.jobId} · Project {view.job.projectId} · Capture {view.job.captureId}</small>
      {statusFresh && view.phase === "ready" && view.live && <p>Repository held by the live owner; execution is not enabled.</p>}
      {!statusFresh && <p>Current owner status is unavailable. Stop remains available for the last known job.</p>}
      {view.cancellationRequested && view.live && <p>Stop requested. Waiting for the current operation to return and be recorded.</p>}
      {view.cancellationRequested && statusFresh && !view.live && <p>The owner ended after a stop request. Volume recovery remains a separate operation.</p>}
      {statusFresh && !view.live && <p>There is no live workspace owner. Saved metadata cannot resume this workspace.</p>}
      {(view.phase === "reconciliationRequired" || view.job.status === "reconciliationRequired") && <p>Reconciliation is required. The original workspace and operation IDs are preserved.</p>}
      <ManagedRuntimeProbe api={api} job={view} ownerFresh={statusFresh} selectionKey={
        approved && plan?.selection && plan.team && projectId === view.job.projectId && plan.projectId === projectId
          && plan.team.teamId === view.job.teamId && plan.selection.revision === view.job.request.selection.expectedSelectionRevision
          && approved.revision === view.job.request.approvedPlanRevision && approved.contentHash === view.job.request.approvedPlanHash
          && approved.assignments.some(a => a.id === view.job.request.assignmentId && a.generation === view.job.request.assignmentGeneration && a.provider === "codex")
          ? `${projectId}:${plan.selection.revision}:${plan.team.revision}` : null
      } />
      {(view.live || stops.has(view.job.jobId)) && <button className="secondary-button" disabled={stopping.has(view.job.jobId) || (view.cancellationRequested && !stops.has(view.job.jobId))} onClick={() => void stop(view)}>
        {stops.has(view.job.jobId) ? "Retry original stop" : "Stop workspace owner"}
      </button>}
    </article>)}
  </section>;
}
