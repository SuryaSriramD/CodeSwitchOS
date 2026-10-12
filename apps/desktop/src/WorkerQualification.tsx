import { useEffect, useRef, useState } from "react";
import { qualificationGates } from "@codeswitchos/shared";
import type { CoordinatorApi, QualificationGate, QualificationIssue, QualificationBindingIssue, WorkerQualificationPage, WorkerQualificationRequest } from "@codeswitchos/shared";

type Api = Pick<CoordinatorApi, "transport" | "getWorkerQualification">;
const labels: Record<QualificationGate, string> = {
  runtimeFileMeasured: "Runtime file measurement", runnerHelperMeasured: "Runner helper measurement",
  exactInvocationIdentity: "Exact invocation identity", effectiveConfiguration: "Effective configuration",
  officialAccountIdentity: "Official account identity", credentialPrecedence: "Credential precedence",
  subscriptionBillingPath: "Subscription billing path", startupBeforeProfileRpc: "Access before profile setup",
  commandToolContainment: "Command tool containment", fileToolContainment: "File tool containment",
  protectedPathsAndRedirects: "Protected paths and redirects", cacheAndTemporaryPaths: "Caches and temporary paths",
  networkBoundary: "Network boundary", optionalSurfaceControls: "Optional surface controls",
  descendantLifecycle: "Descendant lifecycle", nativeBuildTools: "Native build tools", priorUserToolScope: "Prior user tool scope",
};
const issues: Record<QualificationIssue | QualificationBindingIssue, string> = {
  revoked: "Revoked", expired: "Expired", synthetic: "Synthetic evidence", accountChanged: "Account binding changed",
  policyChanged: "Project policy changed", filesChanged: "Measured files changed", scopeChanged: "Working directory changed",
  missingNativeEvidence: "Required native evidence is missing", workspaceUnavailable: "No current workspace allocation",
  workspaceChanged: "Workspace binding changed", providerChanged: "Assignment provider changed",
  unprovenLegacyOwnership: "Historical project ownership is unproven",
  currentInspectionUnavailable: "Current qualification needs native inspection",
  providerInspectionUnavailable: "Current provider connection needs native inspection",
  admissionInspectionUnavailable: "Current spending admission needs native inspection",
};
const errorText = "Qualification history could not be verified for this selection. Refresh the workspace and try again.";
const uuid = (value: unknown): value is string => typeof value === "string" && /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(value) && value !== "00000000-0000-0000-0000-000000000000";
const positive = (value: unknown): value is number => Number.isSafeInteger(value) && Number(value) > 0;
const hash = (value: unknown) => typeof value === "string" && /^[0-9a-f]{64}$/.test(value);
const sameSet = (a: unknown, b: readonly string[]) => Array.isArray(a) && a.length === b.length && new Set(a).size === a.length && b.every(value => a.includes(value));

