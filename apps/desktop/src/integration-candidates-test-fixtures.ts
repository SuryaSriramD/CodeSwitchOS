import destinationCandidateJson from "./__fixtures__/integration-destination-candidate.json";
import destinationCleanJson from "./__fixtures__/integration-destination-clean.json";
import destinationDirtyJson from "./__fixtures__/integration-destination-dirty.json";
import destinationStoppedPlanJson from "./__fixtures__/integration-destination-stopped-plan.json";
import destinationPagesJson from "./__fixtures__/integration-destination-pages.json";
import type { IntegrationDestinationSummary, IntegrationDestinationPage } from "@codeswitchos/shared";
import cleanJson from "./__fixtures__/integration-inspection-clean.json";
import conflictJson from "./__fixtures__/integration-inspection-conflict.json";
import limitsJson from "./__fixtures__/integration-inspection-limits.json";
import pagesJson from "./__fixtures__/integration-inspection-pages.json";
import type {
  IntegrationCandidateRequest, IntegrationCandidateReceipt, IntegrationCandidateInputs,
  IntegrationCandidateArtifactsRequest, IntegrationCandidateArtifacts, IntegrationCandidateCreation,
  IntegrationInspectionSummary, IntegrationInspectionPage, IntegrationInspectionFile,
} from "@codeswitchos/shared";
import { dependencyKey } from "./dependency-inputs-validation";
import { historySha256 } from "./project-history-validation";
export const clean = cleanJson as unknown as { summary: IntegrationInspectionSummary; page: IntegrationInspectionPage; textFile: IntegrationInspectionFile; binaryFile: IntegrationInspectionFile };
export const conflict = conflictJson as unknown as { summary: IntegrationInspectionSummary; page: IntegrationInspectionPage; conflictFile: IntegrationInspectionFile; independentFile: IntegrationInspectionFile };
export const limits = limitsJson as unknown as { summary: IntegrationInspectionSummary; page: IntegrationInspectionPage; controlFile: IntegrationInspectionFile; largeFile: IntegrationInspectionFile; limitFile: IntegrationInspectionFile };
export const pages = pagesJson as unknown as { summary: IntegrationInspectionSummary; first: IntegrationInspectionPage; last: IntegrationInspectionPage };
export const request = clean.summary.receipt.record.request;
export const project = request.selection.expectedProjectId;
export const id = (n: number): string => `10000000-0000-4000-8000-${n.toString().padStart(12, "0")}`;
export function inputs(): IntegrationCandidateInputs {
  const { commandId: _, artifacts: pins, ...scope } = structuredClone(request);
  return {
    projectId: project, projectRevision: scope.expectedProjectRevision, scope,
    assignments: pins.map((p, i) => ({ assignmentId: p.assignmentId, assignmentGeneration: p.assignmentGeneration,
      title: i === 0 ? "API\nBuild\tcafé 雪" : "Build client", jobId: clean.summary.receipt.record.inputs.artifacts[i].jobId, workspaceId: clean.summary.receipt.record.inputs.artifacts[i].workspaceId })),
    unavailableReason: null, executionAvailable: false,
  };
}
/** Synthetic adapter wrappers around unchanged real-core receipt/inspection data. */
export function artifacts(r: IntegrationCandidateArtifactsRequest): IntegrationCandidateArtifacts {
  const index = request.artifacts.findIndex(p => p.assignmentId === r.assignmentId);
  const source = clean.summary.receipt.record.inputs.artifacts[index];
  const original = request.artifacts[index].artifact;
  const older = { pin: original, jobId: source.jobId, workspaceId: source.workspaceId, fileCount: 2, rawBytes: 42, lifecycleSettled: true };
  const newer = { ...older, pin: { ...original, artifactId: id(60 + index), revision: 2 } };
  return { request: r, workspaceId: source.workspaceId, items: r.beforeRevision === 2 ? [older] : [newer, older], nextBeforeRevision: null, executionAvailable: false };
}
export function creation(r = request, patch: Partial<IntegrationCandidateCreation> = {}): IntegrationCandidateCreation {
  return { request: r, revision: 1, phase: "preparing", inFlight: true, ownerRetained: true, stopRequested: false, receipt: null, error: null, executionAvailable: false, ...patch };
}
export async function receipt(r: IntegrationCandidateRequest = request): Promise<IntegrationCandidateReceipt> {
  const result = structuredClone(clean.summary.receipt);
  result.record.request = r;
  result.record.candidateId = r.commandId;
  result.record.requestDigest = await historySha256(dependencyKey(r));
  result.source.commandId = `integration-candidate:${r.selection.expectedProjectId}:${r.commandId}`;
  return result;
}

/** Unchanged actual encrypted-service wire output. No simulated observations. */
export interface DestinationWire {
  receipt: IntegrationCandidateReceipt;
  summary: IntegrationDestinationSummary;
  pages: IntegrationDestinationPage[];
}
export const destinationWires = {
  candidate: destinationCandidateJson,
  clean: destinationCleanJson,
  dirty: destinationDirtyJson,
  stoppedPlan: destinationStoppedPlanJson,
  pages: destinationPagesJson,
} as unknown as Record<"candidate" | "clean" | "dirty" | "stoppedPlan" | "pages", DestinationWire>;
