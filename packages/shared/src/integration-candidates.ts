import type { IntegrationCheckSelectionApi } from "./integration-check-selection";
export * from "./integration-check-selection";
import type { ProductionSelectionRequest } from "./index";
import type { DependencyArtifact, DependencyArtifactPin } from "./dependency-inputs";
import type { CheckProvenance, CheckSource } from "./project-checks";
import type { ApplicationReviewsApi } from "./application-reviews";
export * from "./application-reviews";

/** Immutable candidate data. These records confer no execution or apply authority. */
export interface IntegrationCandidateScope {
  selection: ProductionSelectionRequest;
  expectedProjectRevision: number;
  expectedTeamRevision: number;
  approvedPlanRevision: number;
  approvedPlanHash: string;
}
export interface IntegrationArtifactPin {
  assignmentId: string;
  assignmentGeneration: number;
  artifact: DependencyArtifactPin;
}
export interface IntegrationCandidateRequest extends IntegrationCandidateScope {
  commandId: string;
  artifacts: [IntegrationArtifactPin, IntegrationArtifactPin];
}
export interface IntegrationCandidateAssignment {
  assignmentId: string;
  assignmentGeneration: number;
  title: string;
  jobId: string | null;
  workspaceId: string | null;
}
export interface IntegrationCandidateInputs {
  projectId: string;
  projectRevision: number;
  scope: IntegrationCandidateScope | null;
  assignments: IntegrationCandidateAssignment[];
  unavailableReason: "noApprovedTwoAssignmentPlan" | null;
  executionAvailable: false;
}
export interface IntegrationCandidateArtifactsRequest {
  scope: IntegrationCandidateScope;
  assignmentId: string;
  assignmentGeneration: number;
  beforeRevision: number | null;
}
export interface IntegrationCandidateArtifacts {
  request: IntegrationCandidateArtifactsRequest;
  workspaceId: string | null;
  items: DependencyArtifact[];
  nextBeforeRevision: number | null;
  executionAvailable: false;
}
export interface IntegrationCandidateRecord {
  revision: 1;
  candidateId: string;
  request: IntegrationCandidateRequest;
  requestDigest: string;
  requestedBy: CheckProvenance;
  inputs: {
    baseline: {
      captureId: string;
      snapshotId: string;
      captureDigest: string;
      archiveDigest: string;
      recordDigest: string;
      publication: CheckSource;
    };
    artifacts: [{ jobId: string; workspaceId: string; recordDigest: string; publication: CheckSource },
      { jobId: string; workspaceId: string; recordDigest: string; publication: CheckSource }];
    teamBaselineDigest: string;
  };
  mergeDigest: string;
  frozenRecord: { hash: string; size: number };
  outcome: "clean" | "conflicts";
  candidate: { contentDigest: string; workingTreeDigest: string; fileCount: number; rawBytes: number } | null;
  conflictCount: number;
  executionAvailable: false;
}
export interface IntegrationCandidateReceipt {
  record: IntegrationCandidateRecord;
  source: CheckSource;
  duplicate: boolean;
}
export interface IntegrationCandidatePage {
  items: IntegrationCandidateReceipt[];
  indexRevision: number;
  nextAfter: number | null;
}
export interface IntegrationCandidateCreation {
  request: IntegrationCandidateRequest;
  revision: number;
  phase: "preparing" | "persistencePending" | "saved" | "stopped" | "failed";
  inFlight: boolean;
  ownerRetained: boolean;
  stopRequested: boolean;
  receipt: IntegrationCandidateReceipt | null;
  error: string | null;
  executionAvailable: false;
}
export interface IntegrationCandidateLookup {
  request: IntegrationCandidateRequest;
  attempt: "inFlight" | "terminal" | "unseen";
  receipt: IntegrationCandidateReceipt | null;
  creation: IntegrationCandidateCreation | null;
}
export interface IntegrationFileFingerprint {
  gitObjectId: string;
  contentHash: string;
  bytes: number;
  executable: boolean;
}
export type IntegrationConflictReason = "content" | "executableMode" | "deleteModify" | "directoryFile";
export interface IntegrationInspectionEntry {
  entryId: string;
  path: string;
  change: "added" | "modified" | "deleted" | "modeOnly" | "conflict";
  conflictReasons: IntegrationConflictReason[];
  collisionRoot: string | null;
  baseline: IntegrationFileFingerprint | null;
  left: IntegrationFileFingerprint | null;
  right: IntegrationFileFingerprint | null;
  merged: IntegrationFileFingerprint | null;
}
export interface IntegrationInspectionIdentity {
  projectId: string;
  candidateId: string;
  mergeDigest: string;
  inspectionDigest: string;
}
export interface IntegrationInspectionSummary {
  version: 1;
  receipt: IntegrationCandidateReceipt;
  inspectionDigest: string;
  totalPaths: number;
  retainedFileBytes: number;
  limits: { pageSize: 64; maxTextBytes: 65536; maxRetainedFileBytes: 1073741824 };
  historyOnly: true;
  executionAvailable: false;
}
export interface IntegrationInspectionPage extends IntegrationInspectionIdentity {
  after: number;
  totalPaths: number;
  entries: IntegrationInspectionEntry[];
  nextAfter: number | null;
}
export interface IntegrationInspectionSide {
  kind: "absent" | "text" | "binary" | "tooLarge";
  fingerprint: IntegrationFileFingerprint | null;
  text: string | null;
}
export interface IntegrationInspectionFile extends IntegrationInspectionIdentity {
  entry: IntegrationInspectionEntry;
  sides: { baseline: IntegrationInspectionSide; left: IntegrationInspectionSide; right: IntegrationInspectionSide; merged: IntegrationInspectionSide };
}
/** Frozen, read-only observation of the candidate's original destination. */
export interface IntegrationDestinationRequest {
  projectId: string;
  candidateId: string;
  expectedRevision: 1;
  expectedMergeDigest: string;
}
export interface IntegrationDestinationIdentity {
  projectId: string;
  candidateId: string;
  mergeDigest: string;
  observationDigest: string;
}
export type IntegrationDestinationIssue =
  | "workingDiffersFromBaseline" | "changedSinceCapture" | "unselectedDirtyAtCapture"
  | "pathCollision" | "ancestorObstruction" | "indexConflict" | "indexDiffersFromBaseline";
