import type { ManagedProbeFacts, ManagedProbeObservation, ManagedProbeTerminal, ManagedRuntimeProbeHistory, ManagedRuntimeProbeView, StartManagedRuntimeProbeRequest, WorkspacePreparationView } from "@codeswitchos/shared";

export const uuid = (v: unknown): v is string => typeof v === "string" && /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(v) && !/^0{8}-0{4}-0{4}-0{4}-0{12}$/.test(v);
const integer = (v: unknown, max = Number.MAX_SAFE_INTEGER) => Number.isSafeInteger(v) && Number(v) >= 0 && Number(v) <= max;
const positive = (v: unknown) => integer(v) && Number(v) > 0;
const hash = (v: unknown) => typeof v === "string" && /^[0-9a-f]{64}$/.test(v);
const bool = (v: unknown): v is boolean => typeof v === "boolean";
const choice = (v: unknown, choices: readonly string[]) => typeof v === "string" && choices.includes(v);
const pid = (v: unknown) => v === null || (positive(v) && Number(v) <= 0xffffffff);
const optionalInt = (v: unknown) => v === null || (Number.isSafeInteger(v) && Math.abs(Number(v)) <= 0x7fffffff);
function requireValid(ok: unknown): asserts ok { if (!ok) throw new Error("Invalid managed probe observation"); }
export function sameProbeRequest(a: StartManagedRuntimeProbeRequest, b: StartManagedRuntimeProbeRequest) {
  return a.commandId === b.commandId && a.probeId === b.probeId && a.jobId === b.jobId && a.expectedJobRevision === b.expectedJobRevision;
}
function request(r: StartManagedRuntimeProbeRequest): StartManagedRuntimeProbeRequest {
  requireValid(r && [r.commandId, r.probeId, r.jobId].every(uuid) && positive(r.expectedJobRevision));
  return { commandId: r.commandId, probeId: r.probeId, jobId: r.jobId, expectedJobRevision: r.expectedJobRevision };
}
function facts(f: ManagedProbeFacts): ManagedProbeFacts {
  const c = f.configuration;
  requireValid(choice(f.authentication, ["authenticated", "unauthenticated", "unknown"]) && choice(f.authMode, ["subscription", "apiOrCloud", "unknown"])
    && (f.accountFingerprint === null || hash(f.accountFingerprint)) && f.accountReportsEqual === true
    && f.modelRequestsSent === 0 && f.credentialPrecedenceVerified === false && f.executionEligible === false
    && c && choice(c.sandbox, ["readOnly", "workspaceWrite", "fullAccess", "unknown"])
    && choice(c.approval, ["onRequest", "onFailure", "untrusted", "never", "granular", "unknown"])
    && choice(c.forcedLogin, ["chatgpt", "api", "unspecified", "unknown"]) && choice(c.modelProvider, ["openai", "other", "unspecified", "unknown"])
    && [c.workspaceNetworkAccess, c.customProvidersPresent, c.mcpConfigurationPresent, c.hooksConfigurationPresent].every(v => v === null || bool(v)));
  return { authentication: f.authentication, authMode: f.authMode, accountFingerprint: f.accountFingerprint,
    accountReportsEqual: true, modelRequestsSent: 0, credentialPrecedenceVerified: false, executionEligible: false,
    configuration: { sandbox: c.sandbox, approval: c.approval, forcedLogin: c.forcedLogin, modelProvider: c.modelProvider,
      workspaceNetworkAccess: c.workspaceNetworkAccess, customProvidersPresent: c.customProvidersPresent,
      mcpConfigurationPresent: c.mcpConfigurationPresent, hooksConfigurationPresent: c.hooksConfigurationPresent } };
}
function terminal(t: ManagedProbeTerminal): ManagedProbeTerminal {
  requireValid(choice(t.reason, ["processExited", "stopRequested", "controlEof", "heartbeatExpired", "runtimeExpired", "protocolViolation", "resultChannelLost", "spawnFailed", "internalFailure", "startupExpired", "inputBackpressure", "inputClosed", "outputBackpressure", "outputIncomplete"])
    && pid(t.processId) && optionalInt(t.exitCode) && optionalInt(t.signal)
    && choice(t.cleanup, ["notNeeded", "processGroupStopCompleted", "unknown"])
    && t.descendantQuiescenceVerified === false && t.workspaceReconciled === false);
  const s = t.stream;
  requireValid(s === null || ([s.lastSequence, s.stdoutBytes, s.stderrBytes, s.inputBytes].every(v => integer(v)) && bool(s.inputClosed) && bool(s.complete)));
  return { reason: t.reason, processId: t.processId, exitCode: t.exitCode, signal: t.signal, cleanup: t.cleanup,
    descendantQuiescenceVerified: false, workspaceReconciled: false,
    stream: s === null ? null : { lastSequence: s.lastSequence, stdoutBytes: s.stdoutBytes, stderrBytes: s.stderrBytes, inputBytes: s.inputBytes, inputClosed: s.inputClosed, complete: s.complete } };
}
function observation(r: ManagedProbeObservation, probeId: string): ManagedProbeObservation {
  requireValid(r && r.probeId === probeId && positive(r.revision) && r.revision <= 64
    && choice(r.phase, ["intent", "launchClaimed", "started", "stopping", "observed", "uncertain"])
    && (r.lifecycleId === null || uuid(r.lifecycleId)) && pid(r.processId)
    && integer(r.frameCount, 5) && integer(r.writtenFrames, r.frameCount) && integer(r.responseCount, 4)
    && integer(r.stdoutBytes) && integer(r.stderrBytes) && bool(r.filesRemeasuredEqual) && r.executionAvailable === false
    && (r.fault === null || choice(r.fault, ["authorityChanged", "filesChanged", "protocolRejected", "transportFailed", "deadlineExpired", "stopRequested", "persistenceFailed", "incompleteTerminal", "accountChanged"])));
  const f = r.facts === null ? null : facts(r.facts);
  const t = r.terminal === null ? null : terminal(r.terminal);
  requireValid(!f || (["observed", "uncertain"].includes(r.phase) && r.writtenFrames === 5 && r.responseCount === 4 && t && t.reason === "processExited" && t.exitCode === 0 && t.signal === null
    && t.stream?.complete === true && t.stream.inputClosed === true && r.filesRemeasuredEqual));
  return { revision: r.revision, probeId, phase: r.phase, lifecycleId: r.lifecycleId, processId: r.processId,
    frameCount: r.frameCount, writtenFrames: r.writtenFrames, responseCount: r.responseCount,
    stdoutBytes: r.stdoutBytes, stderrBytes: r.stderrBytes, facts: f, filesRemeasuredEqual: r.filesRemeasuredEqual,
    terminal: t, fault: r.fault, executionAvailable: false };
}
function history(h: ManagedRuntimeProbeHistory, r: StartManagedRuntimeProbeRequest, job: WorkspacePreparationView): ManagedRuntimeProbeHistory {
  const b = h.binding;
  requireValid(h && sameProbeRequest(request(h.request), r) && h.historyOnly === true && h.executionAvailable === false
    && [1, 2].includes(h.authorizationRevision) && uuid(h.originatingCore) && positive(h.originatingGeneration)
    && bool(h.stopRequested) && (h.stopCommandId === null || uuid(h.stopCommandId))
    && h.stopRequested === (h.stopCommandId !== null) && h.authorizationRevision === (h.stopRequested ? 2 : 1)
    && b && [b.jobId, b.projectId, b.teamId, b.workspaceId, b.assignmentId].every(uuid)
    && [b.jobRevision, b.teamRevision, b.selectionRevision, b.assignmentGeneration, b.approvedPlanRevision].every(positive)
    && hash(b.approvedPlanHash) && b.provider === "codex" && b.jobId === job.jobId && b.jobRevision === r.expectedJobRevision
    && b.projectId === job.projectId && b.teamId === job.teamId && b.workspaceId === job.workspaceId
    && b.assignmentId === job.request.assignmentId && b.assignmentGeneration === job.request.assignmentGeneration
    && b.approvedPlanRevision === job.request.approvedPlanRevision && b.approvedPlanHash === job.request.approvedPlanHash
    && b.selectionRevision === job.request.selection.expectedSelectionRevision);
  return { request: r, binding: { jobId: b.jobId, jobRevision: b.jobRevision, projectId: b.projectId, teamId: b.teamId,
    teamRevision: b.teamRevision, selectionRevision: b.selectionRevision, workspaceId: b.workspaceId, assignmentId: b.assignmentId,
    assignmentGeneration: b.assignmentGeneration, approvedPlanRevision: b.approvedPlanRevision, approvedPlanHash: b.approvedPlanHash, provider: "codex" },
    authorizationRevision: h.authorizationRevision, originatingCore: h.originatingCore, originatingGeneration: h.originatingGeneration,
    stopRequested: h.stopRequested, stopCommandId: h.stopCommandId, record: h.record === null ? null : observation(h.record, r.probeId), historyOnly: true, executionAvailable: false };
}
/** Copy only fixed known fields; never retain an arbitrary native payload or error. */
export function validateProbeView(v: ManagedRuntimeProbeView, job: WorkspacePreparationView): ManagedRuntimeProbeView {
  requireValid(v && v.executionAvailable === false && integer(v.controlRevision)
    && choice(v.phase, ["preparing", "queued", "running", "stopping", "persistencePending", "ended", "interrupted", "history"])
    && bool(v.live) && bool(v.stopRequested) && bool(v.persistencePending) && bool(v.retryableBeforeIntent)
    && (v.issue === null || (typeof v.issue === "string" && v.issue.length <= 512))
    && (!['ended', 'interrupted', 'history'].includes(v.phase) || !v.live));
  const r = request(v.request);
  requireValid(r.jobId === job.jobId && r.expectedJobRevision <= job.revision);
  const h = v.history === null ? null : history(v.history, r, job);
  requireValid(v.phase !== "history" || h !== null);
  requireValid(!v.retryableBeforeIntent || (positive(v.controlRevision) && v.phase === "interrupted" && !v.live && !v.stopRequested && !v.persistencePending && h === null));
  return { request: r, controlRevision: v.controlRevision, phase: v.phase, live: v.live, stopRequested: v.stopRequested,
    persistencePending: v.persistencePending, retryableBeforeIntent: v.retryableBeforeIntent, history: h, issue: v.issue === null ? null : "Saved probe owner requires attention.", executionAvailable: false };
}
export function retainProbeView(prior: ManagedRuntimeProbeView | null, next: ManagedRuntimeProbeView, explicitRearmRevision: number | null = null): ManagedRuntimeProbeView {
  if (!prior) return next;
  requireValid(sameProbeRequest(prior.request, next.request));
  if (prior.history) {
    if (!next.history || next.history.authorizationRevision < prior.history.authorizationRevision
      || (next.history.record?.revision ?? 0) < (prior.history.record?.revision ?? 0)) return prior;
    requireValid(JSON.stringify(prior.history.binding) === JSON.stringify(next.history.binding)
      && prior.history.originatingCore === next.history.originatingCore && prior.history.originatingGeneration === next.history.originatingGeneration
      && (!prior.history.stopCommandId || prior.history.stopCommandId === next.history.stopCommandId));
  }
  // Only a locally retained explicit retry of the same no-intent lane may
  // cross nonlive -> live. A status read alone cannot reopen an old owner.
  const rearming = explicitRearmRevision === prior.controlRevision && prior.phase === "interrupted"
    && prior.history === null && !prior.live && !prior.stopRequested && !prior.persistencePending
    && next.controlRevision > prior.controlRevision;
  if ((!prior.live && next.live && !rearming) || (prior.stopRequested && !next.stopRequested && next.phase !== "history")
    || (next.phase !== "history" && next.controlRevision < prior.controlRevision)) return prior;
  return next;
}
