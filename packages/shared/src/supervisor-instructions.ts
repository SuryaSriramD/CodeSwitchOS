import type { ProductionSelectionRequest } from "./index";
import type { InboxRecipient, InboxSourceReference } from "./team-inbox";

/** Read position and expected selection only; this never authorizes work. */
export interface SupervisorInstructionsRequest {
  selection: ProductionSelectionRequest;
  expectedTeamRevision: number;
  targetAssignmentId: string | null;
  after: string | null;
  limit: number;
}
export interface SupervisorInstructionsBinding {
  selectionRevision: number;
  teamRevision: number;
  supervisor: InboxRecipient;
  workers: InboxRecipient[];
}
export interface SupervisorDecisionProgress {
  revision: number;
  decidedThrough: number;
  observedQueueBound: number;
  hasMore: boolean;
}
export interface SupervisorDecisionSource {
  runId: string;
  actionId: string;
  runGeneration: number;
  contextReceiptCommandId: string;
  admissionCommandId: string;
  resultCommandId: string;
}
export interface SupervisorDecisionSummary {
  decisionId: string;
  commandId: string;
  source: SupervisorDecisionSource;
  kind: "noChange" | "proposeInstructions";
  note: string;
  evidence: { sequence: number; updateId: string; source: InboxSourceReference }[];
  proposedInstructionIds: string[];
  recordedAt: string;
}
export interface SupervisorInstructionRecord {
  instructionId: string;
  decisionId: string;
  sequence: number;
  target: InboxRecipient;
  approvedScope: string[];
  guidance: string;
  state: "proposedPendingAdmission";
  deliveryStatus: "notQueued";
  executionAvailable: false;
}
export interface SupervisorInstructionItem {
  record: SupervisorInstructionRecord;
  source: SupervisorDecisionSource;
  decisionRecordedAt: string;
}
export interface SupervisorInstructionsPage {
  request: SupervisorInstructionsRequest;
  binding: SupervisorInstructionsBinding;
  capturedAt: string;
  progress: SupervisorDecisionProgress;
  decisions: SupervisorDecisionSummary[];
  instructions: SupervisorInstructionItem[];
  proposedThrough: number | null;
  scannedRecords: number;
  nextCursor: string | null;
  readOnly: true;
  executionAvailable: false;
}
