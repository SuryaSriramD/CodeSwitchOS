import { webcrypto } from "node:crypto";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { AppSnapshot, OpenProjectRequest, ProjectOpenReceipt, ProjectSelectionApi, ProjectSelectionView } from "@codeswitchos/shared";
import { ProjectSelectionOwner, selectionDigest } from "./project-selection-owner";
const commandId = "11111111-1111-4111-8111-111111111111", projectId = "22222222-2222-4222-8222-222222222222";
const request = (): OpenProjectRequest => ({ commandId, expectedProjectId: null, expectedProjectRevision: 0, expectedCatalogRevision: 0, operation: { kind: "register", name: "Project", rootPath: "/projects/example" } });
const receipt = (r = request()): ProjectOpenReceipt => ({ commandId: r.commandId, projectId, projectRevision: r.expectedProjectRevision + 1, catalogRevision: r.expectedCatalogRevision + 1, duplicate: false, executionAvailable: false });
const snapshot = { revision: 1, project: { id: projectId, name: "Project", rootPath: "/projects/example", createdAt: "2026-10-15" } } as AppSnapshot;
const storageKey = "codeswitchos.project-selection.v1";
async function publication(r = request()): Promise<ProjectSelectionView> {
  return { request: structuredClone(r), requestDigest: await selectionDigest(r), returned: true, joined: true, stopped: false, recoveryRequired: false,
    result: receipt(r), error: null, publication: crypto.randomUUID() };
}
function fixture() {
  let view: ProjectSelectionView | null = null;
  const native = {
    submit: vi.fn<ProjectSelectionApi["submit"]>().mockImplementation(async r => structuredClone(view = await publication(r))),
    status: vi.fn<ProjectSelectionApi["status"]>().mockImplementation(async () => { if (!view) throw Error("Unavailable"); return structuredClone(view); }),
    list: vi.fn<ProjectSelectionApi["list"]>().mockImplementation(async () => view ? [structuredClone(view)] : []),
    stop: vi.fn<ProjectSelectionApi["stop"]>().mockImplementation(async () => { if (!view) throw Error("Unavailable"); view.stopped = true; return structuredClone(view); }),
    acknowledge: vi.fn<ProjectSelectionApi["acknowledge"]>().mockResolvedValue(undefined),
  };
  const api = { projectSelection: native, openLocalProject: vi.fn().mockRejectedValue(Error("Legacy route forbidden")), getProjectOpenReceipt: vi.fn().mockResolvedValue(null) };
  return { api, native, owner: new ProjectSelectionOwner(api, native), get view() { return view; }, set view(value) { view = value; } };
}
beforeEach(() => { vi.stubGlobal("crypto", webcrypto); localStorage.clear(); });
afterEach(() => vi.unstubAllGlobals());
it("persists the original before submit and ACKs only after receipt/snapshot incorporation", async () => {
  const f = fixture(), r = request();
  f.native.submit.mockImplementationOnce(async input => { expect(JSON.parse(localStorage.getItem(storageKey)!).request).toEqual(r); return f.view = await publication(input); });
  const result = await f.owner.submit(r); expect(f.native.acknowledge).not.toHaveBeenCalled();
  f.native.acknowledge.mockImplementation(async () => { expect(JSON.parse(localStorage.getItem(storageKey)!).receipt).toEqual(result); });
  await f.owner.incorporate(r, result, snapshot);
  expect(f.native.acknowledge).toHaveBeenCalledExactlyOnceWith({ commandId, publication: f.view!.publication });
  expect(localStorage.getItem(storageKey)).toBeNull(); expect(f.api.openLocalProject).not.toHaveBeenCalled();
});
it("lost submission replies recover by original status without resubmission", async () => {
  const f = fixture(), r = request();
  f.native.submit.mockImplementationOnce(async input => { f.view = await publication(input); throw Error("Lost reply"); });
  await expect(f.owner.submit(r)).rejects.toThrow("Lost reply");
  await expect(f.owner.submit(r)).rejects.toThrow();
  expect(await f.owner.recover(r)).toEqual(receipt());
  expect(f.native.status).toHaveBeenCalledExactlyOnceWith({ commandId }); expect(f.native.submit).toHaveBeenCalledOnce();
});
it("a returned worker cannot publish before its actual join", async () => {
  const f = fixture();
  f.native.submit.mockImplementationOnce(async r => { f.view = await publication(r); return { ...f.view, joined: false, result: null, publication: null }; });
  const pending = f.owner.submit(request()); await vi.waitFor(() => expect(f.native.submit).toHaveBeenCalledOnce());
  expect(f.native.acknowledge).not.toHaveBeenCalled();
  expect(await pending).toEqual(receipt()); expect(f.native.status).toHaveBeenCalled();
});
it.each(["digest", "scope", "result", "publication", "unjoined"])("rejects a mismatched %s and retains original recovery", async mode => {
  const f = fixture(); f.native.submit.mockImplementationOnce(async r => {
    const v = await publication(r); f.view = v;
    if (mode === "digest") v.requestDigest = "0".repeat(64);
    if (mode === "scope") v.request.expectedProjectRevision++;
    if (mode === "result") v.result!.commandId = crypto.randomUUID();
    if (mode === "publication") v.publication = null;
    if (mode === "unjoined") v.joined = false;
    return v;
  });
  await expect(f.owner.submit(request())).rejects.toThrow();
  expect(f.owner.request).toEqual(request()); expect(f.native.acknowledge).not.toHaveBeenCalled(); expect(f.native.submit).toHaveBeenCalledOnce();
});
it("discovers an original after reload without submitting it", async () => {
  const f = fixture(); f.view = await publication();
  const reopened = new ProjectSelectionOwner(f.api, f.native); await reopened.discover();
  expect(reopened.request).toEqual(request()); expect(await reopened.recover(request())).toEqual(receipt());
  expect(f.native.submit).not.toHaveBeenCalled();
});
it("restart uses the exact durable receipt when the complete live list has no original", async () => {
  const f = fixture(); localStorage.setItem(storageKey, JSON.stringify({ request: request() })); f.api.getProjectOpenReceipt.mockResolvedValue(receipt());
  const reopened = new ProjectSelectionOwner(f.api, f.native);
  const saved = await reopened.recover(request()); expect(saved).toEqual(receipt());
  await reopened.incorporate(request(), saved!, snapshot);
  expect(f.api.getProjectOpenReceipt).toHaveBeenCalledExactlyOnceWith(request()); expect(f.native.submit).not.toHaveBeenCalled(); expect(f.native.acknowledge).not.toHaveBeenCalled();
  expect(reopened.request).toBeNull();
});
it("missing live and durable history remains pending and cannot become a fresh request", async () => {
  const f = fixture(); localStorage.setItem(storageKey, JSON.stringify({ request: request() }));
  const reopened = new ProjectSelectionOwner(f.api, f.native); expect(await reopened.recover(request())).toBeNull();
  await expect(reopened.submit({ ...request(), commandId: crypto.randomUUID() })).rejects.toThrow();
  expect(reopened.request).toEqual(request()); expect(f.native.submit).not.toHaveBeenCalled(); expect(f.native.acknowledge).not.toHaveBeenCalled();
});
it("lost ACK after native retirement retries its exact publication without status or submission", async () => {
  const f = fixture(), r = request(); const saved = await f.owner.submit(r);
  f.native.acknowledge.mockImplementationOnce(async () => { f.view = null; throw Error("Lost ACK"); });
  await expect(f.owner.incorporate(r, saved, snapshot)).rejects.toThrow("Lost ACK");
  f.api.getProjectOpenReceipt.mockResolvedValue(saved);
  const reopened = new ProjectSelectionOwner(f.api, f.native); expect(await reopened.recover(r)).toEqual(saved);
  await reopened.incorporate(r, saved, snapshot);
  expect(f.native.acknowledge).toHaveBeenCalledTimes(2); expect(f.native.status).not.toHaveBeenCalled(); expect(f.native.submit).toHaveBeenCalledOnce();
});
it("Stop remains an original negative control and a joined no-effect result can be acknowledged", async () => {
  const f = fixture(); f.view = { ...await publication(), result: null, error: "Stopped before publication", stopped: true };
  await f.owner.discover(); await f.owner.stop(); expect(f.native.stop).toHaveBeenCalledExactlyOnceWith({ commandId });
  expect(f.owner.noEffect()).toBe("Stopped before publication"); await f.owner.acknowledgeNoEffect();
  expect(f.native.submit).not.toHaveBeenCalled(); expect(f.native.acknowledge).toHaveBeenCalledOnce(); expect(f.owner.request).toBeNull();
});
it("ambiguous discovery and corrupt local recovery never fall back to legacy selection", async () => {
  const f = fixture(); f.native.list.mockResolvedValue([await publication(), await publication({ ...request(), commandId: crypto.randomUUID() })]);
  await expect(f.owner.submit(request())).rejects.toThrow(); expect(f.owner.blocked).toBe(true);
  localStorage.setItem(storageKey, "corrupt"); const corrupt = new ProjectSelectionOwner(f.api, f.native);
  await expect(corrupt.submit(request())).rejects.toThrow(); expect(f.native.submit).not.toHaveBeenCalled(); expect(f.api.openLocalProject).not.toHaveBeenCalled();
});
it("snapshot drift behind the saved receipt cannot acknowledge or clear the original", async () => {
  const f = fixture(), r = request(), saved = await f.owner.submit(r);
  await expect(f.owner.incorporate(r, saved, { ...snapshot, revision: 0 })).rejects.toThrow();
  expect(f.native.acknowledge).not.toHaveBeenCalled(); expect(f.owner.request).toEqual(r);
});

