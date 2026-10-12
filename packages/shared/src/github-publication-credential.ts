/** Native local credential setup metadata. No project or transport permission. */
export type GithubPublicationCredentialPhase =
  | "retained" | "intentAttempted" | "awaitingEntry" | "promptIssued"
  | "credentialRetained" | "nativeAttempted" | "registrationAttempted"
  | "registered" | "recoveryRequired";
export interface GithubPublicationCredentialView {
  original: string;
  profile: "github.publish.v1";
  connection: string;
  owner: string;
  repository: string;
  phase: GithubPublicationCredentialPhase;
  stopped: boolean;
  threadAttached: boolean;
  startReleased: boolean;
  workerReturned: boolean;
  registeredInThisApp: boolean;
  originalThreadJoined: null;
}
export interface GithubPublicationCredentialApi {
  prepare(request: { owner: string; repository: string }): Promise<GithubPublicationCredentialView>;
  submit(original: string): Promise<GithubPublicationCredentialView>;
  status(original: string): Promise<GithubPublicationCredentialView>;
  list(): Promise<GithubPublicationCredentialView[]>;
  stop(original: string): Promise<void>;
}
