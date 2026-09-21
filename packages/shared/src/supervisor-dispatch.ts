import type { ProductionSelectionRequest } from "./index";
import type { InboxRecipient, InboxSourceReference } from "./team-inbox";
import type { SupervisorDecisionProgress } from "./supervisor-instructions";

export type SupervisorPurpose =
  | { type: "planning"; expectedObjectiveRevision: number; expectedDraftRevision: number; }
  | { type: "review"; triggerId: string; expectedDecisionRevision: number; };
export interface PrepareSupervisorRequest {
  commandId: string;
  selection: ProductionSelectionRequest;
  expectedTeamRevision: number;
  purpose: SupervisorPurpose;
}
/** Inert correlation ID from core; this view cannot authorize execution. */
export interface SupervisorDispatchView {
  requestId: string;
  request: PrepareSupervisorRequest;
  phase: "eligibilityBlocked" | "queued" | "preparing" | "retained" | "reconciliationRequired";
  stopRequested: boolean;
  live: boolean;
  error: string | null;
}
export interface SupervisorRequestView {
  requestId: string;
  projectId: string;
  teamId: string;
  supervisorId: string;
  runId: string;
  actionId: string;
  dispatchId: string;
  runnerInstance: string;
  runGeneration: number;
  profileId: string;
  purpose: SupervisorPurpose;
  contextHash: string;
  executionAvailable: false;
}
export interface SupervisorConfirmationInput {
  requestId: string;
  commandId: string;
  reviewDigest: string;
  acknowledgeChargeExposure: boolean;
}
export interface SupervisorTurnView {
  request: SupervisorRequestView;
  phase: "waitingConfirmation" | "confirming" | "running" | "resultPending" | "reconciliationRequired";
  reviewDigest: string;
  frameDigest: string;
  inputPreview: string;
  inputBytes: number;
  inputRedacted: boolean;
  chargeExposure: "subscriptionOnly" | "unknown" | "metered";
  expiresAtMs: number;
  live: boolean;
  stopRequested: boolean;
  confirmAvailable: boolean;
  confirmation: SupervisorConfirmationInput | null;
  confirmationAcknowledged: boolean;
  error: string | null;
  persistencePending: boolean;
  quiescenceVerified: false;
}
export interface SupervisorReviewCursor {
  coreInstance: string;
  coreGeneration: number;
  selectionRevision: number;
  teamRevision: number;
  triggerRevision: number;
  decisionRevision: number;
  registeredThrough: number;
  after: number;
}
export interface SupervisorReviewSelectionRequest {
  selection: ProductionSelectionRequest;
  expectedTeamRevision: number;
  cursor: SupervisorReviewCursor | null;
  limit: number;
}
export interface SupervisorReviewSelectionEntry {
  triggerId: string;
  ordinal: number;
  sourceTeamRevision: number;
  sourceCoreInstance: string;
  sourceCoreGeneration: number;
  recordedAt: string;
  evidence: {
    sequence: number;
    updateId: string;
    source: InboxSourceReference;
    reason: "workerInputRequestedObserved" | "runtimeBlockerObserved" | "approvalBlockedObserved" | "turnCompletionReported" | "processEndedObserved" | "requiredInputSelectedObserved" | "selectedProducerSupersededObserved" | "dependencySelectionReaffirmedObserved" | "requiredInputWithdrawnObserved" | "requiredInputInvalidatedObserved" | "checkCommandExitZeroObserved" | "checkCommandFailedObserved" | "checkCommandInterruptedObserved" | "checkCommandUnknownObserved";
  }[];
  unresolvedSequences: number[];
  latestAttempt: { attempt: number; admissionCommandId: string; dispatchId: string; } | null;
}
export interface SupervisorReviewSelectionPage {
  request: SupervisorReviewSelectionRequest;
  recipient: InboxRecipient;
  triggerProgress: { revision: number; scannedThrough: number; observedQueueBound: number; triggerCount: number; hasMore: boolean; };
  decisionProgress: SupervisorDecisionProgress;
  entries: SupervisorReviewSelectionEntry[];
  nextCursor: SupervisorReviewCursor | null;
  coverage: string;
  readOnly: true;
  executionAvailable: false;
}
export interface SupervisorDispatchApi {
  prepareSupervisorTurn(request: PrepareSupervisorRequest): Promise<SupervisorDispatchView>;
  getSupervisorRequests(): Promise<SupervisorDispatchView[]>;
  getSupervisorTurns(): Promise<SupervisorTurnView[]>;
  confirmSupervisorTurn(request: SupervisorConfirmationInput): Promise<SupervisorTurnView>;
  stopSupervisorRequest(commandId: string): Promise<SupervisorDispatchView>;
  getSupervisorReviewSelection(request: SupervisorReviewSelectionRequest): Promise<SupervisorReviewSelectionPage>;
}
