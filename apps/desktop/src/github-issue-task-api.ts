import type { GithubIssueTaskApi, GithubIssueTaskSelection, GithubIssueTaskView, GithubIssueTaskResult } from "@codeswitchos/shared";
type Invoke = <T>(command: string, args?: Record<string, unknown>) => Promise<T>;
const fail = () => new Error("The original issue task is unavailable. Refresh its retained status before continuing.");
const uuid = (v: unknown): v is string => typeof v === "string" && /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(v) && v !== "00000000-0000-0000-0000-000000000000";
const text = (v: unknown, max: number): v is string => typeof v === "string" && v.trim().length > 0 && new TextEncoder().encode(v).length <= max;
const hash = (v: unknown, n: number) => typeof v === "string" && new RegExp(`^[0-9a-f]{${n}}$`).test(v);
function object(v: unknown, keys: string[]): Record<string, unknown> {
  if (!v || typeof v !== "object" || Array.isArray(v)) throw fail();
  const r = v as Record<string, unknown>;
  if (Object.keys(r).length !== keys.length || keys.some(k => !Object.hasOwn(r, k))) throw fail();
  return r;
}
function task(input: unknown) {
  const r = object(input, ["project", "projectRevision", "issueAction", "provider", "title", "instructions"]);
  if (!uuid(r.project) || !uuid(r.issueAction) || !Number.isSafeInteger(r.projectRevision) || (r.projectRevision as number) < 1 || !["claude", "codex"].includes(r.provider as string)
    || !text(r.title, 240) || /[\x00-\x1f\x7f]/.test(r.title) || !text(r.instructions, 16384) || /[\x00-\x08\x0b-\x1f\x7f]/.test(r.instructions)) throw fail();
}
export function parseIssueTaskView(input: unknown, original?: string): GithubIssueTaskView {
  const v = object(input, ["original", "project", "session", "issueAction", "started", "stopped", "returned", "joined", "result", "error"]);
  if (![v.original, v.project, v.session, v.issueAction].every(uuid) || (original !== undefined && original !== v.original)
    || [v.started, v.stopped, v.returned, v.joined].some(v => typeof v !== "boolean") || (v.returned && !v.started) || (v.joined && !v.returned)
    || (v.error !== null && (!text(v.error, 1024) || !v.joined)) || (v.result !== null && (!v.joined || v.error !== null))) throw fail();
  if (v.result !== null) {
    const result = parseIssueTaskResult(v.result, String(v.project), String(v.original));
    if (result.issueAction !== v.issueAction) throw fail();
  }
  return structuredClone(input) as GithubIssueTaskView;
}
export function parseIssueTaskResult(input: unknown, project: string, original: string): GithubIssueTaskResult {
    const r = object(input, ["original", "project", "revision", "phase", "issueAction", "issueNumber", "owner", "repository", "provider", "title", "instructions", "copyId", "baseline", "sourceCommit", "preparedCopy", "baselineCommit"]);
    task({project:r.project, projectRevision:1, issueAction:r.issueAction, provider:r.provider, title:r.title, instructions:r.instructions});
    if (r.original !== original || r.project !== project || !uuid(r.original) || !Number.isSafeInteger(r.issueNumber) || (r.issueNumber as number) < 1 || (r.issueNumber as number) > 2147483647
      || !text(r.owner, 39) || !text(r.repository, 100) || !text(r.copyId, 256) || !r.copyId.startsWith("agent:") || !uuid(r.copyId.slice(6)) || !hash(r.baseline, 64) || !hash(r.sourceCommit, 40)) throw fail();
    if (r.phase === "prepared" && r.revision === 2) {
      const copy = object(r.preparedCopy, ["projectId", "workingCopyId", "rootGeneration"]);
      if (copy.projectId !== project || copy.workingCopyId !== r.copyId || !text(copy.rootGeneration, 256) || !hash(r.baselineCommit, 40)) throw fail();
    } else if (r.phase !== "copyIntent" || r.revision !== 1 || r.preparedCopy !== null || r.baselineCommit !== null) throw fail();
  return structuredClone(input) as GithubIssueTaskResult;
}
export function createGithubIssueTaskApi(invoke: Invoke): GithubIssueTaskApi {
  const known = new Map<string, GithubIssueTaskSelection>(), submitted = new Set<string>();
  const parse = (input: unknown, original?: string) => {
    const v = parseIssueTaskView(input, original), selected = known.get(v.original);
    if (selected && (v.session !== selected.session || v.project !== selected.task.project || v.issueAction !== selected.task.issueAction || (v.result && (v.result.provider !== selected.task.provider || v.result.title !== selected.task.title || v.result.instructions !== selected.task.instructions)))) throw fail();
    return v;
  };
  return {
    async prepare(input) {
      if (known.size >= 8) throw fail();
      const r = object(input, ["session", "task"]); if (!uuid(r.session)) throw fail(); task(r.task);
      const selected = structuredClone(input), v = parse(await invoke("prepare_github_issue_task", {request:selected}));
      if (v.project !== selected.task.project || v.issueAction !== selected.task.issueAction || v.session !== selected.session || v.started || v.stopped || v.result || known.has(v.original)) throw fail();
      known.set(v.original, selected); return v;
    },
    async submit(original) {
      if (!uuid(original) || !known.has(original) || submitted.has(original)) throw fail();
      submitted.add(original); return parse(await invoke("submit_github_issue_task", {original}), original);
    },
    async status(original) { if (!uuid(original)) throw fail(); return parse(await invoke("github_issue_task_status", {original}), original); },
    async list() { const r = await invoke<unknown>("get_github_issue_tasks"); if (!Array.isArray(r) || r.length > 8) throw fail(); const values = r.map(v => parse(v)); if (new Set(values.map(v => v.original)).size !== values.length) throw fail(); return values; },
    async stop(original) { if (!uuid(original)) throw fail(); submitted.add(original); await invoke("cancel_github_issue_task", {original}); },
  };
}
