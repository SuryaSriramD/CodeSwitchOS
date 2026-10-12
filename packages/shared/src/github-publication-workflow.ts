import type { NativeCheckEvidenceRef } from "./native-check-evidence";
export interface GithubPublicationWorkflowSelection { grant: string; preview: string; check: NativeCheckEvidenceRef; }
export interface GithubPublicationApproval {
  project: string; original: string; approval: string; previewDigest: string; restDigest: string; gitDataDigest: string; check: NativeCheckEvidenceRef; digest: string;
}
export type GithubPublicationObservation = { state: "unresolved" | "conflict" } | { state: "object" | "branch"; oid: string } | { state: "pullRequest"; number: number; closed: boolean };
export interface GithubPublicationOutcome {
  project: string; original: string; approval: string; revision: number; phase: "approved" | "intent" | "observed";
  previewDigest: string; restDigest: string; gitDataDigest: string;
  request: { index: number; kind: "blob" | "tree" | "commit" | "newBranch" | "draftPullRequest"; digest: string; expectedOid: string } | null;
  observation: GithubPublicationObservation | null; stopped: boolean;
}
export interface GithubPublicationAction { original: string; reconciliation: boolean; started: boolean; joined: boolean; outcome: GithubPublicationOutcome | null; }
export interface GithubPublicationWorkflowView {
  original: string; project: string; grant: string; previewOriginal: string;
  phase: "preparing" | "review" | "approving" | "approved" | "qualificationRequired" | "ready" | "running" | "stopped" | "recoveryRequired";
  stopped: boolean; approval: GithubPublicationApproval | null; outcome: GithubPublicationOutcome | null; action: GithubPublicationAction | null;
}
export interface GithubPublicationWorkflowApi {
  prepare(request: GithubPublicationWorkflowSelection): Promise<GithubPublicationWorkflowView>;
  status(original: string): Promise<GithubPublicationWorkflowView>;
  list(): Promise<GithubPublicationWorkflowView[]>;
  approve(original: string, digest: string): Promise<GithubPublicationWorkflowView>;
  activate(original: string): Promise<GithubPublicationWorkflowView>;
  prepareAction(original: string, after: string | null, reconciliation: boolean): Promise<GithubPublicationWorkflowView>;
  submitAction(original: string, action: string): Promise<GithubPublicationWorkflowView>;
  stop(original: string): Promise<void>;
}
