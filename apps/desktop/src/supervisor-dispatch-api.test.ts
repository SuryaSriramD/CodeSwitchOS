import { describe, expect, it, vi } from "vitest";
import broker from "./__fixtures__/supervisor-dispatch-broker.json";
import registry from "./__fixtures__/supervisor-dispatch-registry.json";
import { createSupervisorDispatchApi } from "./supervisor-dispatch-api";
import { validateSupervisorRequest, validateSupervisorConfirmation } from "./supervisor-dispatch-validation";

describe("supervisor request IPC adapter", () => {
  it("passes original identities and exact wrapper keys to all six endpoints", async () => {
    const invoke = vi.fn().mockResolvedValue(null), api = createSupervisorDispatchApi(invoke);
    const request = validateSupervisorRequest(broker.prepareRequest);
    const confirmation = validateSupervisorConfirmation(registry.confirmationInput);
    const selection = { selection: request.selection, expectedTeamRevision: request.expectedTeamRevision, cursor: null, limit: 16 };
    await api.prepareSupervisorTurn(request);
    await api.getSupervisorRequests(); await api.getSupervisorTurns();
    await api.confirmSupervisorTurn(confirmation);
    await api.stopSupervisorRequest(request.commandId);
    await api.getSupervisorReviewSelection(selection);
    expect(invoke.mock.calls).toEqual([
      ["prepare_supervisor_turn", { request }], ["get_supervisor_requests", undefined],
      ["get_supervisor_turns", undefined], ["confirm_supervisor_turn", { request: confirmation }],
      ["stop_supervisor_request", { commandId: request.commandId }], ["get_supervisor_review_selection", { request: selection }],
    ]);
  });
  it("browser preview rejects every operation without fake records or readiness", async () => {
    const api = createSupervisorDispatchApi(null), request = validateSupervisorRequest(broker.prepareRequest);
    const results = [api.prepareSupervisorTurn(request), api.getSupervisorRequests(), api.getSupervisorTurns(), api.confirmSupervisorTurn(validateSupervisorConfirmation(registry.confirmationInput)), api.stopSupervisorRequest(request.commandId), api.getSupervisorReviewSelection({ selection: request.selection, expectedTeamRevision: request.expectedTeamRevision, cursor: null, limit: 16 })];
    await Promise.all(results.map(result => expect(result).rejects.toThrow(/native desktop/)));
  });
  it("native rejection remains visible without an adapter retry", async () => {
    const invoke = vi.fn().mockRejectedValue(new Error("unavailable"));
    await expect(createSupervisorDispatchApi(invoke).prepareSupervisorTurn(validateSupervisorRequest(broker.prepareRequest))).rejects.toThrow("unavailable");
    expect(invoke).toHaveBeenCalledTimes(1);
  });
});
