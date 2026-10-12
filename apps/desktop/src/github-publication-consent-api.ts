import type { GithubPublicationConsentApi, GithubPublicationConsentPreview, GithubPublicationConsentView } from "@codeswitchos/shared";
type Invoke = <T>(command: string, args?: Record<string, unknown>) => Promise<T>;
const failure = () => new Error("The original project consent could not be verified. Inspect its original request before continuing.");
const uuid = (v: unknown): v is string => typeof v === "string" && /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(v) && v !== "00000000-0000-0000-0000-000000000000";
const hash = (v: unknown): v is string => typeof v === "string" && /^[0-9a-f]{64}$/.test(v);
const bounded = (v: unknown, max: number): v is string => typeof v === "string" && v.length > 0 && v.length <= max && !/[\x00-\x1f\x7f]/.test(v);
const rights = (v: unknown) => Array.isArray(v) && v.length > 0 && v.length <= 2 && v.every((r,i) => ["draftPullRequest","newBranch"].includes(r) && (i === 0 || v[i-1] < r));
function object(value: unknown, fields: string[]): Record<string, unknown> {
  if (!value || typeof value !== "object" || Array.isArray(value)) throw failure();
  const v = value as Record<string, unknown>;
  if (Object.keys(v).length !== fields.length || fields.some(k => !Object.hasOwn(v,k))) throw failure();
  return v;
}
export const consentIdentity = (v: GithubPublicationConsentView) => JSON.stringify([v.original,v.setupOriginal,v.project]);
export const previewIdentity = (p: GithubPublicationConsentPreview) => JSON.stringify([p.original,p.setupOriginal,p.connection,p.project,p.projectName,p.localPath,p.workingCopy.projectId,p.workingCopy.workingCopyId,p.workingCopy.rootGeneration,p.owner,p.repository,p.rights,p.digest]);
export function createGithubPublicationConsentApi(invoke: Invoke): GithubPublicationConsentApi {
  const originals = new Map<string,string>(); const previews = new Map<string,string>(); const digests = new Map<string,string>(); const revocations = new Set<string>();
  function parse(value: unknown, expected?: string): GithubPublicationConsentView {
    const v = object(value,["profile","originalRevocationObserved","original","setupOriginal","project","phase","stopped","originalCommitObserved","preview"]);
    if (v.profile !== "github.publish.v1" || typeof v.originalRevocationObserved !== "boolean" || !uuid(v.original) || !uuid(v.setupOriginal) || !uuid(v.project) || (expected !== undefined && v.original !== expected)
      || typeof v.phase !== "string" || !["retained","preparing","preview","approving","approved","recoveryRequired","revoking","revoked"].includes(String(v.phase))
      || typeof v.stopped !== "boolean" || typeof v.originalCommitObserved !== "boolean") throw failure();
    if (v.preview !== null) {
      const p = object(v.preview,["original","setupOriginal","connection","project","projectName","localPath","workingCopy","owner","repository","rights","digest","state"]);
      const copy = object(p.workingCopy,["projectId","workingCopyId","rootGeneration"]);
      if (p.original !== v.original || p.setupOriginal !== v.setupOriginal || p.project !== v.project || !uuid(p.connection) || !bounded(p.projectName,512) || !bounded(p.localPath,4096) || !p.localPath.startsWith("/")
        || copy.projectId !== v.project || !bounded(copy.workingCopyId,256) || !bounded(copy.rootGeneration,1024)
        || typeof p.owner !== "string" || p.owner.length > 39 || !/^[a-z0-9]+(?:-[a-z0-9]+)*$/.test(p.owner)
        || typeof p.repository !== "string" || p.repository.length > 100 || !/^[a-z0-9._-]+$/.test(p.repository) || [".",".."].includes(p.repository)
        || !rights(p.rights) || !hash(p.digest) || typeof p.state !== "string" || !["preview","attempted","approved","recoveryRequired","revocationAttempted","revoked"].includes(String(p.state))) throw failure();
    }
    if ((v.phase === "preview" || v.phase === "approved" || v.phase === "revoked") && (v.preview === null || (v.preview as GithubPublicationConsentPreview).state !== v.phase)) throw failure();
    if (v.phase === "revoked" && (!v.stopped || !v.originalRevocationObserved)) throw failure();
    const result = structuredClone(v) as unknown as GithubPublicationConsentView;
    const known = originals.get(result.original); const preview = previews.get(result.original);
    if ((known && known !== consentIdentity(result)) || (preview && (!result.preview || preview !== previewIdentity(result.preview)))) throw failure();
    if (revocations.has(result.original) && !result.originalRevocationObserved) throw failure();
    return result;
  }
  function retain(v: GithubPublicationConsentView) { if(v.originalRevocationObserved) revocations.add(v.original); originals.set(v.original,consentIdentity(v)); if (v.preview) { previews.set(v.original,previewIdentity(v.preview)); digests.set(v.original,v.preview.digest); } return v; }
  function id(original: string) { if (!uuid(original)) throw failure(); }
  return {
    async prepare(request) {
      const r=object(request,["setupOriginal","project","projectRevision","workingCopyId","rights"]);
      if (!uuid(r.setupOriginal) || !uuid(r.project) || !Number.isSafeInteger(r.projectRevision) || (r.projectRevision as number)<0 || !bounded(r.workingCopyId,256) || !rights(r.rights)) throw failure();
      const expected=structuredClone(request);
      const v=parse(await invoke("preview_github_publication_consent",{request:expected}));
      if (v.setupOriginal !== expected.setupOriginal || v.project !== expected.project || (v.preview && (v.preview.workingCopy.workingCopyId !== expected.workingCopyId || JSON.stringify(v.preview.rights) !== JSON.stringify(expected.rights)))) throw failure();
      return retain(v);
    },
    async approve(original,digest) { id(original); if (!hash(digest) || digests.get(original) !== digest) throw failure(); return retain(parse(await invoke("approve_github_publication_consent",{original,digest}),original)); },
    async status(original) { id(original); return retain(parse(await invoke("github_publication_consent_status",{original}),original)); },
    async inspect(original) { id(original); return retain(parse(await invoke("inspect_github_publication_consent",{original}),original)); },
    async list() { const raw=await invoke<unknown>("get_github_publication_consents"); if (!Array.isArray(raw) || raw.length>32) throw failure(); const values=raw.map(v=>parse(v)); if(new Set(values.map(v=>v.original)).size!==values.length)throw failure(); return values.map(retain); },
    async revoke(original) { id(original); return retain(parse(await invoke("revoke_github_publication_consent",{original}),original)); },
    async stop(original) { id(original); await invoke("cancel_github_publication_consent",{original}); },
  };
}
