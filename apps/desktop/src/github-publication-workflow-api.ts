import type { GithubPublicationWorkflowApi, GithubPublicationWorkflowView, GithubPublicationOutcome } from "@codeswitchos/shared";
import { validatePublicationCheckRef } from "./github-publication-checks-api";
type Invoke = <T>(command: string, args?: Record<string, unknown>) => Promise<T>;
const fail = () => new Error("The original publication could not be verified. Inspect its retained status before continuing.");
const uuid = (v: unknown): v is string => typeof v === "string" && /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(v) && v !== "00000000-0000-0000-0000-000000000000";
const hash = (v: unknown, size = 64) => typeof v === "string" && new RegExp(`^[0-9a-f]{${size}}$`).test(v);
const number = (v: unknown) => Number.isSafeInteger(v) && (v as number) >= 0;
function object(v: unknown, fields: string[]): Record<string, unknown> { if (!v || typeof v !== "object" || Array.isArray(v) || Object.keys(v).length !== fields.length || fields.some(k => !Object.hasOwn(v, k))) throw fail(); return v as Record<string, unknown>; }
export function parsePublicationOutcome(raw: unknown, project: unknown, preview: unknown): GithubPublicationOutcome {
  const v = object(raw, ["project", "original", "approval", "revision", "phase", "previewDigest", "restDigest", "gitDataDigest", "request", "observation", "stopped"]);
  if (v.project !== project || v.original !== preview || !uuid(v.approval) || !number(v.revision) || (v.revision as number) < 2 || !["approved", "intent", "observed"].includes(String(v.phase)) || [v.previewDigest, v.restDigest, v.gitDataDigest].some(v => !hash(v)) || typeof v.stopped !== "boolean") throw fail();
  if (v.request !== null) { const r = object(v.request, ["index", "kind", "digest", "expectedOid"]); if (!number(r.index) || (r.index as number) > 30000 || !["blob", "tree", "commit", "newBranch", "draftPullRequest"].includes(String(r.kind)) || !hash(r.digest) || !hash(r.expectedOid, 40)) throw fail(); }
  if (v.observation !== null) {
    const state = (v.observation as { state?: unknown })?.state;
    const o = object(v.observation, state === "object" || state === "branch" ? ["state", "oid"] : state === "pullRequest" ? ["state", "number", "closed"] : ["state"]);
    if (!["unresolved", "conflict", "object", "branch", "pullRequest"].includes(String(state)) || ((state === "object" || state === "branch") && !hash(o.oid, 40)) || (state === "pullRequest" && (!number(o.number) || (o.number as number) < 1 || typeof o.closed !== "boolean"))) throw fail();
  }
  if ((v.phase === "approved" && (v.request !== null || v.observation !== null)) || (v.phase === "intent" && (v.request === null || v.observation !== null)) || (v.phase === "observed" && v.observation === null)) throw fail();
  return structuredClone(v) as unknown as GithubPublicationOutcome;
}
export function parsePublicationWorkflow(raw: unknown, original?: string): GithubPublicationWorkflowView {
  if (new TextEncoder().encode(JSON.stringify(raw)).length > 24 * 1024) throw fail();
  const v = object(raw, ["original", "project", "grant", "previewOriginal", "phase", "stopped", "approval", "outcome", "action"]);
  if (![v.original, v.project, v.grant, v.previewOriginal].every(uuid) || (original !== undefined && v.original !== original) || !["preparing", "review", "approving", "approved", "qualificationRequired", "ready", "running", "stopped", "recoveryRequired"].includes(String(v.phase)) || typeof v.stopped !== "boolean" || (v.stopped && (v.phase !== "stopped" || v.approval !== null))) throw fail();
  if (v.approval !== null) {
    const p = object(v.approval, ["project", "original", "approval", "previewDigest", "restDigest", "gitDataDigest", "check", "digest"]);
    if (p.project !== v.project || p.original !== v.previewOriginal || !uuid(p.approval) || [p.previewDigest, p.restDigest, p.gitDataDigest, p.digest].some(v => !hash(v))) throw fail();
    validatePublicationCheckRef(p.check, v.project as string);
  }
  if (v.outcome !== null) parsePublicationOutcome(v.outcome, v.project, v.previewOriginal);
  if (v.action !== null) { const a = object(v.action, ["original", "reconciliation", "started", "joined", "outcome"]); if (!uuid(a.original) || [a.reconciliation, a.started, a.joined].some(v => typeof v !== "boolean") || (a.outcome !== null && !a.joined)) throw fail(); if (a.outcome !== null) parsePublicationOutcome(a.outcome, v.project, v.previewOriginal); }
  if (v.approval !== null) { const p = v.approval as Record<string, unknown>; for (const item of [v.outcome, (v.action as { outcome?: unknown } | null)?.outcome]) { if (item && ["approval", "previewDigest", "restDigest", "gitDataDigest"].some(k => (item as Record<string, unknown>)[k] !== p[k])) throw fail(); } }
  return structuredClone(raw) as GithubPublicationWorkflowView;
}
export function createGithubPublicationWorkflowApi(invoke: Invoke): GithubPublicationWorkflowApi {
  const rows = new Map<string, GithubPublicationWorkflowView>(), attempted = new Set<string>(), stopped = new Set<string>();
  function retain(raw: unknown, original?: string) {
    const row = parsePublicationWorkflow(raw, original), previous = rows.get(row.original);
    if (previous && (previous.project !== row.project || previous.grant !== row.grant || previous.previewOriginal !== row.previewOriginal || (previous.approval && row.approval && JSON.stringify(previous.approval) !== JSON.stringify(row.approval)))) throw fail();
    if (stopped.has(row.original)) { row.stopped = true; row.phase = "stopped"; row.approval = null; }
    if (row.stopped) stopped.add(row.original); rows.set(row.original, row); return row;
  }
  const id = (original: string) => { if (!uuid(original)) throw fail(); };
  return {
    async prepare(request) { object(request, ["grant", "preview", "check"]); if (!uuid(request.grant) || !uuid(request.preview)) throw fail(); validatePublicationCheckRef(request.check, request.check.projectId); const selected = structuredClone(request); const row = retain(await invoke("prepare_github_publication_workflow", { request: selected })); if (row.project !== selected.check.projectId || row.grant !== selected.grant || row.previewOriginal !== selected.preview || (row.approval && JSON.stringify(row.approval.check) !== JSON.stringify(selected.check))) throw fail(); return row; },
    async status(original) { id(original); return retain(await invoke("github_publication_workflow_status", { original }), original); },
    async list() { const raw = await invoke<unknown>("get_github_publication_workflows"); if (!Array.isArray(raw) || raw.length > 8) throw fail(); const parsed = raw.map(v => parsePublicationWorkflow(v)); if (new Set(parsed.map(v => v.original)).size !== parsed.length) throw fail(); return parsed.map(v => retain(v)); },
    async approve(original, digest) { id(original); const row = rows.get(original); if (!hash(digest) || row?.approval?.digest !== digest || row.phase !== "review" || row.stopped || attempted.has(original)) throw fail(); attempted.add(original); return retain(await invoke("approve_github_publication_content", { original, digest }), original); },
    async activate(original) { id(original); return retain(await invoke("activate_github_publication_workflow", { original }), original); },
    async prepareAction(original, after, reconciliation) { id(original); if ((after !== null && !uuid(after)) || typeof reconciliation !== "boolean") throw fail(); return retain(await invoke("prepare_github_publication_action", { original, after, reconciliation }), original); },
    async submitAction(original, action) { id(original); if (!uuid(action) || rows.get(original)?.action?.original !== action || stopped.has(original)) throw fail(); const row = retain(await invoke("submit_github_publication_action", { original, action }), original); if (row.action?.original !== action) throw fail(); return row; },
    async stop(original) { id(original); stopped.add(original); await invoke("cancel_github_publication_workflow", { original }); },
  };
}
