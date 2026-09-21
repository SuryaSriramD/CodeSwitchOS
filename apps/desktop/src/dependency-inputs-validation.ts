import type {
  CheckSource,
  DependencyArtifactPin,
  DependencyArtifactsRequest,
  DependencyArtifactsView,
  DependencyCommand,
  DependencyConsumption,
  DependencyEdgeView,
  DependencyOverview,
  DependencyOwnerView,
  DependencyReceipt,
  DependencyReceiptLookup,
  DependencyScope,
  DependencySelectionPin,
  DependencyRetryReceipt,
  DependencyRetryRequest,
  PrepareDependencyRequest,
  PrepareAssignmentWorkspaceRequest,
  WorkspaceExecutorView,
} from "@codeswitchos/shared";

const fail = (): never => {
  throw new Error("Dependency input response is invalid or stale. Refresh the original project; its saved commands are retained.");
};
const object = (v: unknown, keys: string): Record<string, unknown> => {
  if (!v || typeof v !== "object" || Array.isArray(v)) return fail();
  const o = v as Record<string, unknown>, expected = keys.split(" ");
  if (Object.keys(o).length !== expected.length || expected.some(k => !Object.hasOwn(o, k))) fail();
  return o;
};
const number = (v: unknown, min = 1, max = Number.MAX_SAFE_INTEGER): number =>
  typeof v === "number" && Number.isSafeInteger(v) && v >= min && v <= max ? v : fail();
const string = (v: unknown, max = 512): string => typeof v === "string" && v.length > 0
  && new TextEncoder().encode(v).length <= max
  && !/[\u0000-\u001f\u007f-\u009f]/u.test(v) ? v : fail();
// Rust plan titles allow LF and TAB and use Unicode White_Space for trim().
// Keep identifier and token validation separate from user-authored titles.
const planTitle = (v: unknown): string => {
  if (typeof v !== "string" || v.length > 512
    || !/[^\p{White_Space}]/u.test(v)
    || /[\u0000-\u0008\u000b-\u001f\u007f-\u009f\ud800-\udfff]/u.test(v)
    || new TextEncoder().encode(v).length > 512) return fail();
  return v;
};
const uuid = (v: unknown): string => typeof v === "string" && /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(v)
  && v !== "00000000-0000-0000-0000-000000000000" ? v : fail();
