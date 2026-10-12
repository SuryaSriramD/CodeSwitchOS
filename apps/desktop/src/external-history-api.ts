import { parseIssueTaskResult } from "./github-issue-task-api";
import { parsePublicationOutcome } from "./github-publication-workflow-api";
import { parsePublicationChecks, validatePublicationCheckRef } from "./github-publication-checks-api";
import { parsePublicationPreview } from "./github-publication-api";
import type { ExternalHistoryApi, ExternalHistoryReadView, ExternalHistoryRequest, ExternalHistoryValue } from "@codeswitchos/shared";
import { parseExternalActionStatus } from "./external-broker-api";
type Invoke = <T>(command: string, args?: Record<string, unknown>) => Promise<T>;
const unavailable = () => new Error("The saved GitHub history could not be authenticated. Inspect the original read or request a fresh snapshot.");
const uuid = (v: unknown): v is string => typeof v === "string" && /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(v) && v !== "00000000-0000-0000-0000-000000000000";
const digest = (v: unknown) => typeof v === "string" && /^[0-9a-f]{64}$/.test(v);
function object(v: unknown, fields: string[]): Record<string, unknown> {
  if (!v || typeof v !== "object" || Array.isArray(v)) throw unavailable();
  const r = v as Record<string, unknown>;
  if (Object.keys(r).length !== fields.length || fields.some(k => !Object.hasOwn(r, k))) throw unavailable();
  return r;
}
function cursor(value: unknown, project: string, issues = false): value is string | null {
  const prefix = issues ? `project.github.issue-task.v1.${project}.` : `project.external.action.v1.${project}.`;
  return value === null || (typeof value === "string" && value.startsWith(prefix) && uuid(value.slice(prefix.length)));
}
function request(value: ExternalHistoryRequest): ExternalHistoryRequest {
  const r = object(value, (value.kind === "publicationWorkflow" || value.kind === "issueTask") ? ["kind", "project", "original", "revision"] : (value.kind === "page" || value.kind === "issueTasks") ? ["kind", "project", "after", "upperBound", "limit"] : value.kind === "publicationChecks" ? ["kind", "project", "original", "check"] : ["kind", "project", "original"]);
  if (!uuid(r.project)) throw unavailable();
  if (r.kind === "page" || r.kind === "issueTasks") {
    if (!cursor(r.after, r.project, r.kind === "issueTasks") || !cursor(r.upperBound, r.project, r.kind === "issueTasks") || !Number.isSafeInteger(r.limit) || (r.limit as number) < 1 || (r.limit as number) > (r.kind === "issueTasks" ? 8 : 128)
      || (r.after !== null && r.upperBound !== null && r.after > r.upperBound)) throw unavailable();
  } else if (!["action", "publication", "publicationChecks", "publicationWorkflow", "issueTask"].includes(String(r.kind)) || !uuid(r.original)) throw unavailable();
  if (value.kind === "publicationWorkflow" && (!Number.isSafeInteger(value.revision) || value.revision < 2)) throw unavailable();
  if (value.kind === "issueTask" && value.revision !== 1 && value.revision !== 2) throw unavailable();
  if (value.kind === "publicationChecks") validatePublicationCheckRef(value.check, value.project);
  return structuredClone(value);
}
function view(value: unknown, original?: string): ExternalHistoryReadView {
  const v = object(value, ["original", "project", "started", "stopped", "returned", "joined"]);
  if (!uuid(v.original) || !uuid(v.project) || (original !== undefined && original !== v.original)
    || ["started", "stopped", "returned", "joined"].some(k => typeof v[k] !== "boolean") || (v.joined && (!v.started || !v.returned)) || (v.returned && !v.started)) throw unavailable();
  return structuredClone(v) as unknown as ExternalHistoryReadView;
}
function result(value: unknown, selected: ExternalHistoryRequest): ExternalHistoryValue {
  // The native parser already bounds wire evidence; this independently bounds
  // the renderable response and never interprets returned JSON as HTML/tools.
  const bytes = JSON.stringify(value);
  if (!bytes || new TextEncoder().encode(bytes).length > (selected.kind === "publicationChecks" ? 1024 : selected.kind === "publication" ? 520 : 300) * 1024) throw unavailable();
  if (selected.kind === "issueTask") {
    const v = object(value, ["kind", "task"]); if (v.kind !== "issueTask") throw unavailable();
    const task = parseIssueTaskResult(v.task, selected.project, selected.original);
    if (task.revision !== selected.revision) throw unavailable();
  } else if (selected.kind === "issueTasks") {
    const v = object(value, ["kind", "project", "page"]), p = object(v.page, ["tasks", "after", "upperBound", "hasMore"]);
    if (v.kind !== "issueTasks" || v.project !== selected.project || !cursor(p.after, selected.project, true) || !cursor(p.upperBound, selected.project, true)
      || typeof p.hasMore !== "boolean" || !Array.isArray(p.tasks) || p.tasks.length > selected.limit || (selected.upperBound !== null && p.upperBound !== selected.upperBound)) throw unavailable();
    const tasks = p.tasks.map(raw => { if (!raw || typeof raw !== "object" || !uuid(raw.original)) throw unavailable(); return parseIssueTaskResult(raw, selected.project, raw.original); });
    const keys = tasks.map(t => `project.github.issue-task.v1.${selected.project}.${t.original}`);
    if (new Set(keys).size !== keys.length || keys.some((key, i) => (i > 0 && key <= keys[i - 1]!) || (selected.after !== null && key <= selected.after) || p.upperBound === null || key > (p.upperBound as string))
      || p.after !== (keys.at(-1) ?? null) || (p.hasMore && (keys.length === 0 || p.after === p.upperBound))) throw unavailable();
  } else if (selected.kind === "publicationWorkflow") {
    const v = object(value, ["kind", "outcome"]); if (v.kind !== "publicationWorkflow") throw unavailable();
    const saved = parsePublicationOutcome(v.outcome, selected.project, selected.original);
    if (saved.revision !== selected.revision) throw unavailable();
  } else if (selected.kind === "publicationChecks") {
    const v = object(value, ["kind", "evidence"]); if (v.kind !== "publicationChecks") throw unavailable();
    parsePublicationChecks(v.evidence, selected);
  } else if (selected.kind === "publication") {
    const v = object(value, ["kind", "preview"]); if (v.kind !== "publication") throw unavailable();
    parsePublicationPreview(v.preview, selected.project, selected.original);
  } else if (selected.kind === "page") {
    const v = object(value, ["kind", "project", "page"]), p = object(v.page, ["actions", "after", "upperBound", "hasMore"]);
    if (v.kind !== "page" || v.project !== selected.project || !cursor(p.after, selected.project) || !cursor(p.upperBound, selected.project)
      || typeof p.hasMore !== "boolean" || !Array.isArray(p.actions) || p.actions.length > selected.limit
      || (selected.upperBound !== null && p.upperBound !== selected.upperBound)) throw unavailable();
    const actions = p.actions.map(a => parseExternalActionStatus(a));
    const keys = actions.map(a => `project.external.action.v1.${selected.project}.${a.original}`);
    if (new Set(keys).size !== keys.length || keys.some((key, i) => (i > 0 && key <= keys[i - 1]!) || (selected.after !== null && key <= selected.after) || p.upperBound === null || key > (p.upperBound as string))
      || p.after !== (keys.at(-1) ?? null) || (p.hasMore && (keys.length === 0 || p.after === p.upperBound))) throw unavailable();
  } else {
    const v = object(value, ["kind", "evidence"]), e = object(v.evidence, ["project", "session", "setupOriginal", "approvalOriginal", "status", "tool", "arguments", "catalogDigest", "consentDigest", "wireDigest", "sdkRequestId", "result"]);
    if (v.kind !== "action" || e.project !== selected.project || !uuid(e.session) || !uuid(e.setupOriginal) || !uuid(e.approvalOriginal)
      || !["issue_read", "pull_request_read", "get_file_contents"].includes(String(e.tool)) || !digest(e.catalogDigest) || !digest(e.consentDigest)
      || (e.wireDigest !== null && !digest(e.wireDigest)) || (e.sdkRequestId !== null && !(typeof e.sdkRequestId === "string" && e.sdkRequestId.length <= 128) && !Number.isSafeInteger(e.sdkRequestId))) throw unavailable();
    parseExternalActionStatus(e.status, selected.original);
  }
  return structuredClone(value) as ExternalHistoryValue;
}
export function createExternalHistoryApi(invoke: Invoke): ExternalHistoryApi {
  const projects = new Map<string, string>(), requests = new Map<string, ExternalHistoryRequest>();
  function id(original: string) { if (!uuid(original)) throw unavailable(); }
  function retain(v: ExternalHistoryReadView) {
    if (projects.has(v.original) && projects.get(v.original) !== v.project) throw unavailable();
    projects.set(v.original, v.project);
    if (projects.size > 72) projects.delete(projects.keys().next().value!);
    return v;
  }
  return {
    async prepare(input) { if (requests.size >= 8) throw unavailable(); const selected = request(input); const v = view(await invoke("prepare_github_history_read", { request: selected })); if (v.project !== selected.project || v.started || v.stopped || requests.has(v.original)) throw unavailable(); retain(v); requests.set(v.original, selected); return v; },
    async read(original) { id(original); const selected = requests.get(original); if (!selected) throw unavailable(); requests.delete(original); return result(await invoke("read_github_history", { original }), selected); },
    async status(original) { id(original); return retain(view(await invoke("github_history_read_status", { original }), original)); },
    async list() { const raw = await invoke<unknown>("get_github_history_reads"); if (!Array.isArray(raw) || raw.length > 8) throw unavailable(); const values = raw.map(v => view(v)); if (new Set(values.map(v => v.original)).size !== values.length || values.some(v => projects.has(v.original) && projects.get(v.original) !== v.project)) throw unavailable(); return values.map(retain); },
    async stop(original) { id(original); requests.delete(original); await invoke("cancel_github_history_read", { original }); },
  };
}
