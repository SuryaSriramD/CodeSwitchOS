import type { NativeCheckEvidenceReadResult } from "./native-check-evidence";
export type PublicationCheckBlocker = "treeMismatch" | "syntheticCheckRuntime" | "checkDidNotExitZero" | "incompleteOutput" | "checkTreeChanged" | "staleCheckInputs" | "descendantsUnverified" | "workspaceUnreconciled" | "candidateUnvalidated" | "requiredSelectionMissing" | "requiredChecksIncomplete" | "requiredCheckFailed" | "requiredChecksUnverified" | "publicationReviewRequired" | "publicationApprovalRequired" | "qualifiedPublicationRuntimeRequired";
export interface PublicationCheckEvidence {
  project: string; original: string; previewDigest: string; commit: string; tree: string;
  candidate: string; mergeDigest: string; treeMatches: boolean;
  requiredCheckCount: number; observedCheckCount: number; requiredCheckStatus: "incomplete" | "failed" | "unverified" | "verified";
  nativeCheck: NativeCheckEvidenceReadResult; blockers: PublicationCheckBlocker[];
}
