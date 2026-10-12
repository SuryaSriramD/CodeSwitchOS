import type { GithubPublicationApi, GithubPublicationPreview, GithubPublicationSelection, ExternalHistoryReadView } from "@codeswitchos/shared";
type Invoke = <T>(command: string, args?: Record<string, unknown>) => Promise<T>;
const unavailable = () => new Error("The local publication preview is unavailable. Inspect the original workflow before preparing another.");
const uuid = (v: unknown): v is string => typeof v === "string" && /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(v) && v !== "00000000-0000-0000-0000-000000000000";
const hash = (v: unknown, size = 64) => typeof v === "string" && new RegExp(`^[0-9a-f]{${size}}$`).test(v);
function object(v: unknown, fields: string[]): Record<string, unknown> {
  if (!v || typeof v !== "object" || Array.isArray(v)) throw unavailable();
  const r = v as Record<string, unknown>;
  if (Object.keys(r).length !== fields.length || fields.some(k => !Object.hasOwn(r, k))) throw unavailable();
  return r;
}
function text(v: unknown, max: number): v is string { return typeof v === "string" && v.length > 0 && new TextEncoder().encode(v).length <= max; }
function selection(input: GithubPublicationSelection) {
  const v = object(input, ["project", "projectRevision", "issueAction", "workingCopyId", "baseCommit", "baseBranch", "title", "body"]);
  if (!uuid(v.project) || !uuid(v.issueAction) || !Number.isSafeInteger(v.projectRevision) || (v.projectRevision as number) < 1
    || !text(v.workingCopyId, 256) || !hash(v.baseCommit, 40) || !text(v.baseBranch, 200) || !text(v.title, 160) || typeof v.body !== "string" || new TextEncoder().encode(v.body).length > 16384) throw unavailable();
  return structuredClone(input);
}
export function parsePublicationPreview(input: unknown, project: string, original: string): GithubPublicationPreview {
  if (new TextEncoder().encode(JSON.stringify(input)).length > 512 * 1024) throw unavailable();
  const v = object(input, ["original", "project", "issueAction", "issueNumber", "issueEvidenceDigest", "owner", "repository", "workingCopy", "snapshot", "baseBranch", "headBranch", "title", "body", "contentDigest"]);
  const w = object(v.workingCopy, ["projectId", "workingCopyId", "rootGeneration"]), s = object(v.snapshot, ["repositoryId", "stateToken", "commit", "tree", "baseCommit", "baseTree", "files", "patch", "patchDigest"]);
  if (v.original !== original || v.project !== project || !uuid(v.original) || !uuid(v.project) || !uuid(v.issueAction) || !Number.isSafeInteger(v.issueNumber) || (v.issueNumber as number) < 1 || (v.issueNumber as number) > 2147483647
    || !hash(v.issueEvidenceDigest) || !text(v.owner, 39) || !text(v.repository, 100) || !hash(v.contentDigest)
    || w.projectId !== project || !text(w.workingCopyId, 256) || !text(w.rootGeneration, 256)
    || !text(s.repositoryId, 256) || !text(s.stateToken, 256) || [s.commit, s.tree, s.baseCommit, s.baseTree].some(v => !hash(v, 40))
    || !Array.isArray(s.files) || s.files.length < 1 || s.files.length > 128 || typeof s.patch !== "string" || new TextEncoder().encode(s.patch).length > 256 * 1024 || !hash(s.patchDigest)
    || !text(v.baseBranch, 200) || v.headBranch !== `codeswitch/${original}` || !text(v.title, 160) || typeof v.body !== "string" || new TextEncoder().encode(v.body).length > 16384) throw unavailable();
  const paths = s.files.map(raw => {
    const f = object(raw, ["path", "previousPath", "oldBlob", "newBlob", "oldMode", "newMode", "binaryContentOmitted"]);
    if (!text(f.path, 4096) || (f.previousPath !== null && !text(f.previousPath, 4096)) || !hash(f.oldBlob, 40) || !hash(f.newBlob, 40)
      || !Number.isSafeInteger(f.oldMode) || !Number.isSafeInteger(f.newMode) || (f.oldMode as number) < 0 || (f.newMode as number) < 0 || typeof f.binaryContentOmitted !== "boolean") throw unavailable();
    return f.path;
  });
  if (new Set(paths).size !== paths.length || paths.some((p, i) => i > 0 && p <= paths[i - 1]!)) throw unavailable();
  return structuredClone(input) as GithubPublicationPreview;
}
function view(input: unknown, original?: string): ExternalHistoryReadView {
  const v = object(input, ["original", "project", "started", "stopped", "returned", "joined"]);
  if (!uuid(v.original) || !uuid(v.project) || (original !== undefined && v.original !== original) || [v.started, v.stopped, v.returned, v.joined].some(v => typeof v !== "boolean") || (v.joined && (!v.started || !v.returned))) throw unavailable();
  return structuredClone(input) as ExternalHistoryReadView;
}
export function createGithubPublicationApi(invoke: Invoke): GithubPublicationApi {
  const pending = new Map<string, GithubPublicationSelection>();
  return {
    async prepare(input) {
      if (pending.size >= 8) throw unavailable(); const selected = selection(input);
      const v = view(await invoke("prepare_github_publication_preview", { request: selected }));
      if (v.project !== selected.project || v.started || v.stopped || pending.has(v.original)) throw unavailable(); pending.set(v.original, selected); return v;
    },
    async capture(original) {
      const selected = pending.get(original); if (!selected) throw unavailable(); pending.delete(original);
      const preview = parsePublicationPreview(await invoke("capture_github_publication_preview", { original }), selected.project, original);
      if (preview.issueAction !== selected.issueAction || preview.workingCopy.workingCopyId !== selected.workingCopyId || preview.snapshot.baseCommit !== selected.baseCommit || preview.baseBranch !== selected.baseBranch || preview.title !== selected.title || preview.body !== selected.body) throw unavailable();
      return preview;
    },
    async status(original) { if (!uuid(original)) throw unavailable(); return view(await invoke("github_publication_preview_status", { original }), original); },
    async list() { const values = await invoke<unknown>("get_github_publication_previews"); if (!Array.isArray(values) || values.length > 8) throw unavailable(); const parsed = values.map(v => view(v)); if (new Set(parsed.map(v => v.original)).size !== parsed.length) throw unavailable(); return parsed; },
    async stop(original) { if (!uuid(original)) throw unavailable(); pending.delete(original); await invoke("cancel_github_publication_preview", { original }); },
  };
}
