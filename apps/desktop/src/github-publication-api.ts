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
  const v = object(input, ["original", "project", "issueAction", "issueNumber", "issueEvidenceDigest", "owner", "repository", "workingCopy", "snapshot", "baseBranch", "headBranch", "title", "body", "contentDigest", ...["gitData", "restPlan"].filter(key => input && typeof input === "object" && Object.hasOwn(input, key))]);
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
  if (Object.hasOwn(v, "gitData")) gitData(v.gitData, s);
  if (Object.hasOwn(v, "restPlan")) restPlan(v.restPlan, v);
  return structuredClone(input) as GithubPublicationPreview;
}
function gitData(input: unknown, snapshot: Record<string, unknown>) {
  const v = object(input, ["format", "digest", "baseCommit", "commits", "blobCount", "treeCount", "objectBytes"]);
  if (v.format !== 1 || !hash(v.digest) || v.baseCommit !== snapshot.baseCommit || !Array.isArray(v.commits) || v.commits.length < 1 || v.commits.length > 64
    || !Number.isSafeInteger(v.blobCount) || (v.blobCount as number) < 1 || (v.blobCount as number) > 20000 || !Number.isSafeInteger(v.treeCount) || (v.treeCount as number) < 1 || (v.treeCount as number) > 2048
    || !Number.isSafeInteger(v.objectBytes) || (v.objectBytes as number) < 1 || (v.objectBytes as number) > 64 * 1024 * 1024) throw unavailable();
  let parent = snapshot.baseCommit; const seen = new Set<unknown>([parent]);
  for (const value of v.commits) {
    const c = object(value, ["oid", "tree", "parents", "author", "committer", "message"]);
    if (!hash(c.oid, 40) || !hash(c.tree, 40) || seen.has(c.oid) || !Array.isArray(c.parents) || c.parents.length !== 1 || c.parents[0] !== parent || typeof c.message !== "string" || new TextEncoder().encode(c.message).length > 16384 || /[\x00-\x08\x0b-\x1f\x7f]/.test(c.message)) throw unavailable();
    for (const identity of [c.author, c.committer]) {
      const who = object(identity, ["name", "email", "timestamp", "offsetMinutes"]);
      if (!text(who.name, 256) || who.name.trim() !== who.name || /[<>\x00-\x1f\x7f]/.test(who.name) || !text(who.email, 256) || !who.email.includes("@") || /[\s<>\x00-\x1f\x7f]/.test(who.email)
        || !Number.isSafeInteger(who.timestamp) || (who.timestamp as number) < 0 || (who.timestamp as number) > 253402300799 || !Number.isSafeInteger(who.offsetMinutes) || Math.abs(who.offsetMinutes as number) > 1439) throw unavailable();
    }
    parent = c.oid; seen.add(c.oid);
  }
  const last = v.commits.at(-1) as Record<string, unknown>;
  if (last.oid !== snapshot.commit || last.tree !== snapshot.tree) throw unavailable();
}

function restPlan(input: unknown, preview: Record<string, unknown>) {
  const v = object(input, ["format", "apiVersion", "configurationDigest", "gitDataDigest", "objectRequests", "serializedBodyBytes", "objectRequestsDigest", "branchRequestDigest", "pullRequestDigest", "draftBody", "digest"]);
  const data = preview.gitData as Record<string, unknown> | undefined;
  if (!data || v.format !== 1 || v.apiVersion !== "2022-11-28" || [v.configurationDigest, v.gitDataDigest, v.objectRequestsDigest, v.branchRequestDigest, v.pullRequestDigest, v.digest].some(v => !hash(v))
    || v.gitDataDigest !== data.digest || !Number.isSafeInteger(v.objectRequests) || v.objectRequests !== (data.blobCount as number) + (data.treeCount as number) + (data.commits as unknown[]).length
    || !Number.isSafeInteger(v.serializedBodyBytes) || (v.serializedBodyBytes as number) < 1 || (v.serializedBodyBytes as number) > 96 * 1024 * 1024
    || v.draftBody !== `${preview.body}\n\n<!-- CodeSwitchOS publication ${preview.original}; Git Data ${data.digest} -->`) throw unavailable();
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