function validate(page: WorkerQualificationPage, request: WorkerQualificationRequest, prior: WorkerQualificationPage | undefined) {
  if (!page || JSON.stringify(page.request) !== JSON.stringify(request) || page.readOnly !== true || page.executionAvailable !== false
    || !sameSet(page.requiredGates, qualificationGates) || !Number.isFinite(Date.parse(page.capturedAt))
    || !Number.isSafeInteger(page.scannedRecords) || page.scannedRecords < 0 || page.scannedRecords > 64
    || !Array.isArray(page.items) || page.items.length > request.limit || page.items.length > page.scannedRecords
    || (page.nextCursor !== null && (typeof page.nextCursor !== "string" || !page.nextCursor.length || page.nextCursor.length > 4096 || !page.scannedRecords))) throw new Error("invalid page");
  const binding = page.binding;
  if (!binding || binding.jobId !== request.jobId || binding.jobRevision !== request.expectedJobRevision
    || ![binding.jobId, binding.projectId, binding.teamId, binding.workspaceId, binding.assignmentId].every(uuid)
    || ![binding.jobRevision, binding.teamRevision, binding.selectionRevision, binding.assignmentGeneration, binding.approvedPlanRevision].every(positive)
    || !hash(binding.approvedPlanHash) || !["codex", "claude"].includes(binding.provider)
    || (prior && JSON.stringify(prior.binding) !== JSON.stringify(binding))) throw new Error("invalid binding");
  const ids = new Set<string>();
  for (const item of page.items) {
    if (!item || ![item.id, item.jobId, item.projectId, item.profileId, item.accountBindingId].every(uuid)
      || item.jobId !== binding.jobId || item.projectId !== binding.projectId || ids.has(item.id)
      || ![1, 2].includes(item.revision) || item.revoked !== (item.revision === 2)
      || !["codex", "claude"].includes(item.provider) || ![item.accountGeneration, item.policyRevision, item.measuredAtMs, item.expiresAtMs].every(positive)
      || item.expiresAtMs <= item.measuredAtMs || item.expiresAtMs - item.measuredAtMs > 86_400_000
      || !["nativeFileMeasurement", "synthetic"].includes(item.provenance)
      || !Array.isArray(item.observedGates) || new Set(item.observedGates).size !== item.observedGates.length
      || item.observedGates.some(gate => !qualificationGates.includes(gate))
      || !sameSet(item.missingGates, qualificationGates.filter(gate => !item.observedGates.includes(gate)))
      || (item.provenance === "nativeFileMeasurement" && !sameSet(item.observedGates, ["runtimeFileMeasured", "runnerHelperMeasured"]))
      || !Array.isArray(item.issues) || !Array.isArray(item.bindingIssues)
      || [...item.issues, ...item.bindingIssues].some(issue => !Object.hasOwn(issues, issue))
      || (item.revoked && !item.issues.includes("revoked"))
      || (item.provenance === "synthetic" && !item.issues.includes("synthetic"))
      || (item.missingGates.length > 0 && !item.issues.includes("missingNativeEvidence"))
      || (item.sources?.some(source => source.projectOwnershipAuthenticated === false) && !item.issues.includes("unprovenLegacyOwnership"))
      || (item.provider !== binding.provider && !item.bindingIssues.includes("providerChanged"))
      || !Array.isArray(item.sources) || item.sources.length !== item.revision
      || item.sources.some((source, index) => !uuid(source.eventId) || source.revision !== index + 1 || !positive(source.eventSequence) || !hash(source.eventDigest) || (source.projectOwnershipAuthenticated !== undefined && typeof source.projectOwnershipAuthenticated !== "boolean"))) throw new Error("invalid evidence");
    ids.add(item.id);
  }
}

