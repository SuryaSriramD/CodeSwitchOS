import type { WorkingCopyBinding } from "./working-copy";
import type { ExternalHistoryReadView } from "./external-history";
export interface GithubPublicationSelection {
  project: string; projectRevision: number; issueAction: string; workingCopyId: string;
  baseCommit: string; baseBranch: string; title: string; body: string;
}
export interface PublicationGitIdentity { name: string; email: string; timestamp: number; offsetMinutes: number; }
export interface PublicationGitDataManifest {
  format: 1; digest: string; baseCommit: string;
  commits: { oid: string; tree: string; parents: string[]; author: PublicationGitIdentity; committer: PublicationGitIdentity; message: string }[];
  blobCount: number; treeCount: number; objectBytes: number;
}
export interface PublicationRestManifest {
  format: 1; apiVersion: "2022-11-28"; configurationDigest: string; gitDataDigest: string;
  objectRequests: number; serializedBodyBytes: number; objectRequestsDigest: string;
  branchRequestDigest: string; pullRequestDigest: string; draftBody: string; digest: string;
}
export interface GithubPublicationPreview {
  original: string; project: string; issueAction: string; issueNumber: number; issueEvidenceDigest: string;
  owner: string; repository: string; workingCopy: WorkingCopyBinding;
  snapshot: {
    repositoryId: string; stateToken: string; commit: string; tree: string; baseCommit: string; baseTree: string;
    files: { path: string; previousPath: string | null; oldBlob: string; newBlob: string; oldMode: number; newMode: number; binaryContentOmitted: boolean }[];
    patch: string; patchDigest: string;
  };
  baseBranch: string; headBranch: string; title: string; body: string; contentDigest: string;
  gitData?: PublicationGitDataManifest;
  restPlan?: PublicationRestManifest;
}
export interface GithubPublicationApi {
  prepare(selection: GithubPublicationSelection): Promise<ExternalHistoryReadView>;
  capture(original: string): Promise<GithubPublicationPreview>;
  status(original: string): Promise<ExternalHistoryReadView>;
  list(): Promise<ExternalHistoryReadView[]>;
  stop(original: string): Promise<void>;
}
