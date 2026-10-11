/** Native local credential setup metadata. No project or transport permission. */
export type ExternalCredentialSetupPhase =
  | "retained" | "intentAttempted" | "awaitingEntry" | "promptIssued"
  | "credentialRetained" | "nativeAttempted" | "registrationAttempted"
  | "registered" | "recoveryRequired";
export interface ExternalCredentialSetupView {
  original: string;
  connection: string;
  owner: string;
  repository: string;
  phase: ExternalCredentialSetupPhase;
  stopped: boolean;
  threadAttached: boolean;
  startReleased: boolean;
  workerReturned: boolean;
  registeredInThisApp: boolean;
  originalThreadJoined: null;
}
export interface ExternalCredentialSetupApi {
  prepare(request: { owner: string; repository: string }): Promise<ExternalCredentialSetupView>;
  submit(original: string): Promise<ExternalCredentialSetupView>;
  status(original: string): Promise<ExternalCredentialSetupView>;
  list(): Promise<ExternalCredentialSetupView[]>;
  stop(original: string): Promise<void>;
}
