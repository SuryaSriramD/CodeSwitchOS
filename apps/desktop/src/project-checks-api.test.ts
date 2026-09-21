import { describe, expect, it, vi } from "vitest";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { createCoordinatorApi } from "./api";
import { checkId, id, project, version } from "./project-checks.test-fixtures";
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn(), isTauri: vi.fn() }));
const read = { expectedProjectId: project, expectedProjectRevision: 7 };
const change = { ...read, commandId: id(9), expectedCatalogRevision: 1,
  operation: { kind: "approve" as const, checkId, definitionRevision: 1, definitionHash: version().hash } };
const original = { projectId: project, commandId: id(9) };
const historyRequest = { projectId: project, checkId, beforeRevision: 2, limit: 16 };
const methods = (api: ReturnType<typeof createCoordinatorApi>) => [
  { name: "catalog", command: "get_project_check_catalog", request: read, call: () => api.getProjectCheckCatalog(read) },
  { name: "change", command: "change_project_check_catalog", request: change, call: () => api.changeProjectCheckCatalog(change) },
  { name: "receipt", command: "get_project_check_receipt", request: original, call: () => api.getProjectCheckReceipt(original) },
  { name: "history", command: "get_project_check_history", request: historyRequest, call: () => api.getProjectCheckHistory(historyRequest) },
];
describe("project check IPC", () => {
  it.each([0, 1, 2, 3])("passes exact native request %s without fallback or actor", async index => {
    vi.mocked(isTauri).mockReturnValue(true); vi.mocked(invoke).mockRejectedValue("native failure");
    const method = methods(createCoordinatorApi())[index]; expect(invoke).not.toHaveBeenCalled();
    await expect(method.call()).rejects.toBe("native failure"); expect(invoke).toHaveBeenCalledExactlyOnceWith(method.command, { request: method.request });
  });
  it.each([0, 1, 2, 3])("rejects browser method %s without native or simulated approval", async index => {
    vi.mocked(isTauri).mockReturnValue(false); await expect(methods(createCoordinatorApi())[index].call()).rejects.toThrow(/browser preview/);
    expect(invoke).not.toHaveBeenCalled();
  });
});
