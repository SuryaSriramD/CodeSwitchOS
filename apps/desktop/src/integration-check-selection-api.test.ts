import { describe, expect, it, vi } from "vitest";
import type { IntegrationCheckSelectionContextRequest, IntegrationCheckSelectionInspectRequest, IntegrationCheckSelectionReadRequest, SelectIntegrationChecks } from "@codeswitchos/shared";
import wire from "./__fixtures__/integration-check-selection-desktop-wire.json";
import { createIntegrationCheckSelectionApi } from "./integration-check-selection-api";
import { createIntegrationCandidatesApi } from "./integration-candidates-api";
const j = wire.journey;
const context = j.contextRequest.request as IntegrationCheckSelectionContextRequest;
const inspect = j.inspectRequest.request as IntegrationCheckSelectionInspectRequest;
const save = j.request as SelectIntegrationChecks;
describe("required-check IPC adapter", () => {
  it("forwards all five exact endpoint requests without new IDs or implicit work", async () => {
    const invoke = vi.fn().mockResolvedValue(null), api = createIntegrationCheckSelectionApi(invoke);
    expect(invoke).not.toHaveBeenCalled();
    await api.readIntegrationCheckSelectionContext(context); await api.selectRequiredIntegrationChecks(save); await api.getIntegrationCheckSelectionLookup(save);
    await api.inspectIntegrationCheckSelection(inspect); await api.getIntegrationCheckSelectionReadStatus(j.contextRequest as IntegrationCheckSelectionReadRequest);
    expect(invoke.mock.calls).toEqual([
      ["read_integration_check_selection_context", { request: context }], ["select_required_integration_checks", { request: save }],
      ["get_integration_check_selection_lookup", { request: save }], ["inspect_integration_check_selection", { request: inspect }],
      ["get_integration_check_selection_read_status", { request: j.contextRequest }],
    ]);
  });
  it("keeps both tagged status identities exact and exposes no cancellation or execution method", async () => {
    const invoke = vi.fn().mockResolvedValue(null), api = createIntegrationCheckSelectionApi(invoke);
    await api.getIntegrationCheckSelectionReadStatus(j.inspectRequest as IntegrationCheckSelectionReadRequest);
    expect(invoke).toHaveBeenCalledWith("get_integration_check_selection_read_status", { request: j.inspectRequest });
    expect(Object.keys(api)).toEqual(["readIntegrationCheckSelectionContext", "selectRequiredIntegrationChecks", "getIntegrationCheckSelectionLookup", "inspectIntegrationCheckSelection", "getIntegrationCheckSelectionReadStatus"]);
  });
  it("factory extension composes selection with existing candidate and review routes", async () => {
    const invoke = vi.fn().mockResolvedValue(null), api = createIntegrationCandidatesApi(invoke);
    await api.selectRequiredIntegrationChecks(save); await api.getIntegrationCheckSelectionLookup(save);
    expect(invoke.mock.calls).toEqual([["select_required_integration_checks", { request: save }], ["get_integration_check_selection_lookup", { request: save }]]);
    expect(typeof api.createIntegrationCandidate).toBe("function"); expect(typeof api.prepareApplicationReview).toBe("function");
  });
  it("browser preview rejects every operation without synthetic selection history", async () => {
    const api = createIntegrationCheckSelectionApi(null);
    for (const call of [() => api.readIntegrationCheckSelectionContext(context), () => api.selectRequiredIntegrationChecks(save),
      () => api.getIntegrationCheckSelectionLookup(save), () => api.inspectIntegrationCheckSelection(inspect),
      () => api.getIntegrationCheckSelectionReadStatus(j.contextRequest as IntegrationCheckSelectionReadRequest)]) await expect(call()).rejects.toThrow(/native desktop/);
  });
});