const hash = (v: unknown): string => typeof v === "string" && /^[0-9a-f]{64}$/.test(v) ? v : fail();
const boolean = (v: unknown): boolean => typeof v === "boolean" ? v : fail();
const inert = (v: unknown): false => v === false ? false : fail();
const choose = <T extends string>(v: unknown, values: readonly T[]): T => typeof v === "string" && values.includes(v as T) ? v as T : fail();
const nullable = <T>(v: unknown, read: (v: unknown) => T): T | null => v === null ? null : read(v);
const array = <T>(v: unknown, max: number, read: (v: unknown) => T): T[] => Array.isArray(v) && v.length <= max ? v.map(read) : fail();
const unique = <T>(items: T[], key: (v: T) => string): T[] => new Set(items.map(key)).size === items.length ? items : fail();
export function dependencyKey(v: unknown): string {
  if (v === null || typeof v !== "object") return JSON.stringify(v);
  if (Array.isArray(v)) return `[${v.map(dependencyKey).join(",")}]`;
  return `{${Object.keys(v).sort().map(k => `${JSON.stringify(k)}:${dependencyKey((v as Record<string, unknown>)[k])}`).join(",")}}`;
}
export const sameDependency = (a: unknown, b: unknown): boolean => dependencyKey(a) === dependencyKey(b);
function selection(v: unknown) {
  const o = object(v, "expectedProjectId expectedSelectionRevision expectedTeamId");
  return {
    expectedProjectId: uuid(o.expectedProjectId),
    expectedSelectionRevision: number(o.expectedSelectionRevision),
    expectedTeamId: uuid(o.expectedTeamId)
  };
}
export function dependencyScope(v: unknown): DependencyScope {
  const o = object(v, "selection expectedProjectRevision expectedTeamRevision approvedPlanRevision approvedPlanHash producerAssignmentId producerAssignmentGeneration consumerAssignmentId consumerAssignmentGeneration");
  const r = {
    selection: selection(o.selection),
    expectedProjectRevision: number(o.expectedProjectRevision),
    expectedTeamRevision: number(o.expectedTeamRevision),
    approvedPlanRevision: number(o.approvedPlanRevision),
    approvedPlanHash: hash(o.approvedPlanHash),
    producerAssignmentId: uuid(o.producerAssignmentId),
    producerAssignmentGeneration: number(o.producerAssignmentGeneration),
    consumerAssignmentId: uuid(o.consumerAssignmentId),
    consumerAssignmentGeneration: number(o.consumerAssignmentGeneration),
  };
  if (r.producerAssignmentId === r.consumerAssignmentId) fail();
  return r;
}
const immutableScope = (v: DependencyScope) => ({
  ...v,
  expectedProjectRevision: 1,
  expectedTeamRevision: 1
});
export function artifactPin(v: unknown): DependencyArtifactPin {
  const o = object(v, "artifactId revision snapshotId captureDigest archiveDigest workingTreeDigest");
  return {
    artifactId: uuid(o.artifactId),
    revision: number(o.revision, 1, 64),
    snapshotId: hash(o.snapshotId),
    captureDigest: hash(o.captureDigest),
    archiveDigest: hash(o.archiveDigest),
    workingTreeDigest: hash(o.workingTreeDigest)
  };
}
function pin(v: unknown): DependencySelectionPin {
  const o = object(v, "edgeId revision commandId artifact");
  return {
    edgeId: uuid(o.edgeId),
    revision: number(o.revision),
    commandId: uuid(o.commandId),
    artifact: artifactPin(o.artifact)
  };
}
function command(v: unknown): DependencyCommand {
  const o = object(v, "commandId scope expectedRevision operation");
  const base = {
    commandId: uuid(o.commandId),
    scope: dependencyScope(o.scope),
    expectedRevision: number(o.expectedRevision, 0, Number.MAX_SAFE_INTEGER - 1)
  };
  if (!o.operation || typeof o.operation !== "object") return fail();
  const kind = (o.operation as { kind?: unknown }).kind;
  if (kind === "select") {
    const op = object(o.operation, "kind artifact");
    return { ...base, operation: { kind, artifact: artifactPin(op.artifact) } };
  }
  if (kind === "withdraw") {
    const op = object(o.operation, "kind expected");
    return { ...base, operation: { kind, expected: pin(op.expected) } };
  }
  const op = object(o.operation, "kind expected reason");
  if (kind !== "invalidate") return fail();
  return {
    ...base,
    operation: {
      kind,
      expected: pin(op.expected),
      reason: choose(op.reason, ["contractChanged", "sourceWithdrawn", "incorrectInput"])
    }
  };
}
function source(v: unknown): CheckSource {
  const o = object(v, "commandId eventId eventSequence revision");
  return {
    commandId: string(o.commandId),
    eventId: uuid(o.eventId),
    eventSequence: number(o.eventSequence),
    revision: number(o.revision)
  };
}
export function validateDependencyReceipt(value: unknown, request?: DependencyCommand): DependencyReceipt {
  const o = object(value, "record source duplicate"), r = object(o.record, "revision edgeId command selection artifactSource provenance state executionAvailable");
  const c = command(r.command), selected = pin(r.selection), s = source(o.source);
  const a = object(r.artifactSource, "publication jobId workspaceId baseline"), b = object(a.baseline, "captureId revision snapshotId captureDigest source");
  const p = object(r.provenance, "actor coreInstance coreGeneration");
  const result: DependencyReceipt = {
    record: {
      revision: number(r.revision),
      edgeId: uuid(r.edgeId),
      command: c,
      selection: selected,
      artifactSource: {
        publication: source(a.publication),
        jobId: uuid(a.jobId),
        workspaceId: uuid(a.workspaceId),
        baseline: {
          captureId: uuid(b.captureId),
          revision: number(b.revision, 1, 1),
          snapshotId: hash(b.snapshotId),
          captureDigest: hash(b.captureDigest),
          source: source(b.source)
        }
      },
      provenance: {
        actor: choose(p.actor, ["user"]),
        coreInstance: uuid(p.coreInstance),
        coreGeneration: number(p.coreGeneration)
      },
      state: choose(r.state, ["selected", "withdrawn", "invalidated"]),
      executionAvailable: inert(r.executionAvailable),
    },
    source: s,
    duplicate: boolean(o.duplicate),
  };
  const record = result.record;
  if (request && !sameDependency(c, request)) fail();
  if (record.revision !== c.expectedRevision + 1 || record.edgeId !== selected.edgeId
    || s.revision !== record.revision
    || s.commandId !== `artifact-dependency-command:${c.commandId}`
    || s.eventSequence <= record.artifactSource.publication.eventSequence
    || record.artifactSource.publication.eventSequence <= record.artifactSource.baseline.source.eventSequence) fail();
  if (c.operation.kind === "select") {
    if (record.state !== "selected" || selected.revision !== record.revision || selected.commandId !== c.commandId
      || !sameDependency(selected.artifact, c.operation.artifact)) fail();
  } else if (record.state !== (c.operation.kind === "withdraw" ? "withdrawn" : "invalidated")
    || selected.revision >= record.revision
    || !sameDependency(selected, c.operation.expected)) fail();
  return result;
}
function consumption(v: unknown): DependencyConsumption {
  const o = object(v, "jobId workspaceId revision phase originalCaptureId originalSnapshotId actualSnapshotId actualCaptureDigest historyOnly source executionAvailable");
  const phase = choose(o.phase, ["intent", "sourceAuthenticated", "preparationEntering", "preparedEvidence", "prepared"]);
  const result = {
    jobId: uuid(o.jobId),
    workspaceId: uuid(o.workspaceId),
    revision: number(o.revision, 1, 5),
    phase,
    originalCaptureId: uuid(o.originalCaptureId),
    originalSnapshotId: hash(o.originalSnapshotId),
    actualSnapshotId: nullable(o.actualSnapshotId, hash),
    actualCaptureDigest: nullable(o.actualCaptureDigest, hash),
    historyOnly: boolean(o.historyOnly),
    source: nullable(o.source, source),
    executionAvailable: inert(o.executionAvailable),
  };
  if (["intent", "sourceAuthenticated", "preparationEntering", "preparedEvidence", "prepared"].indexOf(phase) + 1 !== result.revision
    || (result.actualSnapshotId !== null) !== (result.revision >= 4)
    || (result.actualCaptureDigest !== null) !== (result.revision >= 4)
    || result.historyOnly !== (result.source !== null)
    || (result.source && result.source.revision !== result.revision)) fail();
  return result;
}
function edge(v: unknown): DependencyEdgeView {
  const o = object(v, "scope producerTitle consumerTitle producerWorkspaceId consumerJobId captureSelectionRevision status consumption");
  const sc = dependencyScope(o.scope), st = object(o.status, "receipt selectedInputCurrent consumptionRequired executionAvailable");
  const receipt = nullable(st.receipt, validateDependencyReceipt), current = boolean(st.selectedInputCurrent);
  if (st.consumptionRequired !== true
    || (current
      && (!receipt || receipt.record.state !== "selected"
        || !sameDependency(immutableScope(receipt.record.command.scope), immutableScope(sc))))) fail();
  if (receipt
    && (receipt.record.command.scope.selection.expectedProjectId !== sc.selection.expectedProjectId
      || receipt.record.command.scope.selection.expectedTeamId !== sc.selection.expectedTeamId
      || receipt.record.command.scope.consumerAssignmentId !== sc.consumerAssignmentId
      || receipt.record.command.scope.consumerAssignmentGeneration !== sc.consumerAssignmentGeneration)) fail();
  const result: DependencyEdgeView = {
    scope: sc,
    producerTitle: planTitle(o.producerTitle),
    consumerTitle: planTitle(o.consumerTitle),
    producerWorkspaceId: nullable(o.producerWorkspaceId, uuid),
    consumerJobId: nullable(o.consumerJobId, uuid),
    captureSelectionRevision: number(o.captureSelectionRevision, 0),
    status: {
      receipt,
      selectedInputCurrent: current,
      consumptionRequired: true,
      executionAvailable: inert(st.executionAvailable)
    },
    consumption: nullable(o.consumption, consumption),
  };
  if (result.consumption && (result.consumption.jobId !== result.consumerJobId || !result.consumption.historyOnly)) fail();
  return result;
}
export function validateDependencyOverview(value: unknown, projectId: string, previous?: DependencyOverview): DependencyOverview {
  const o = object(value, "projectId projectRevision edges executionAvailable");
  const result = {
    projectId: uuid(o.projectId),
    projectRevision: number(o.projectRevision),
    edges: unique(array(o.edges, 2, edge), e => e.scope.consumerAssignmentId),
    executionAvailable: inert(o.executionAvailable)
  };
  if (result.projectId !== projectId
    || (previous && previous.projectId === projectId && previous.projectRevision > result.projectRevision)) fail();
  for (const e of result.edges) {
    if (e.scope.selection.expectedProjectId !== projectId
      || e.scope.expectedProjectRevision !== result.projectRevision) fail();
    const prior = previous?.edges.find(p => p.scope.selection.expectedTeamId === e.scope.selection.expectedTeamId
      && p.scope.consumerAssignmentId === e.scope.consumerAssignmentId
      && p.scope.consumerAssignmentGeneration === e.scope.consumerAssignmentGeneration)?.status.receipt;
    const next = e.status.receipt;
    if (prior
      && (!next || prior.record.revision > next.record.revision
        || (prior.record.revision === next.record.revision
          && (!sameDependency(prior.record, next.record) || !sameDependency(prior.source, next.source)))
        || (prior.record.revision < next.record.revision && prior.source.eventSequence >= next.source.eventSequence))) fail();
  }
  return result;
}
export function validateDependencyArtifacts(value: unknown, request: DependencyArtifactsRequest): DependencyArtifactsView {
  const o = object(value, "scope workspaceId items nextBeforeRevision executionAvailable");
  const result: DependencyArtifactsView = {
    scope: dependencyScope(o.scope),
    workspaceId: nullable(o.workspaceId, uuid),
    items: unique(array(o.items, 16, v => {
      const a = object(v, "pin jobId workspaceId fileCount rawBytes lifecycleSettled");
      return {
        pin: artifactPin(a.pin),
        jobId: uuid(a.jobId),
        workspaceId: uuid(a.workspaceId),
        fileCount: number(a.fileCount, 0, 50000),
        rawBytes: number(a.rawBytes, 0, 268435456),
        lifecycleSettled: boolean(a.lifecycleSettled)
      };
    }), a => a.pin.artifactId),
    nextBeforeRevision: nullable(o.nextBeforeRevision, n => number(n, 2, 64)),
    executionAvailable: inert(o.executionAvailable)
  };
  if (!sameDependency(result.scope, request.scope)
    || (!result.workspaceId && (result.items.length || result.nextBeforeRevision))) fail();
  const first = request.beforeRevision !== null ? request.beforeRevision - 1 : result.items[0]?.pin.revision ?? 0;
  if (result.items.length !== Math.min(16, first)) fail();
  result.items.forEach((a, i) => {
    if (a.workspaceId !== result.workspaceId || a.pin.revision !== first - i) fail();
  });
  const last = result.items.at(-1)?.pin.revision ?? 0;
  if (result.nextBeforeRevision !== (last > 1 ? last : null)) fail();
  return result;
}
function preparation(v: unknown): PrepareAssignmentWorkspaceRequest {
  const o = object(v, "commandId selection approvedPlanRevision approvedPlanHash assignmentId assignmentGeneration expectedCaptureSelectionRevision expectedRevision");
  const result = {
    commandId: string(o.commandId, 128),
    selection: selection(o.selection),
    approvedPlanRevision: number(o.approvedPlanRevision),
    approvedPlanHash: hash(o.approvedPlanHash),
    assignmentId: uuid(o.assignmentId),
    assignmentGeneration: number(o.assignmentGeneration),
    expectedCaptureSelectionRevision: number(o.expectedCaptureSelectionRevision),
    expectedRevision: number(o.expectedRevision, 0, 0)
  };
  if (!/^[A-Za-z0-9_.:-]+$/.test(result.commandId)) fail();
  return result;
}
function prepareRequest(v: unknown): PrepareDependencyRequest {
  const o = object(v, "preparation scope selected"), p = preparation(o.preparation), sc = dependencyScope(o.scope);
  if (!sameDependency(p.selection, sc.selection) || p.assignmentId !== sc.consumerAssignmentId
    || p.assignmentGeneration !== sc.consumerAssignmentGeneration
    || p.approvedPlanRevision !== sc.approvedPlanRevision
    || p.approvedPlanHash !== sc.approvedPlanHash) fail();
  return {
    preparation: p,
    scope: sc,
    selected: pin(o.selected)
  };
}
function workspace(v: unknown): WorkspaceExecutorView {
  const o = object(v, "revision job phase live cancellationRequested error"), j = object(o.job, "revision jobId request projectId teamId captureId snapshotId captureDigest workspaceId volumeId volumeSizeMib stage status executionEligible originatingCore originatingGeneration");
  const request = preparation(j.request);
  const job = {
    revision: number(j.revision),
    jobId: uuid(j.jobId),
    request,
    projectId: uuid(j.projectId),
    teamId: uuid(j.teamId),
    captureId: uuid(j.captureId),
    snapshotId: hash(j.snapshotId),
    captureDigest: hash(j.captureDigest),
    workspaceId: uuid(j.workspaceId),
    volumeId: uuid(j.volumeId),
    volumeSizeMib: number(j.volumeSizeMib, 4096, 4096),
    stage: choose(j.stage, ["journaled", "authenticatingArchive", "provisioning", "mounting", "preparingRepository", "registeringAllocation", "prepared"]),
    status: choose(j.status, ["pending", "preparing", "prepared", "ownerEnded", "reconciliationRequired"]),
    executionEligible: inert(j.executionEligible),
    originatingCore: uuid(j.originatingCore),
    originatingGeneration: number(j.originatingGeneration),
  };
  if (job.projectId !== request.selection.expectedProjectId || job.teamId !== request.selection.expectedTeamId) fail();
  const result = {
    revision: number(o.revision),
    job,
    phase: choose(o.phase, ["preparing", "ready", "taskQueued", "running", "cancellationRequested", "ended", "reconciliationRequired"]),
    live: boolean(o.live),
    cancellationRequested: boolean(o.cancellationRequested),
    error: nullable(o.error, v => string(v, 1024))
  };
  if (!result.live && ["preparing", "ready", "taskQueued", "running"].includes(result.phase)) fail();
  return result;
}
export function validateDependencyOwner(value: unknown, request?: PrepareDependencyRequest, prior?: DependencyOwnerView): DependencyOwnerView {
  const o = object(value, "request owner consumption acknowledgementPending retryAvailable terminalUncertainty executionAvailable");
  const result: DependencyOwnerView = {
    request: prepareRequest(o.request),
    owner: workspace(o.owner),
    consumption: nullable(o.consumption, consumption),
    acknowledgementPending: boolean(o.acknowledgementPending),
    retryAvailable: boolean(o.retryAvailable),
    terminalUncertainty: boolean(o.terminalUncertainty),
    executionAvailable: inert(o.executionAvailable)
  };
  if (request && !sameDependency(request, result.request)) fail();
  if (!sameDependency(result.request.preparation, result.owner.job.request)) fail();
  if (result.retryAvailable
    && (!result.acknowledgementPending || !result.owner.live || result.owner.cancellationRequested
      || result.terminalUncertainty)) fail();
  if (result.consumption
    && (result.consumption.jobId !== result.owner.job.jobId
      || result.consumption.workspaceId !== result.owner.job.workspaceId
      || result.consumption.originalCaptureId !== result.owner.job.captureId
      || result.consumption.originalSnapshotId !== result.owner.job.snapshotId
      || (result.consumption.actualSnapshotId !== null
        && (result.consumption.actualSnapshotId !== result.request.selected.artifact.snapshotId
          || result.consumption.actualCaptureDigest !== result.request.selected.artifact.captureDigest)))) fail();
  // Ready describes the original held repository after both core checks.
  // Final job/Stop publication changes phase under the same native Entry lock.
  if (result.owner.phase === "ready"
    && (
      result.owner.job.status !== "prepared" || result.owner.job.stage !== "prepared"
      || result.consumption?.revision !== 5
      || result.consumption.phase !== "prepared"
      || result.consumption.historyOnly
      || result.consumption.source !== null
      || result.acknowledgementPending
      || result.retryAvailable
      || result.terminalUncertainty
      || result.owner.cancellationRequested
      || result.owner.error !== null
    )) fail();
  if (prior
    && (!sameDependency(prior.request, result.request) || prior.owner.revision > result.owner.revision
      || prior.owner.job.revision > result.owner.job.revision
      || (!prior.owner.live && result.owner.live)
      || (prior.owner.cancellationRequested && !result.owner.cancellationRequested)
      || (prior.terminalUncertainty && !result.terminalUncertainty)
      || (prior.consumption && (!result.consumption || prior.consumption.revision > result.consumption.revision)))) fail();
  if (prior) {
    const immutableJob = (v: DependencyOwnerView) => {
      const { revision: _revision, stage: _stage, status: _status, ...identity } = v.owner.job;
      return identity;
    };
    if (!sameDependency(immutableJob(prior), immutableJob(result))
      || (prior.owner.revision === result.owner.revision && !sameDependency(prior, result))) fail();
  }
  return result;
}
export function validateDependencyRetry(value: unknown, request: DependencyRetryRequest): DependencyRetryReceipt {
  const o = object(value, "request acknowledged"), r = object(o.request, "jobId expectedRevision commandId");
  const result = {
    request: {
      jobId: uuid(r.jobId),
      expectedRevision: number(r.expectedRevision),
      commandId: uuid(r.commandId)
    },
    acknowledged: true as const
  };
  if (o.acknowledged !== true || !sameDependency(result.request, request)) fail();
  return result;
}

export function validateDependencyLookup(value: unknown, request: DependencyCommand): DependencyReceiptLookup {
  const o = object(value, "request receipt attempt");
  const original = command(o.request);
  if (!sameDependency(original, request)) fail();
  return {
    request: original,
    receipt: o.receipt === null ? null : validateDependencyReceipt(o.receipt, request),
    attempt: choose(o.attempt, ["inFlight", "terminal", "unseen"])
  };
}