/** Explicit saved-evidence reads only. No measurement, enrollment or model action. */
export function WorkerQualification({ api, jobId, jobRevision }: { api: Api; jobId: string; jobRevision: number }) {
  const owner = { api, jobId, jobRevision };
  const current = useRef(owner); current.current = owner;
  const serial = useRef(0);
  const [state, setState] = useState<{ owner: typeof owner; page: WorkerQualificationPage | null; scanned: number; found: number; lastRecordId: string | null; loading: boolean; error: boolean } | null>(null);
  const matches = (value: typeof owner) => value.api === current.current.api && value.jobId === current.current.jobId && value.jobRevision === current.current.jobRevision;
  useEffect(() => { serial.current += 1; setState(null); return () => { serial.current += 1; }; }, [api, jobId, jobRevision]);
  const visible = state && matches(state.owner) ? state : null;
  const latest = visible?.page;
  const load = async (after: string | null) => {
    if (api.transport !== "native" || visible?.loading) return;
    const ticket = ++serial.current;
    const prior = after ? visible : null;
    if (after && prior?.page?.nextCursor !== after) return;
    const request: WorkerQualificationRequest = { jobId, expectedJobRevision: jobRevision, after, limit: 8 };
    setState({ owner, page: prior?.page ?? null, scanned: prior?.scanned ?? 0, found: prior?.found ?? 0, lastRecordId: prior?.lastRecordId ?? null, loading: true, error: false });
    try {
      const page = await api.getWorkerQualification(request);
      if (ticket !== serial.current || !matches(owner)) return;
      validate(page, request, prior?.page ?? undefined);
      if (page.nextCursor === after && after !== null) throw new Error("repeated cursor");
      // History keys are canonical UUIDs in ascending order. One scalar fence
      // rejects repeated earlier records without retaining prior pages or IDs.
      let lastRecordId = prior?.lastRecordId ?? null;
      for (const item of page.items) {
        if (lastRecordId !== null && item.id <= lastRecordId) throw new Error("repeated history");
        lastRecordId = item.id;
      }
      const scanned = (prior?.scanned ?? 0) + page.scannedRecords;
      const found = (prior?.found ?? 0) + page.items.length;
      if (!Number.isSafeInteger(scanned) || !Number.isSafeInteger(found)) throw new Error("history bound");
      setState({ owner, page, scanned, found, lastRecordId, loading: false, error: false });
    } catch {
      if (ticket === serial.current && matches(owner)) setState({ owner, page: null, scanned: 0, found: 0, lastRecordId: null, loading: false, error: true });
    }
  };
  if (api.transport !== "native") return null;
  const items = latest?.items ?? [];
  return <section aria-label="Worker qualification history">
    <button className="secondary-button" disabled={visible?.loading} onClick={() => void load(null)}>
      {visible?.loading ? "Reading qualification…" : visible ? "Refresh qualification" : "View qualification"}
    </button>
    {visible && <>
      <h3>Native qualification</h3>
      <p><strong>Read-only history. Provider execution remains unavailable.</strong></p>
      <p>Saved measurement coverage does not establish current eligibility. Reading this panel does not measure files or enroll a worker.</p>
      {visible.error && <p role="alert">{errorText}</p>}
      {latest && <>
        <p>Latest page read at <time dateTime={latest.capturedAt}>{new Date(latest.capturedAt).toLocaleString()}</time>. Job revision {latest.binding.jobRevision}; assignment generation {latest.binding.assignmentGeneration}. Refresh to reread current status.</p>
        {!items.length && <p>{visible.found > 0
          ? `No matching qualification records in this page. ${visible.found} matching records were found in earlier pages.`
          : latest.nextCursor ? "No matching qualification records found in the scanned pages. More history remains." : "No saved qualification record was found for this selected worker job. All 17 gates remain unproven."}</p>}
        {!visible.found && <details><summary>Required qualification gates (17)</summary><ul>{qualificationGates.map(gate => <li key={gate}>{labels[gate]}</li>)}</ul></details>}
        {items.map(item => <article key={item.id}>
          <h4>{item.provenance === "synthetic" ? "Synthetic evidence — cannot qualify execution" : "Saved native file measurement"}</h4>
          <p>Record <code>{item.id}</code>; revision {item.revision}. Profile <code>{item.profileId}</code>.</p>
          <p>Measured {new Date(item.measuredAtMs).toLocaleString()}; expires {new Date(item.expiresAtMs).toLocaleString()}. {item.provenance === "synthetic" ? "Synthetic claims (no native proof)" : "Historical coverage"}: {item.observedGates.length} of 17 gates.</p>
          <p>Status read at {new Date(latest.capturedAt).toLocaleString()}.</p>
          <p>{item.provider === "codex" ? "Codex" : "Claude"}; account generation {item.accountGeneration}; policy revision {item.policyRevision}.</p>
          <ul>{[...item.issues, ...item.bindingIssues].map(issue => <li key={issue}>{issues[issue]}</li>)}</ul>
          <details><summary>{item.provenance === "synthetic" ? "Synthetic gate claims" : "Historical measured coverage"} ({item.observedGates.length})</summary><ul>{item.observedGates.map(gate => <li key={gate}>{labels[gate]}</li>)}</ul></details>
          <details open><summary>Required evidence gaps ({item.provenance === "synthetic" ? 17 : item.missingGates.length})</summary><ul>{(item.provenance === "synthetic" ? qualificationGates : item.missingGates).map(gate => <li key={gate}>{labels[gate]}</li>)}</ul></details>
          <p>Authenticated source events: {item.sources.map(source => `${source.eventId} (sequence ${source.eventSequence}, revision ${source.revision})`).join("; ")}</p>
        </article>)}
        <p>{visible.scanned} history records scanned; {visible.found} matching records found. Only this page is retained. {latest.nextCursor ? "More history remains." : "End of this bounded history snapshot. Refresh to look for newly added records."}</p>
        {latest.nextCursor && <button className="secondary-button" disabled={visible.loading} onClick={() => void load(latest.nextCursor)}>Read next history page</button>}
      </>}
    </>}
  </section>;
}
