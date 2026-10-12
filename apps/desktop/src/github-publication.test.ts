import { describe, it, expect, vi } from "vitest";
import type { GithubPublicationPreview, GithubPublicationSelection, ExternalHistoryReadView } from "@codeswitchos/shared";
import { createGithubPublicationApi } from "./github-publication-api";
import { createExternalHistoryApi } from "./external-history-api";
import { publicationOwner } from "./github-publication-owner";
import { createDemoApi } from "./demo";
const original = "11111111-1111-4111-8111-111111111111", project = "22222222-2222-4222-8222-222222222222", issue = "33333333-3333-4333-8333-333333333333";
function selected(): GithubPublicationSelection { return { project, projectRevision: 1, issueAction: issue, workingCopyId: "original", baseCommit: "a".repeat(40), baseBranch: "main", title: "Address issue", body: "Local review" }; }
function view(): ExternalHistoryReadView { return { original, project, started: false, stopped: false, returned: false, joined: false }; }
function preview(): GithubPublicationPreview { return { original, project, issueAction: issue, issueNumber: 42, issueEvidenceDigest: "a".repeat(64), owner: "org", repository: "repo", workingCopy: { projectId: project, workingCopyId: "original", rootGeneration: "b".repeat(64) }, snapshot: { repositoryId: "c".repeat(64), stateToken: "d".repeat(64), commit: "b".repeat(40), tree: "c".repeat(40), baseCommit: "a".repeat(40), baseTree: "d".repeat(40), files: [{ path: "file.txt", previousPath: null, oldBlob: "e".repeat(40), newBlob: "f".repeat(40), oldMode: 33188, newMode: 33188, binaryContentOmitted: false }], patch: "+after\n", patchDigest: "e".repeat(64) }, baseBranch: "main", headBranch: `codeswitch/${original}`, title: "Address issue", body: "Local review", contentDigest: "f".repeat(64) }; }
function deferred<T>() { let resolve!: (value: T) => void; const promise = new Promise<T>(r => { resolve = r; }); return { promise, resolve }; }
function native() { const api = createDemoApi(); Object.defineProperty(api, "transport", { value: "native", writable: true }); api.githubPublication = { prepare: vi.fn().mockResolvedValue(view()), capture: vi.fn().mockResolvedValue(preview()), status: vi.fn().mockResolvedValue({ ...view(), started: true, returned: true, joined: true }), stop: vi.fn().mockResolvedValue(undefined), list: vi.fn().mockResolvedValue([]) }; return api; }
describe("original local publication workflow", () => {
  it("freezes capture fields before await and consumes the original before a lost reply", async () => {
    const invoke = vi.fn().mockResolvedValue(view()), api = createGithubPublicationApi(invoke), request = selected();
    await api.prepare(request); request.title = "different"; invoke.mockResolvedValue(preview());
    await expect(api.capture(original)).resolves.toEqual(preview()); await expect(api.capture(original)).rejects.toThrow();
    expect(invoke.mock.calls.map(c => c[0])).toEqual(["prepare_github_publication_preview", "capture_github_publication_preview"]);
    const second = createGithubPublicationApi(invoke); invoke.mockResolvedValue(view()); await second.prepare(selected()); invoke.mockRejectedValue(new Error("lost reply"));
    await expect(second.capture(original)).rejects.toThrow(); await expect(second.capture(original)).rejects.toThrow();
    expect(invoke.mock.calls.filter(c => c[0] === "capture_github_publication_preview")).toHaveLength(2);
  });
  it("refuses discovered original submission and unexpected authority or secret fields", async () => {
    const invoke = vi.fn().mockResolvedValue([view()]), api = createGithubPublicationApi(invoke);
    await api.list(); await expect(api.capture(original)).rejects.toThrow();
    await expect(api.prepare({ ...selected(), token: "secret" } as GithubPublicationSelection)).rejects.toThrow();
    expect(invoke).toHaveBeenCalledTimes(1);
    for (const bad of [{ ...preview(), project: issue }, { ...preview(), token: "secret" }, { ...preview(), issueAction: original }, { ...preview(), snapshot: { ...preview().snapshot, patch: "x".repeat(256 * 1024 + 1) } }]) {
      invoke.mockResolvedValue(view()); await api.prepare(selected()); invoke.mockResolvedValue(bad); await expect(api.capture(original)).rejects.toThrow();
    }
  });
  it("cold recovery uses a distinct read original and cannot start publication", async () => {
    const readOriginal = "44444444-4444-4444-8444-444444444444", invoke = vi.fn().mockResolvedValue({ ...view(), original: readOriginal }), history = createExternalHistoryApi(invoke);
    await history.prepare({ kind: "publication", project, original }); invoke.mockResolvedValue({ kind: "publication", preview: preview() });
    await expect(history.read(readOriginal)).resolves.toEqual({ kind: "publication", preview: preview() });
    expect(invoke.mock.calls).toEqual([["prepare_github_history_read", { request: { kind: "publication", project, original } }], ["read_github_history", { original: readOriginal }]]);
  });
  it("retains original controls before capture resolves and Stop suppresses late content across remount", async () => {
    const api = native(), capture = deferred<GithubPublicationPreview>(); vi.mocked(api.githubPublication!.capture).mockReturnValue(capture.promise);
    const owner = publicationOwner(api, project), work = owner.capture(selected()); await vi.waitFor(() => expect(api.githubPublication!.capture).toHaveBeenCalledOnce());
    expect(owner.rows.get(original)).toEqual(view()); expect(publicationOwner(api, project)).toBe(owner);
    await owner.stop(original); capture.resolve(preview()); await work;
    expect(owner.preview).toBeNull(); expect(api.githubPublication!.capture).toHaveBeenCalledTimes(1); expect(api.githubPublication!.stop).toHaveBeenCalledWith(original);
  });
  it("fences response after native source or selected project replacement", async () => {
    for (const source of [false, true]) {
      const api = native(), capture = deferred<GithubPublicationPreview>(); vi.mocked(api.githubPublication!.capture).mockReturnValue(capture.promise);
      const owner = publicationOwner(api, project), work = owner.capture(selected()); await vi.waitFor(() => expect(api.githubPublication!.capture).toHaveBeenCalledOnce());
      if (source) api.githubPublication = { ...api.githubPublication!, capture: vi.fn().mockResolvedValue(preview()) };
      publicationOwner(api, source ? project : issue); capture.resolve(preview()); await work; expect(owner.preview).toBeNull(); expect(owner.rows.has(original)).toBe(true);
    }
  });
  it("lost preparation is discovered without allocating or capturing a replacement", async () => {
    const api = native(); vi.mocked(api.githubPublication!.prepare).mockRejectedValue(new Error("lost")); vi.mocked(api.githubPublication!.list).mockResolvedValue([view()]);
    const owner = publicationOwner(api, project); await owner.capture(selected()); await owner.refresh(); await owner.stop(original);
    expect(owner.rows.get(original)?.stopped).toBe(true); expect(api.githubPublication!.capture).not.toHaveBeenCalled(); expect(api.githubPublication!.prepare).toHaveBeenCalledTimes(1);
  });
});
