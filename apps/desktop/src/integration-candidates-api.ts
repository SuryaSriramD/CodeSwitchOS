import { createIntegrationCheckSelectionApi } from "./integration-check-selection-api";
import type { IntegrationCandidatesApi } from "@codeswitchos/shared";
import { createApplicationReviewsApi } from "./application-reviews-api";
type Invoke = <T>(command: string, args?: Record<string, unknown>) => Promise<T>;
export function createIntegrationCandidatesApi(invoke: Invoke | null): IntegrationCandidatesApi {
  const call = <T>(command: string, request: unknown): Promise<T> => invoke
    ? invoke<T>(command, { request })
    : Promise.reject(new Error("Saved integration candidates require the native desktop app. Browser preview does not combine or save worker output."));
  return {
    ...createApplicationReviewsApi(invoke),
    ...createIntegrationCheckSelectionApi(invoke),
    observeIntegrationDestination: r => call("observe_integration_destination", r),
    getIntegrationDestinationSummary: r => call("get_integration_destination_summary", r),
    getIntegrationDestinationPage: r => call("get_integration_destination_page", r),
    stopIntegrationDestination: r => call("stop_integration_destination", r),
    getIntegrationCandidateInputs: r => call("get_integration_candidate_inputs", r),
    getIntegrationCandidateArtifacts: r => call("get_integration_candidate_artifacts", r),
    createIntegrationCandidate: r => call("create_integration_candidate", r),
    getIntegrationCandidateReceipt: r => call("get_integration_candidate_receipt", r),
    retryIntegrationCandidate: r => call("retry_integration_candidate", r),
    stopIntegrationCandidate: r => call("stop_integration_candidate", r),
    getIntegrationCandidateHistory: r => call("get_integration_candidate_history", r),
    inspectIntegrationCandidate: r => call("inspect_integration_candidate", r),
    getIntegrationInspectionPage: r => call("get_integration_inspection_page", r),
    getIntegrationInspectionFile: r => call("get_integration_inspection_file", r),
  };
}
