import type { ExternalHistoryRequest, NativeCheckEvidenceRef, PublicationCheckEvidence } from "@codeswitchos/shared";
const fail = () => new Error("The publication check evidence does not match the original selected record.");
const uuid = (v: unknown) => typeof v === "string" && /^[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}$/.test(v) && v !== "00000000-0000-0000-0000-000000000000";
const hash = (v: unknown, n = 64) => typeof v === "string" && new RegExp(`^[0-9a-f]{${n}}$`).test(v);
const number = (v: unknown) => Number.isSafeInteger(v) && (v as number) >= 0;
function object(v: unknown, keys: string[]): Record<string, unknown> {
  if (!v || typeof v !== "object" || Array.isArray(v) || Object.keys(v).length !== keys.length || keys.some(k => !Object.hasOwn(v, k))) throw fail();
  return v as Record<string, unknown>;
}
export function validatePublicationCheckRef(v: unknown, project: string): asserts v is NativeCheckEvidenceRef {
  const r = object(v, ["format", "projectId", "batchId", "commandId", "eventId", "eventSequence", "revision", "sourceDigest"]);
  if (r.format !== 1 || r.projectId !== project || !uuid(project) || !uuid(r.batchId) || !uuid(r.eventId) || !number(r.revision) || (r.revision as number) < 1 || (r.revision as number) > 68 || !number(r.eventSequence) || r.eventSequence === 0 || !hash(r.sourceDigest) || r.commandId !== `integration-check:${r.batchId}:${String(r.revision).padStart(3, "0")}`) throw fail();
}
const reasons = ["treeMismatch", "syntheticCheckRuntime", "checkDidNotExitZero", "incompleteOutput", "checkTreeChanged", "staleCheckInputs", "descendantsUnverified", "workspaceUnreconciled", "candidateUnvalidated", "requiredSelectionMissing", "requiredChecksIncomplete", "requiredCheckFailed", "requiredChecksUnverified", "publicationReviewRequired", "publicationApprovalRequired", "qualifiedPublicationRuntimeRequired"];
export function parsePublicationChecks(value: unknown, selected: Extract<ExternalHistoryRequest, { kind: "publicationChecks" }>): PublicationCheckEvidence {
  const v = object(value, ["project", "original", "previewDigest", "commit", "tree", "candidate", "mergeDigest", "treeMatches", "requiredCheckCount", "observedCheckCount", "requiredCheckStatus", "nativeCheck", "blockers"]);
  const check = object(v.nativeCheck, ["projectId", "lifecycleGeneration", "reference", "recordedAt", "title", "purpose", "program", "arguments", "relativeCwd", "checkId", "definitionRevision", "definitionDigest", "runtimeId", "runtimeDigest", "syntheticRuntime", "result", "omissions", "executionAvailable"]);
  validatePublicationCheckRef(check.reference, selected.project);
  const r = object(check.result, ["index", "actionId", "dispatchId", "runnerInstance", "launchDigest", "outcome", "reason", "exitCode", "signal", "output", "rawOutputDigest", "outputComplete", "discardedBytes", "treeUnchanged", "currentInputs", "descendantQuiescenceVerified", "workspaceReconciled", "candidateValidated"]);
  if (v.project !== selected.project || v.original !== selected.original || !hash(v.previewDigest) || !hash(v.commit, 40) || !hash(v.tree, 40) || !uuid(v.candidate) || !hash(v.mergeDigest) || typeof v.treeMatches !== "boolean"
    || !number(v.requiredCheckCount) || (v.requiredCheckCount as number) < 1 || (v.requiredCheckCount as number) > 32 || !number(v.observedCheckCount) || (v.observedCheckCount as number) < 1 || (v.observedCheckCount as number) > (v.requiredCheckCount as number) || !["incomplete", "failed", "unverified", "verified"].includes(String(v.requiredCheckStatus))
    || check.projectId !== selected.project || !number(check.lifecycleGeneration) || Object.keys(selected.check).some(k => (check.reference as unknown as Record<string, unknown>)[k] !== (selected.check as unknown as Record<string, unknown>)[k])
    || check.executionAvailable !== false || typeof check.syntheticRuntime !== "boolean" || !uuid(check.checkId) || !uuid(check.runtimeId) || !hash(check.definitionDigest) || !hash(check.runtimeDigest) || !number(check.definitionRevision)
    || ["recordedAt", "title", "purpose", "program", "relativeCwd"].some(k => typeof check[k] !== "string") || !Array.isArray(check.arguments) || check.arguments.some(a => typeof a !== "string") || !Array.isArray(check.omissions) || check.omissions.some(o => typeof o !== "string")
    || r.index !== 0 || !uuid(r.actionId) || !uuid(r.dispatchId) || !uuid(r.runnerInstance) || !hash(r.launchDigest) || !["exitZero", "exitNonzero", "interrupted", "unknown"].includes(String(r.outcome))
    || ["outputComplete", "treeUnchanged", "currentInputs", "descendantQuiescenceVerified", "workspaceReconciled", "candidateValidated"].some(k => typeof r[k] !== "boolean") || !number(r.discardedBytes)
    || (r.exitCode !== null && !Number.isSafeInteger(r.exitCode)) || (r.signal !== null && !Number.isSafeInteger(r.signal)) || (r.rawOutputDigest !== null && !hash(r.rawOutputDigest))
    || !Array.isArray(v.blockers) || new Set(v.blockers).size !== v.blockers.length || v.blockers.some(b => !reasons.includes(String(b)))) throw fail();
  if (r.output !== null) { const output = object(r.output, ["hash", "size"]); if (!hash(output.hash) || !number(output.size)) throw fail(); }
  const required = [[!v.treeMatches, "treeMismatch"], [check.syntheticRuntime, "syntheticCheckRuntime"], [r.outcome !== "exitZero", "checkDidNotExitZero"], [!r.outputComplete, "incompleteOutput"], [!r.treeUnchanged, "checkTreeChanged"], [!r.currentInputs, "staleCheckInputs"], [!r.descendantQuiescenceVerified, "descendantsUnverified"], [!r.workspaceReconciled, "workspaceUnreconciled"], [!r.candidateValidated, "candidateUnvalidated"], [v.requiredCheckCount !== v.observedCheckCount, "requiredChecksIncomplete"], [v.requiredCheckStatus === "failed", "requiredCheckFailed"], [v.requiredCheckStatus === "unverified", "requiredChecksUnverified"], [true, "publicationReviewRequired"], [true, "publicationApprovalRequired"], [true, "qualifiedPublicationRuntimeRequired"]];
  if (required.some(([blocked, reason]) => Boolean(blocked) !== (v.blockers as string[]).includes(String(reason)))) throw fail();
  if (v.requiredCheckStatus === "verified" && (check.syntheticRuntime || v.requiredCheckCount !== v.observedCheckCount || r.outcome !== "exitZero" || !r.outputComplete || !r.treeUnchanged || !r.currentInputs || !r.descendantQuiescenceVerified || !r.workspaceReconciled || !r.candidateValidated || (v.blockers as string[]).includes("requiredSelectionMissing"))) throw fail();
  return structuredClone(value) as PublicationCheckEvidence;
}
