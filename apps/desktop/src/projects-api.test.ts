import { beforeEach, describe, expect, it, vi } from "vitest";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { createCoordinatorApi } from "./api";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn(), isTauri: vi.fn() }));
beforeEach(() => { vi.mocked(invoke).mockReset(); vi.mocked(isTauri).mockReturnValue(true); });

describe("project catalog IPC", () => {
  it("preserves exact command and search identities with no automatic mutations or fallback", async () => {
    const api = createCoordinatorApi();
    const request = { commandId: "exact-command", expectedProjectId: null, expectedProjectRevision: 0,
      expectedCatalogRevision: 0, operation: { kind: "register" as const, name: "Project", rootPath: "/projects/local" } };
    const evidence = { expectedProjectId: "selected-project", expectedProjectRevision: 7, query: "source" };
    expect(invoke).not.toHaveBeenCalled(); vi.mocked(invoke).mockRejectedValue("state changed");
    await expect(api.getProjectCatalog()).rejects.toEqual("state changed");
    await expect(api.openLocalProject(request)).rejects.toEqual("state changed");
    await expect(api.getProjectOpenReceipt(request)).rejects.toEqual("state changed");
    await expect(api.getProjectEvidence(evidence)).rejects.toEqual("state changed");
    expect(vi.mocked(invoke).mock.calls).toEqual([
      ["get_project_catalog"], ["open_local_project", { request }],
      ["get_project_open_receipt", { request }], ["get_project_evidence", { request: evidence }],
    ]);
  });

  it("keeps browser projects unavailable while enforcing scope on synthetic evidence", async () => {
    vi.mocked(isTauri).mockReturnValue(false); const api = createCoordinatorApi();
    await expect(api.getProjectCatalog()).rejects.toThrow(/native desktop/);
    const snapshot = await api.createProject({ name: "Demo", rootPath: "/demo" }, 0);
    const request = { expectedProjectId: snapshot.project!.id, expectedProjectRevision: snapshot.revision, query: "" };
    await expect(api.getProjectEvidence(request)).resolves.toMatchObject({ projectId: snapshot.project!.id, projectRevision: snapshot.revision });
    await expect(api.getProjectEvidence({ ...request, expectedProjectId: "foreign" })).rejects.toThrow(/changed/);
    await expect(api.getProjectEvidence({ ...request, expectedProjectRevision: 0 })).rejects.toThrow(/changed/);
    expect(invoke).not.toHaveBeenCalled();
  });
});

it("routes retained project selection using exact original identities without fallback", async () => {
  const api = createCoordinatorApi().projectSelection!;
  const request = { commandId: "11111111-1111-4111-8111-111111111111", expectedProjectId: null, expectedProjectRevision: 0,
    expectedCatalogRevision: 0, operation: { kind: "register" as const, name: "Project", rootPath: "/projects/local" } };
  const identity = { commandId: request.commandId }, acknowledgement = { ...identity, publication: "22222222-2222-4222-8222-222222222222" };
  vi.mocked(invoke).mockRejectedValue("original unavailable");
  await expect(api.submit(request)).rejects.toEqual("original unavailable");
  await expect(api.status(identity)).rejects.toEqual("original unavailable");
  await expect(api.list()).rejects.toEqual("original unavailable");
  await expect(api.stop(identity)).rejects.toEqual("original unavailable");
  await expect(api.acknowledge(acknowledgement)).rejects.toEqual("original unavailable");
  expect(vi.mocked(invoke).mock.calls).toEqual([
    ["submit_project_selection", { request }], ["get_project_selection", { request: identity }], ["list_project_selections"],
    ["stop_project_selection", { request: identity }], ["acknowledge_project_selection", { request: acknowledgement }],
  ]);
});
