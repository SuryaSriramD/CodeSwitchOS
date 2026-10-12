import type { Provider } from "./index";

export const qualificationGates = [
  "runtimeFileMeasured", "runnerHelperMeasured", "exactInvocationIdentity", "effectiveConfiguration",
  "officialAccountIdentity", "credentialPrecedence", "subscriptionBillingPath", "startupBeforeProfileRpc",
  "commandToolContainment", "fileToolContainment", "protectedPathsAndRedirects", "cacheAndTemporaryPaths",
  "networkBoundary", "optionalSurfaceControls", "descendantLifecycle", "nativeBuildTools", "priorUserToolScope",
] as const;
export type QualificationGate = typeof qualificationGates[number];
export type QualificationIssue = "revoked" | "expired" | "synthetic" | "accountChanged" | "policyChanged" | "filesChanged" | "scopeChanged" | "missingNativeEvidence" | "unprovenLegacyOwnership" | "currentInspectionUnavailable" | "providerInspectionUnavailable" | "admissionInspectionUnavailable";
export type QualificationBindingIssue = "workspaceUnavailable" | "workspaceChanged" | "providerChanged";
export interface WorkerQualificationRequest { jobId: string; expectedJobRevision: number; after: string | null; limit: number; }
export interface WorkerQualificationBinding {
  jobId: string; jobRevision: number; projectId: string; teamId: string; teamRevision: number;
  selectionRevision: number; workspaceId: string; assignmentId: string; assignmentGeneration: number;
  approvedPlanRevision: number; approvedPlanHash: string; provider: Provider;
}
export interface WorkerQualificationItem {
  id: string; revision: number; jobId: string; projectId: string; profileId: string; provider: Provider;
  accountBindingId: string; accountGeneration: number; policyRevision: number;
  measuredAtMs: number; expiresAtMs: number; provenance: "nativeFileMeasurement" | "synthetic";
  observedGates: QualificationGate[]; missingGates: QualificationGate[]; issues: QualificationIssue[];
  bindingIssues: QualificationBindingIssue[]; revoked: boolean;
  sources: { commandId: string; eventId: string; eventSequence: number; revision: number; eventDigest: string; projectOwnershipAuthenticated?: boolean }[];
}
export interface WorkerQualificationPage {
  request: WorkerQualificationRequest; binding: WorkerQualificationBinding; capturedAt: string;
  requiredGates: QualificationGate[]; items: WorkerQualificationItem[]; scannedRecords: number;
  nextCursor: string | null; readOnly: true; executionAvailable: false;
}
