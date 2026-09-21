import type { CheckSource } from "./project-checks";
import type { IntegrationFileFingerprint } from "./integration-candidates";
import type {
  ApplicationReviewRequest, ApplicationReviewReceipt, ReviewReadRequest,
  ReviewInspection, ReviewClassificationSummary, ReviewClassificationPage,
  ReviewAccessibleXattrs, ReviewFileObservation,
} from "./application-reviews";

/** Authenticated historical data; never a writer, consent, or execution token. */
export interface ApplicationRunHistory {
  request: ApplicationReviewRequest;
  manifestDigest: string;
  operationId: string;
  revision: number;
  claimCount: number;
  observationCount: number;
  source: CheckSource;
  outcome: "primitiveComplete" | "reconciliationRequired" | "stopped" | null;
  writerReconciliationRequired: boolean;
  stopRequested: boolean;
  canResume: false;
  productionAuthorized: false;
}
export interface ApplicationRunHistorySummary {
  receipt: ApplicationReviewReceipt;
  history: ApplicationRunHistory | null;
  historyReadId: string;
  completedAtUnixMs: number;
  nonAtomic: true;
}
export interface ApplicationRunPinnedRequest extends ReviewReadRequest {
  historyReadId: string;
}
export interface ApplicationRunStepsRequest extends ApplicationRunPinnedRequest {
  after: number;
}
export interface ApplicationRunStepsSummary {
  historyReadId: string;
  headRevision: number;
  after: number;
  claimedSteps: number;
  entryCount: number;
  nextAfter: number | null;
  completedAtUnixMs: number;
  canResume: false;
}
/** Exact u64 identifiers are decimal strings before crossing native IPC. */
export interface ApplicationRunIdentity { device: string; inode: string; }
export interface ApplicationRunDirectoryObservation {
  identity: ApplicationRunIdentity;
  mode: number;
  uid: number;
  gid: number;
  callerAccessibleXattrs: ReviewAccessibleXattrs;
}
export interface ApplicationRunClaim {
  operationId: string;
  manifestDigest: string;
  sequence: number;
  changeIndex: number;
  kind: "createParent" | "stageFile" | "add" | "exchange" | "displace";
  path: string;
  retainedName: string | null;
  parent: ApplicationRunIdentity;
  original: ReviewFileObservation | null;
  staged: ReviewFileObservation | null;
  after: IntegrationFileFingerprint | null;
  installedMode: number | null;
}
export interface ApplicationRunObservation {
  claim: ApplicationRunClaim;
  entered: boolean;
  namespaceReturnedSuccess: boolean | null;
  completed: boolean;
  callbackReturnedSuccess: boolean;
  duplicateTokenAttempt: boolean;
  openedDirectory: ApplicationRunIdentity | null;
  openedDirectoryMetadata: ApplicationRunDirectoryObservation | null;
  directoryCreationIdentityProven: false;
  targetSampled: boolean;
  retainedSampled: boolean;
  target: ReviewFileObservation | null;
  retained: ReviewFileObservation | null;
  failure: string | null;
}
export interface ApplicationRunStep {
  sequence: number;
  claim: ApplicationRunClaim | null;
  observation: ApplicationRunObservation | null;
  observationPending: boolean;
  issues: ("unverifiableClaim" | "unverifiableObservation")[];
}
export interface ApplicationRunStepPage extends ApplicationRunStepsRequest {
  headRevision: number;
  claimedSteps: number;
  entries: ApplicationRunStep[];
  nextAfter: number | null;
  canResume: false;
  applicationAvailable: false;
}
export interface ApplicationRunClassificationSummary extends ReviewClassificationSummary {
  historyReadId: string;
}
export interface ApplicationRunClassificationPageRequest extends ApplicationRunPinnedRequest {
  manifestDigest: string;
  after: number;
}
export interface ApplicationRunClassificationPage extends ReviewClassificationPage {
  historyReadId: string;
}
export type ApplicationRunReadResult =
  | { kind: "runHistory"; summary: ApplicationRunHistorySummary; }
  | { kind: "runSteps"; summary: ApplicationRunStepsSummary; }
  | { kind: "runInspect"; historyReadId: string; inspection: ReviewInspection; }
  | { kind: "runClassify"; summary: ApplicationRunClassificationSummary; };
export interface ApplicationRunReadView extends ReviewReadRequest {
  kind: ApplicationRunReadResult["kind"];
  revision: number;
  phase: "running" | "complete" | "stopped" | "failed";
  inFlight: boolean;
  stopRequested: boolean;
  result: ApplicationRunReadResult | null;
  errorCode: "unavailable" | null;
  applicationAvailable: false;
}
export interface ApplicationRunsApi {
  readApplicationRunHistory(request: ReviewReadRequest): Promise<ApplicationRunReadView>;
  readApplicationRunSteps(request: ApplicationRunStepsRequest): Promise<ApplicationRunReadView>;
  inspectApplicationRun(request: ApplicationRunPinnedRequest): Promise<ApplicationRunReadView>;
  classifyApplicationRun(request: ApplicationRunPinnedRequest): Promise<ApplicationRunReadView>;
  getApplicationRunStepPage(request: ApplicationRunStepsRequest): Promise<ApplicationRunStepPage>;
  getApplicationRunClassificationPage(request: ApplicationRunClassificationPageRequest): Promise<ApplicationRunClassificationPage>;
}
