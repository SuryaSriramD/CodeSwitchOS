import type { WorkingCopyBinding } from "./working-copy";
/** Publication consent ceiling. Separate final content approval and transport qualification remain required. */
export type GithubPublicationRight = "draftPullRequest" | "newBranch";
export interface GithubPublicationConsentSelection {
  setupOriginal: string;
  project: string;
  projectRevision: number;
  workingCopyId: string;
  rights: GithubPublicationRight[];
}
export interface GithubPublicationConsentPreview {
  original: string;
  setupOriginal: string;
  connection: string;
  project: string;
  projectName: string;
  localPath: string;
  workingCopy: WorkingCopyBinding;
  owner: string;
  repository: string;
  rights: GithubPublicationRight[];
  digest: string;
  state: "preview" | "attempted" | "approved" | "recoveryRequired" | "revocationAttempted" | "revoked";
}
export interface GithubPublicationConsentView {
  original: string;
  setupOriginal: string;
  project: string;
  profile: "github.publish.v1";
  phase: "retained" | "preparing" | "preview" | "approving" | "approved" | "recoveryRequired" | "revoking" | "revoked";
  stopped: boolean;
  originalCommitObserved: boolean;
  originalRevocationObserved: boolean;
  preview: GithubPublicationConsentPreview | null;
}
export interface GithubPublicationConsentApi {
  prepare(request: GithubPublicationConsentSelection): Promise<GithubPublicationConsentView>;
  approve(original: string, digest: string): Promise<GithubPublicationConsentView>;
  status(original: string): Promise<GithubPublicationConsentView>;
  inspect(original: string): Promise<GithubPublicationConsentView>;
  list(): Promise<GithubPublicationConsentView[]>;
  stop(original: string): Promise<void>;
  revoke(original: string): Promise<GithubPublicationConsentView>;
}
