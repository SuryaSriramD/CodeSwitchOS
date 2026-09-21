import type { ProductionSelectionRequest } from "./index";
import type { CheckDefinition, CheckProvenance, CheckSource, ProjectCheckCatalogView } from "./project-checks";
import type { IntegrationCandidateRequest, IntegrationCandidateReceipt, IntegrationCandidateScope } from "./integration-candidates";
/** Exact ordered User choice. No runtime, result, writer or Apply authority. */
export interface ApprovedIntegrationCheckPin { checkId: string; catalogRevision: number; definitionRevision: number; definitionHash: string; authorizationGeneration: number; }
export interface SelectIntegrationChecks {
  commandId: string; selection: ProductionSelectionRequest; expectedProjectRevision: number; expectedTeamRevision: number;
  candidateId: string; expectedCandidateRevision: 1; expectedMergeDigest: string; expectedSelectionRevision: number; checks: ApprovedIntegrationCheckPin[];
}
export interface RequiredIntegrationCheckDefinition { definition: CheckDefinition; proposedBy: CheckProvenance; proposalSource: CheckSource; approvedBy: CheckProvenance; approvalSource: CheckSource; }
export interface IntegrationCheckSelectionRecord { revision: number; request: SelectIntegrationChecks; requestedBy: CheckProvenance; candidateSource: CheckSource; candidateDigest: string; definitions: RequiredIntegrationCheckDefinition[]; executionAvailable: false; }
export interface IntegrationCheckSelectionBinding { projectId: string; candidateId: string; commandId: string; revision: number; digest: string; source: CheckSource; }
export interface IntegrationCheckSelectionReceipt { record: IntegrationCheckSelectionRecord; binding: IntegrationCheckSelectionBinding; duplicate: boolean; }
export interface IntegrationCheckSelectionContextRequest { readId: string; candidateRequest: IntegrationCandidateRequest; candidateId: string; expectedCandidateRevision: 1; expectedMergeDigest: string; expectedProjectRevision: number; }
export interface IntegrationCheckSelectionInspectRequest { readId: string; binding: IntegrationCheckSelectionBinding; }
export type IntegrationCheckSelectionReadRequest = { kind: "context"; request: IntegrationCheckSelectionContextRequest } | { kind: "eligibility"; request: IntegrationCheckSelectionInspectRequest };
export interface IntegrationCheckSelectionContext { candidate: IntegrationCandidateReceipt; scope: IntegrationCandidateScope | null; catalog: ProjectCheckCatalogView; current: IntegrationCheckSelectionReceipt | null; nonAtomic: true; executionAvailable: false; }
export interface IntegrationCheckSelectionReadView { request: IntegrationCheckSelectionReadRequest; revision: number; phase: "running" | "complete" | "unavailable" | "retired"; inFlight: boolean; result: { kind: "context"; context: IntegrationCheckSelectionContext } | { kind: "eligibility"; receipt: IntegrationCheckSelectionReceipt } | null; executionAvailable: false; }
export interface IntegrationCheckSelectionOperation { request: SelectIntegrationChecks; revision: number; phase: "saving" | "saved" | "unconfirmed"; inFlight: boolean; receipt: IntegrationCheckSelectionReceipt | null; retryAvailable: boolean; executionAvailable: false; }
export interface IntegrationCheckSelectionLookup { request: SelectIntegrationChecks; attempt: "inFlight" | "terminal" | "unseen"; operation: Pick<IntegrationCheckSelectionOperation, "revision" | "phase" | "inFlight" | "retryAvailable"> | null; receipt: IntegrationCheckSelectionReceipt | null; executionAvailable: false; }
export interface IntegrationCheckSelectionApi {
  readIntegrationCheckSelectionContext(request: IntegrationCheckSelectionContextRequest): Promise<IntegrationCheckSelectionReadView>;
  selectRequiredIntegrationChecks(request: SelectIntegrationChecks): Promise<IntegrationCheckSelectionOperation>;
  getIntegrationCheckSelectionLookup(request: SelectIntegrationChecks): Promise<IntegrationCheckSelectionLookup>;
  inspectIntegrationCheckSelection(request: IntegrationCheckSelectionInspectRequest): Promise<IntegrationCheckSelectionReadView>;
  getIntegrationCheckSelectionReadStatus(request: IntegrationCheckSelectionReadRequest): Promise<IntegrationCheckSelectionReadView | null>;
}
