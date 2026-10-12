import type { GithubPublicationOutcome } from "./github-publication-workflow";
import type { NativeCheckEvidenceRef } from "./native-check-evidence";
import type { PublicationCheckEvidence } from "./github-publication-checks";
import type { GithubPublicationPreview } from "./github-publication";
import type { ExternalActionStatus } from "./external-broker";
export type ExternalHistoryRequest =
  | { kind: "page"; project: string; after: string | null; upperBound: string | null; limit: number }
  | { kind: "action"; project: string; original: string }
  | { kind: "publication"; project: string; original: string }
  | { kind: "publicationWorkflow"; project: string; original: string; revision: number }
  | { kind: "publicationChecks"; project: string; original: string; check: NativeCheckEvidenceRef };
export interface ExternalHistoryReadView {
  original: string; project: string; started: boolean; stopped: boolean; returned: boolean; joined: boolean;
}
export interface ExternalHistoryPage {
  actions: ExternalActionStatus[]; after: string | null; upperBound: string | null; hasMore: boolean;
}
export interface ExternalActionEvidence {
  project: string; session: string; setupOriginal: string; approvalOriginal: string; status: ExternalActionStatus;
  tool: string; arguments: unknown; catalogDigest: string; consentDigest: string;
  wireDigest: string | null; sdkRequestId: string | number | null; result: unknown;
}
export type ExternalHistoryValue = { kind: "publicationWorkflow"; outcome: GithubPublicationOutcome } | { kind: "page"; project: string; page: ExternalHistoryPage } | { kind: "action"; evidence: ExternalActionEvidence } | { kind: "publication"; preview: GithubPublicationPreview } | { kind: "publicationChecks"; evidence: PublicationCheckEvidence };
export interface ExternalHistoryApi {
  prepare(request: ExternalHistoryRequest): Promise<ExternalHistoryReadView>;
  read(original: string): Promise<ExternalHistoryValue>;
  status(original: string): Promise<ExternalHistoryReadView>;
  list(): Promise<ExternalHistoryReadView[]>;
  stop(original: string): Promise<void>;
}
