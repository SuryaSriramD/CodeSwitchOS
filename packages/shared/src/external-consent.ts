import type { WorkingCopyBinding } from "./working-copy";
/** Local read-consent ceiling. Never a transport, beta or remote-tool grant. */
export type ExternalReadRight = "files" | "issues" | "pullRequests";
export interface ExternalConsentSelection {
  setupOriginal: string;
  project: string;
  projectRevision: number;
  workingCopyId: string;
  rights: ExternalReadRight[];
}
export interface ExternalConsentPreview {
  original: string;
  setupOriginal: string;
  connection: string;
  project: string;
  projectName: string;
  localPath: string;
  workingCopy: WorkingCopyBinding;
  owner: string;
  repository: string;
  rights: ExternalReadRight[];
  digest: string;
  state: "preview" | "attempted" | "approved" | "recoveryRequired";
}
export interface ExternalConsentView {
  original: string;
  setupOriginal: string;
  project: string;
  phase: "retained" | "preparing" | "preview" | "approving" | "approved" | "recoveryRequired";
  stopped: boolean;
  originalCommitObserved: boolean;
  preview: ExternalConsentPreview | null;
}
export interface ExternalConsentApi {
  prepare(request: ExternalConsentSelection): Promise<ExternalConsentView>;
  approve(original: string, digest: string): Promise<ExternalConsentView>;
  status(original: string): Promise<ExternalConsentView>;
  inspect(original: string): Promise<ExternalConsentView>;
  list(): Promise<ExternalConsentView[]>;
  stop(original: string): Promise<void>;
}