it("an unavailable recovery store prevents submission before any native effect", async () => {
  const f = fixture(); const write = vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => { throw Error("Storage unavailable"); });
  await expect(f.owner.submit(request())).rejects.toThrow("Storage unavailable");
  expect(f.native.submit).not.toHaveBeenCalled(); expect(f.owner.request).toBeNull(); write.mockRestore();
});

it("a different Register result cannot acknowledge the actual accepted publication", async () => {
  const f = fixture(), r = request(), saved = await f.owner.submit(r);
  const changed = { ...saved, projectId: crypto.randomUUID() };
  await expect(f.owner.incorporate(r, changed, { ...snapshot, project: { ...snapshot.project!, id: changed.projectId } })).rejects.toThrow();
  expect(f.native.acknowledge).not.toHaveBeenCalled(); expect(f.owner.request).toEqual(r);
});
it("an equal-revision snapshot must contain the exact saved project", async () => {
  const f = fixture(), r = request(), saved = await f.owner.submit(r);
  await expect(f.owner.incorporate(r, saved, { ...snapshot, project: { ...snapshot.project!, id: crypto.randomUUID() } })).rejects.toThrow();
  expect(f.native.acknowledge).not.toHaveBeenCalled(); expect(f.owner.request).toEqual(r);
});
it("retired publication ACK cannot authenticate a changed local receipt", async () => {
  const f = fixture(), r = request(), saved = receipt(r);
  localStorage.setItem(storageKey, JSON.stringify({ request: r, publication: crypto.randomUUID(), receipt: { ...saved, projectId: crypto.randomUUID() } }));
  f.api.getProjectOpenReceipt.mockResolvedValue(saved);
  const reopened = new ProjectSelectionOwner(f.api, f.native);
  await expect(reopened.recover(r)).rejects.toThrow();
  expect(f.native.acknowledge).not.toHaveBeenCalled(); expect(f.native.submit).not.toHaveBeenCalled(); expect(reopened.request).toEqual(r);
});
it("a later current snapshot may show another project after exact original recovery", async () => {
  const f = fixture(), r = request(), saved = await f.owner.submit(r);
  await f.owner.incorporate(r, saved, { ...snapshot, revision: 2, project: { ...snapshot.project!, id: crypto.randomUUID() } });
  expect(f.native.acknowledge).toHaveBeenCalledOnce(); expect(f.owner.request).toBeNull();
});

