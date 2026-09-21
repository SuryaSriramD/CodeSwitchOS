import type { CheckSource } from "./project-checks";
import type { IntegrationFileFingerprint } from "./integration-candidates";
import type { ApplicationRunsApi, ApplicationRunReadView } from "./application-runs";
export * from "./application-runs";

/** Exact original command; no destination path, consent, or effect payload. */
export interface ApplicationReviewRequest {
  commandId: string;
  projectId: string;
  candidateId: string;
  expectedRevision: 1;
  expectedMergeDigest: string;
}
export interface ApplicationReviewReceipt {
  request: ApplicationReviewRequest;
  revision: 1 | 2 | 3;
  phase: "intent" | "planned" | "ready";
  manifestDigest: string | null;
  changeCount: number | null;
  beforeImageBytes: number | null;
  beforeXattrBytes: number | null;
  source: CheckSource;
  duplicate: boolean;
  applicationAvailable: false;
}
export interface ReviewOperationView {
  request: ApplicationReviewRequest;
  revision: number;
  phase: "preparing" | "saving" | "persistencePending" | "ready" | "historyOnly" | "stopped" | "failed";
  inFlight: boolean;
  ownerRetained: boolean;
  stopRequested: boolean;
  retryAvailable: boolean;
  receipt: ApplicationReviewReceipt | null;
  errorCode: "unavailable" | "persistenceUncertain" | null;
  applicationAvailable: false;
}
export interface ReviewLookup {
  request: ApplicationReviewRequest;
  attempt: "inFlight" | "terminal" | "unseen";
  operation: ReviewOperationView | null;
  receipt: ApplicationReviewReceipt | null;
}
export interface ReviewReadRequest {
  request: ApplicationReviewRequest;
  readId: string;
}
export interface ReviewInspection {
  receipt: ApplicationReviewReceipt;
  blobs: { reference: { hash: string; size: number; }; status: "verified" | "missing"; }[];
  plannedStreamsAuthenticated: boolean;
  ownerAvailable: false;
}
export interface ReviewOpenSummary {
  receipt: ApplicationReviewReceipt;
  currentInputsAvailable: boolean;
  ownerAvailable: false;
  applicationAvailable: false;
}
export type ReviewClassificationKind = "before" | "staged" | "after" | "displaced" | "diverged" | "unknown";
export interface ReviewClassificationSummary extends ReviewReadRequest {
  manifestDigest: string;
  completedAtUnixMs: number;
  totalEntries: number;
  counts: Record<ReviewClassificationKind, number>;
  gitUnchanged: boolean;
  canResume: false;
  provesEffectExecution: false;
  applicationAvailable: false;
}
export type ReviewReadResult =
  | { kind: "inspect"; inspection: ReviewInspection; }
  | { kind: "open"; summary: ReviewOpenSummary; }
  | { kind: "classify"; summary: ReviewClassificationSummary; };
export interface ReviewReadView extends ReviewReadRequest {
  kind: "inspect" | "open" | "classify";
  revision: number;
  phase: "running" | "complete" | "stopped" | "failed";
  inFlight: boolean;
  stopRequested: boolean;
  result: ReviewReadResult | null;
  errorCode: "unavailable" | null;
  applicationAvailable: false;
}
export interface ReviewAccessibleXattrs {
  version: 1;
  count: number;
  nameBytes: number;
  valueBytes: number;
  encodedBytes: number;
  sha256: string;
}
/** u64 filesystem identities are exact decimal strings, not JS numbers. */
export interface ReviewFileObservation {
  callerAccessibleXattrs: ReviewAccessibleXattrs;
  identity: { device: string; inode: string; };
  fingerprint: IntegrationFileFingerprint;
  mode: number;
  uid: number;
  gid: number;
}
export interface ReviewChange {
  path: string;
  before: ReviewFileObservation | null;
  after: IntegrationFileFingerprint | null;
  installedMode: number | null;
  originalParentDigest: string;
  originalParentDepth: number;
  retainedName: string;
}
export interface ReviewPageRequest {
  request: ApplicationReviewRequest;
  manifestDigest: string;
  after: number;
}
export interface ReviewPage extends ReviewPageRequest {
  totalChanges: number;
  changes: ReviewChange[];
  nextAfter: number | null;
  applicationAvailable: false;
}
export interface ReviewClassificationPageRequest extends ReviewPageRequest {
  readId: string;
}
export interface ReviewClassificationPage extends ReviewClassificationPageRequest {
  totalEntries: number;
  entries: { path: string; kind: ReviewClassificationKind; target: ReviewFileObservation | null; retained: ReviewFileObservation | null; }[];
  nextAfter: number | null;
  canResume: false;
  provesEffectExecution: false;
  applicationAvailable: false;
}
export interface ReviewHistoryRequest {
  projectId: string;
  cursorToken: string | null;
  limit: number;
}
export interface ReviewHistoryPage {
  projectId: string;
  entries: { commandId: string | null; receipt: ApplicationReviewReceipt | null; issue: "malformedKey" | "unverifiableRecord" | null; }[];
  scannedKeys: number;
  nextCursorToken: string | null;
  nonAtomic: true;
  applicationAvailable: false;
}
export interface ApplicationReviewsApi extends ApplicationRunsApi {
  prepareApplicationReview(request: ApplicationReviewRequest): Promise<ReviewOperationView>;
  getApplicationReviewStatus(request: ApplicationReviewRequest): Promise<ReviewOperationView | null>;
  getApplicationReviewLookup(request: ApplicationReviewRequest): Promise<ReviewLookup>;
  retryApplicationReview(request: ApplicationReviewRequest): Promise<ReviewOperationView>;
  stopApplicationReview(request: ApplicationReviewRequest): Promise<ReviewOperationView>;
  inspectApplicationReview(request: ReviewReadRequest): Promise<ReviewReadView>;
  openApplicationReview(request: ReviewReadRequest): Promise<ReviewReadView>;
  classifyApplicationReview(request: ReviewReadRequest & { manifestDigest: string; }): Promise<ReviewReadView>;
  getApplicationReviewReadStatus(request: ReviewReadRequest): Promise<ReviewReadView | ApplicationRunReadView | null>;
  stopApplicationReviewRead(request: ReviewReadRequest): Promise<ReviewReadView | ApplicationRunReadView>;
  getApplicationReviewPage(request: ReviewPageRequest): Promise<ReviewPage>;
  getApplicationReviewClassificationPage(request: ReviewClassificationPageRequest): Promise<ReviewClassificationPage>;
  listApplicationReviews(request: ReviewHistoryRequest): Promise<ReviewHistoryPage>;
}