export type IntegrationDestinationBlocker =
  | "currentInputsUnavailable" | "headChanged" | "indexConflicts"
  | "affectedPathsNeedReview" | "completeChecksUnavailable";
export interface IntegrationDestinationIndexEntry {
  stage: 0 | 1 | 2 | 3;
  gitObjectId: string;
  executable: boolean;
  assumeValid: boolean;
}
export interface IntegrationDestinationEntry {
  path: string;
  change: "added" | "modified" | "deleted" | "modeOnly";
  baseline: IntegrationFileFingerprint | null;
  candidate: IntegrationFileFingerprint | null;
  destinationKind: "absent" | "regular" | "directory" | "unsupported" | "blocked";
  destination: IntegrationFileFingerprint | null;
  obstructionPath: string | null;
  capturedWorkingObserved: boolean;
  capturedWorkingFingerprint: string | null;
  changedSinceCapture: boolean | null;
  index: IntegrationDestinationIndexEntry[];
  issues: IntegrationDestinationIssue[];
}
export interface IntegrationDestinationSummary {
  version: 1;
  request: IntegrationDestinationRequest;
  candidateSource: CheckSource;
  observationDigest: string;
  candidateContentDigest: string;
  totalPaths: number;
  issuePaths: number;
  sourceHead: string | null;
  observedHead: string | null;
  headChanged: boolean;
  indexHash: string | null;
  indexEntryCount: number;
  indexConflictPathCount: number;
  indexComparedToCapture: false;
  coverage: "affectedPathsAndIndex";
  limits: {
    pageSize: 64; maxPaths: 50000; maxFileBytes: 33554432;
    maxTotalBytes: 268435456; maxIndexBytes: 16777216; maxPathBytes: 16777216;
  };
  currentInputsAtObservation: boolean;
  blockers: IntegrationDestinationBlocker[];
  previewOnly: true;
  atomic: false;
  executionAvailable: false;
  applicationAvailable: false;
}
export interface IntegrationDestinationPage extends IntegrationDestinationIdentity {
  after: number;
  totalPaths: number;
  entries: IntegrationDestinationEntry[];
  nextAfter: number | null;
}
export interface IntegrationDestinationStop {
  request: IntegrationDestinationRequest;
  stopRequested: true;
}
export interface IntegrationCandidatesApi extends ApplicationReviewsApi, IntegrationCheckSelectionApi {
  observeIntegrationDestination(request: IntegrationDestinationRequest): Promise<IntegrationDestinationSummary>;
  getIntegrationDestinationSummary(request: IntegrationDestinationRequest): Promise<IntegrationDestinationSummary>;
  getIntegrationDestinationPage(request: IntegrationDestinationIdentity & { after: number; limit: number }): Promise<IntegrationDestinationPage>;
  stopIntegrationDestination(request: IntegrationDestinationRequest): Promise<IntegrationDestinationStop>;
  getIntegrationCandidateInputs(request: { expectedProjectId: string }): Promise<IntegrationCandidateInputs>;
  getIntegrationCandidateArtifacts(request: IntegrationCandidateArtifactsRequest): Promise<IntegrationCandidateArtifacts>;
  createIntegrationCandidate(request: IntegrationCandidateRequest): Promise<IntegrationCandidateCreation>;
  getIntegrationCandidateReceipt(request: IntegrationCandidateRequest): Promise<IntegrationCandidateLookup>;
  retryIntegrationCandidate(request: IntegrationCandidateRequest): Promise<IntegrationCandidateCreation>;
  stopIntegrationCandidate(request: IntegrationCandidateRequest): Promise<IntegrationCandidateCreation>;
  getIntegrationCandidateHistory(request: { projectId: string; expectedIndexRevision: number | null; after: number; limit: number }): Promise<IntegrationCandidatePage>;
  inspectIntegrationCandidate(request: { projectId: string; candidateId: string; expectedRevision: 1; expectedMergeDigest: string }): Promise<IntegrationInspectionSummary>;
  getIntegrationInspectionPage(request: IntegrationInspectionIdentity & { after: number; limit: number }): Promise<IntegrationInspectionPage>;
  getIntegrationInspectionFile(request: IntegrationInspectionIdentity & { entryId: string }): Promise<IntegrationInspectionFile>;
}