it("a success marker changed to no-effect still recovers the authenticated committed receipt", async () => {
  const f = fixture(), r = request();
  localStorage.setItem(storageKey, JSON.stringify({ request: r, publication: crypto.randomUUID(), noEffect: "No changes" }));
  f.api.getProjectOpenReceipt.mockResolvedValue(receipt(r));
  const reopened = new ProjectSelectionOwner(f.api, f.native);
  const saved = await reopened.recover(r); expect(saved).toEqual(receipt(r)); expect(reopened.noEffect()).toBeNull();
  expect(f.native.acknowledge).not.toHaveBeenCalled();
  await reopened.incorporate(r, saved!, snapshot); expect(reopened.request).toBeNull();
});
it("a retired negative marker with missing durable history remains unresolved", async () => {
  const f = fixture(), r = request();
  localStorage.setItem(storageKey, JSON.stringify({ request: r, publication: crypto.randomUUID(), noEffect: "No changes" }));
  const reopened = new ProjectSelectionOwner(f.api, f.native); expect(await reopened.recover(r)).toBeNull();
  expect(reopened.noEffect()).toBeNull(); await expect(reopened.acknowledgeNoEffect()).rejects.toThrow();
  expect(f.native.acknowledge).not.toHaveBeenCalled(); expect(reopened.request).toEqual(r);
});

it("matches the native selection codec for Unicode and explicit null scope", async () => {
  expect(await selectionDigest({ ...request(), operation: { kind: "register", name: "Project 世界", rootPath: "/projects/example" } }))
    .toBe("89561d5053cff6e8e0a2a45ed6b59ddac66428ce346d23cac9ab0cac7c7ed1fc");
});
