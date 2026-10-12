import type { GithubPublicationCredentialApi, GithubPublicationCredentialView } from "@codeswitchos/shared";
type Invoke = <T>(command: string, args?: Record<string, unknown>) => Promise<T>;
const failure = () => new Error("The original native credential setup could not be verified. Refresh its status; do not start another token entry.");
const uuid = (v: unknown): v is string => typeof v === "string" && /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(v) && v !== "00000000-0000-0000-0000-000000000000";
const owner = (v: unknown): v is string => typeof v === "string" && v.length <= 39 && /^[a-z0-9]+(?:-[a-z0-9]+)*$/.test(v);
const repository = (v: unknown): v is string => typeof v === "string" && v.length <= 100 && /^[a-z0-9._-]+$/.test(v) && v !== "." && v !== "..";
const phases = new Set(["retained", "intentAttempted", "awaitingEntry", "promptIssued", "credentialRetained", "nativeAttempted", "registrationAttempted", "registered", "recoveryRequired"]);
const fields = ["profile", "original", "connection", "owner", "repository", "phase", "stopped", "threadAttached", "startReleased", "workerReturned", "registeredInThisApp", "originalThreadJoined"];
const identity = (v: GithubPublicationCredentialView) => [v.original, v.connection, v.owner, v.repository].join("/");
export function createGithubPublicationCredentialApi(invoke: Invoke): GithubPublicationCredentialApi {
  const originals = new Map<string, GithubPublicationCredentialView>();
  const connections = new Map<string, string>();
  function parse(value: unknown, expected?: string): GithubPublicationCredentialView {
    if (!value || typeof value !== "object" || Array.isArray(value)) throw failure();
    const v = value as Record<string, unknown>;
    if (v.profile !== "github.publish.v1" || Object.keys(v).length !== fields.length || fields.some(k => !Object.hasOwn(v, k)) || !uuid(v.original) || !uuid(v.connection) || !owner(v.owner) || !repository(v.repository)
      || typeof v.phase !== "string" || !phases.has(v.phase) || ["stopped", "threadAttached", "startReleased", "workerReturned", "registeredInThisApp"].some(k => typeof v[k] !== "boolean")
      || v.originalThreadJoined !== null || (expected !== undefined && v.original !== expected)
      || (v.startReleased && !v.threadAttached) || (v.workerReturned && !v.threadAttached)
      || v.registeredInThisApp !== (v.phase === "registered" && !v.stopped)
      || (v.phase === "registered" && (!v.threadAttached || !v.startReleased))) throw failure();
    const result = { ...v } as unknown as GithubPublicationCredentialView;
    const prior = originals.get(result.original);
    if ((prior && identity(prior) !== identity(result)) || (connections.has(result.connection) && connections.get(result.connection) !== result.original)) throw failure();
    return result;
  }
  function retain(v: GithubPublicationCredentialView) {
    originals.set(v.original, v); connections.set(v.connection, v.original); return v;
  }
  const checkOriginal = (id: string) => { if (!uuid(id)) throw failure(); };
  return {
    async prepare(request) {
      if (!request || typeof request !== "object" || Object.keys(request).length !== 2 || !Object.hasOwn(request, "owner") || !Object.hasOwn(request, "repository") || typeof request.owner !== "string" || typeof request.repository !== "string") throw failure();
      const expected = { owner: request.owner.toLowerCase(), repository: request.repository.toLowerCase() };
      if (!owner(expected.owner) || !repository(expected.repository)) throw failure();
      const v = parse(await invoke("prepare_github_publication_credential", { request: expected }));
      if (v.owner !== expected.owner || v.repository !== expected.repository) throw failure();
      return retain(v);
    },
    async submit(original) { checkOriginal(original); if (!originals.has(original)) throw failure(); return retain(parse(await invoke("submit_github_publication_credential", { original }), original)); },
    async status(original) { checkOriginal(original); return retain(parse(await invoke("github_publication_credential_status", { original }), original)); },
    async list() {
      const input = await invoke<unknown>("get_github_publication_credentials");
      if (!Array.isArray(input) || input.length > 16) throw failure();
      const list = input.map(v => parse(v));
      if (new Set(list.map(v => v.original)).size !== list.length || new Set(list.map(v => v.connection)).size !== list.length) throw failure();
      return list.map(retain);
    },
    async stop(original) { checkOriginal(original); await invoke("cancel_github_publication_credential", { original }); },
  };
}
