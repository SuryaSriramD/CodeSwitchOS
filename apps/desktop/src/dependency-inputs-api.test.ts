import { describe, expect, it, vi } from "vitest";
import { createDependencyInputsApi } from "./dependency-inputs-api";
import { command, id, preparation, scope } from "./dependency-inputs-test-fixtures";
describe("dependency native API boundary", () => {
  it("uses only exact typed commands and no path/config/native authority fields", async () => {
    const invoke = vi.fn().mockResolvedValue({});
    const api = createDependencyInputsApi(invoke);
    await api.getDependencyInputs({ expectedProjectId: id(1) });
    await api.getDependencyArtifacts({ scope, beforeRevision: null });
    await api.changeDependencyInput(command());
    await api.getDependencyInputReceipt(command());
    await api.prepareDependencyWorkspace(preparation());
    await api.getDependencyWorkspaceOwners();
    await api.retryDependencyWorkspaceAck({
      jobId: id(32),
      expectedRevision: 1,
      commandId: id(40)
    });
    expect(invoke.mock.calls.map(c => c[0])).toEqual(["get_dependency_inputs", "get_dependency_artifacts", "change_dependency_input", "get_dependency_input_receipt", "prepare_dependency_workspace", "get_dependency_workspace_owners", "retry_dependency_workspace_ack"]);
    expect(invoke.mock.calls[4][1]).toEqual({ request: preparation() });
    expect(invoke.mock.calls[5][1]).toBeUndefined();
  });
  it("rejects every effect/read endpoint in browser preview", async () => {
    const api = createDependencyInputsApi(null);
    await expect(api.getDependencyInputs({ expectedProjectId: id(1) })).rejects.toThrow(/native desktop/);
    await expect(api.changeDependencyInput(command())).rejects.toThrow(/native desktop/);
    await expect(api.prepareDependencyWorkspace(preparation())).rejects.toThrow(/native desktop/);
    await expect(api.getDependencyWorkspaceOwners()).rejects.toThrow(/native desktop/);
  });
});
