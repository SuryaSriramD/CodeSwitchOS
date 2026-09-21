import type { CheckProvenance, CheckSource } from "./project-checks";
import type { PrepareAssignmentWorkspaceRequest, ProductionSelectionRequest, WorkspaceExecutorView } from "./index";

/** Saved exact input facts. None of these values constructs a native owner. */
export interface DependencyScope {
  selection: ProductionSelectionRequest;
  expectedProjectRevision: number;
  expectedTeamRevision: number;
  approvedPlanRevision: number;
  approvedPlanHash: string;
  producerAssignmentId: string;
  producerAssignmentGeneration: number;
  consumerAssignmentId: string;
  consumerAssignmentGeneration: number;
}
export interface DependencyArtifactPin {
  artifactId: string;
  revision: number;
  snapshotId: string;
  captureDigest: string;
  archiveDigest: string;
  workingTreeDigest: string;
}
export interface DependencySelectionPin {
  edgeId: string;
  revision: number;
  commandId: string;
  artifact: DependencyArtifactPin;
}
export type DependencyInvalidationReason = "contractChanged" | "sourceWithdrawn" | "incorrectInput";
export type DependencyOperation =
  | {
    kind: "select";
    artifact: DependencyArtifactPin
  }
  | {
    kind: "withdraw";
    expected: DependencySelectionPin
  }
  | {
    kind: "invalidate";
    expected: DependencySelectionPin;
    reason: DependencyInvalidationReason
  };
export interface DependencyCommand {
  commandId: string;
  scope: DependencyScope;
  expectedRevision: number;
  operation: DependencyOperation;
}
export interface DependencyArtifactSource {
  publication: CheckSource;
  jobId: string;
  workspaceId: string;
  baseline: {
    captureId: string;
    revision: number;
    snapshotId: string;
    captureDigest: string;
    source: CheckSource;
  };
}
export interface DependencyReceipt {
  record: {
    revision: number;
    edgeId: string;
    command: DependencyCommand;
    selection: DependencySelectionPin;
    artifactSource: DependencyArtifactSource;
    provenance: CheckProvenance;
    state: "selected" | "withdrawn" | "invalidated";
    executionAvailable: false;
  };
  source: CheckSource;
  duplicate: boolean;
}
export interface DependencyStatus {
  receipt: DependencyReceipt | null;
  selectedInputCurrent: boolean;
  consumptionRequired: true;
  executionAvailable: false;
}
export interface DependencyArtifact {
  pin: DependencyArtifactPin;
  jobId: string;
  workspaceId: string;
  fileCount: number;
  rawBytes: number;
  lifecycleSettled: boolean;
}
export interface DependencyArtifactsRequest {
  scope: DependencyScope;
  beforeRevision: number | null;
}
export interface DependencyArtifactsView {
  scope: DependencyScope;
  workspaceId: string | null;
  items: DependencyArtifact[];
  nextBeforeRevision: number | null;
  executionAvailable: false;
}
export interface DependencyConsumption {
  jobId: string;
  workspaceId: string;
  revision: number;
  phase: "intent" | "sourceAuthenticated" | "preparationEntering" | "preparedEvidence" | "prepared";
  originalCaptureId: string;
  originalSnapshotId: string;
  actualSnapshotId: string | null;
  actualCaptureDigest: string | null;
  historyOnly: boolean;
  source: CheckSource | null;
  executionAvailable: false;
}
export interface DependencyEdgeView {
  scope: DependencyScope;
  producerTitle: string;
  consumerTitle: string;
  producerWorkspaceId: string | null;
  consumerJobId: string | null;
  captureSelectionRevision: number;
  status: DependencyStatus;
  consumption: DependencyConsumption | null;
}
export interface DependencyOverview {
  projectId: string;
  projectRevision: number;
  edges: DependencyEdgeView[];
  executionAvailable: false;
}
export interface PrepareDependencyRequest {
  preparation: PrepareAssignmentWorkspaceRequest;
  scope: DependencyScope;
  selected: DependencySelectionPin;
}
export interface DependencyOwnerView {
  request: PrepareDependencyRequest;
  owner: WorkspaceExecutorView;
  consumption: DependencyConsumption | null;
  acknowledgementPending: boolean;
  retryAvailable: boolean;
  terminalUncertainty: boolean;
  executionAvailable: false;
}
export interface DependencyRetryRequest {
  jobId: string;
  expectedRevision: number;
  commandId: string;
}
export interface DependencyRetryReceipt {
  request: DependencyRetryRequest;
  acknowledged: true;
}
export interface DependencyReceiptLookup {
  request: DependencyCommand;
  receipt: DependencyReceipt | null;
  attempt: "inFlight" | "terminal" | "unseen";
}
export interface DependencyInputsApi {
  getDependencyInputs(request: { expectedProjectId: string }): Promise<DependencyOverview>;
  getDependencyArtifacts(request: DependencyArtifactsRequest): Promise<DependencyArtifactsView>;
  changeDependencyInput(request: DependencyCommand): Promise<DependencyReceipt>;
  getDependencyInputReceipt(request: DependencyCommand): Promise<DependencyReceiptLookup>;
  prepareDependencyWorkspace(request: PrepareDependencyRequest): Promise<DependencyOwnerView>;
  getDependencyWorkspaceOwners(): Promise<DependencyOwnerView[]>;
  retryDependencyWorkspaceAck(request: DependencyRetryRequest): Promise<DependencyRetryReceipt>;
}
