import { describe, expect, it, vi } from "vitest";
import { createIntegrationCandidatesApi } from "./integration-candidates-api";
import { inputs, project, request } from "./integration-candidates-test-fixtures";

describe("candidate IPC adapter", () => {
  it("maps explicit requests unchanged and never creates an implicit command", async () => {
    const invoke = vi.fn().mockResolvedValue(null), api = createIntegrationCandidatesApi(invoke);
    const input = { expectedProjectId: project };
    await api.getIntegrationCandidateInputs(input);
    await api.createIntegrationCandidate(request);
    await api.getIntegrationCandidateReceipt(request);
    await api.retryIntegrationCandidate(request);
    await api.stopIntegrationCandidate(request);
    expect(invoke.mock.calls).toEqual([
      ["get_integration_candidate_inputs", { request: input }],
      ["create_integration_candidate", { request }],
      ["get_integration_candidate_receipt", { request }],
      ["retry_integration_candidate", { request }],
      ["stop_integration_candidate", { request }],
    ]);
  });
  it("keeps read requests separate from creation and provider effects", async () => {
    const invoke = vi.fn().mockResolvedValue(null), api = createIntegrationCandidatesApi(invoke), i = inputs();
    const a = { scope: i.scope!, assignmentId: i.assignments[0].assignmentId, assignmentGeneration: 1, beforeRevision: null };
    await api.getIntegrationCandidateArtifacts(a);
    const h = { projectId: project, expectedIndexRevision: null, after: 0, limit: 16 };
    await api.getIntegrationCandidateHistory(h);
    expect(invoke.mock.calls).toEqual([["get_integration_candidate_artifacts", { request: a }], ["get_integration_candidate_history", { request: h }]]);
  });
  it("keeps destination observation, frozen recovery, paging and Stop explicit", async () => {
    const invoke = vi.fn().mockResolvedValue(null), api = createIntegrationCandidatesApi(invoke);
    const request = { projectId: project, candidateId: "10000000-0000-4000-8000-000000000091", expectedRevision: 1 as const, expectedMergeDigest: "a".repeat(64) };
    const page = { projectId: project, candidateId: request.candidateId, mergeDigest: request.expectedMergeDigest, observationDigest: "b".repeat(64), after: 64, limit: 64 };
    await api.observeIntegrationDestination(request);
    await api.getIntegrationDestinationSummary(request);
    await api.getIntegrationDestinationPage(page);
    await api.stopIntegrationDestination(request);
    expect(invoke.mock.calls).toEqual([
      ["observe_integration_destination", { request }],
      ["get_integration_destination_summary", { request }],
      ["get_integration_destination_page", { request: page }],
      ["stop_integration_destination", { request }],
    ]);
  });
  it("includes explicit required-check routes without issuing calls at factory creation", () => {
    const invoke = vi.fn().mockResolvedValue(null), api = createIntegrationCandidatesApi(invoke);
    expect(typeof api.readIntegrationCheckSelectionContext).toBe("function");
    expect(typeof api.selectRequiredIntegrationChecks).toBe("function");
    expect(typeof api.getIntegrationCheckSelectionLookup).toBe("function");
    expect(typeof api.inspectIntegrationCheckSelection).toBe("function");
    expect(typeof api.getIntegrationCheckSelectionReadStatus).toBe("function");
    expect(invoke).not.toHaveBeenCalled();
  });
  it("browser preview rejects without inventing candidate history", async () => {
    const api = createIntegrationCandidatesApi(null);
    await expect(api.getIntegrationCandidateInputs({ expectedProjectId: project })).rejects.toThrow(/native/);
    await expect(api.createIntegrationCandidate(request)).rejects.toThrow(/native/);
    const destination = { projectId: project, candidateId: request.commandId, expectedRevision: 1 as const, expectedMergeDigest: "a".repeat(64) };
    await expect(api.observeIntegrationDestination(destination)).rejects.toThrow(/native/);
    await expect(api.getIntegrationDestinationSummary(destination)).rejects.toThrow(/native/);
    await expect(api.stopIntegrationDestination(destination)).rejects.toThrow(/native/);
  });
});
