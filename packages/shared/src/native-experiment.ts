/** Native experiment IPC v1. Saved observations never reconstruct a native owner. */
export interface PrepareNativeExperimentRequest { commandId: string; expectedCapacityRevision: 0; }
export interface RunExperimentPositiveRequest {
  experimentId: string; commandId: string; expectedIntentRevision: 1; expectedIntentDigest: string;
}
export interface RunExperimentRestrictedRequest extends RunExperimentPositiveRequest {
  expectedPositiveRevision: 2; expectedPositiveDigest: string;
}
export interface StopNativeExperimentRequest { experimentId: string; }
export type NativeExperimentPhase = "checking" | "preparing" | "prepared" | "positiveRunning" | "positiveObserved" | "restrictedRunning" | "restrictedObserved" | "persistencePending" | "stopped" | "preflightUnavailable" | "reservationUncertain" | "historyOnly" | "reconciliationRequired";
export type NativeExperimentIssue = "signingUnavailable" | "candidateUnavailable" | "candidateMismatch" | "stopped" | "persistence" | "reservationUncertain" | "historicalReservation" | "ownerLost" | "nativeUncertain" | "sourceUnavailable";
export type NativeExperimentEvidencePhase = "reserved" | "intent" | "allocationStarted" | "allocationObserved" | "preparationStarted" | "prepared" | "stagingStarted" | "staged" | "claimed" | "observed" | "stopped" | "reconciliationRequired";
export interface NativeExperimentStageEvidence {
  revision: number; phase: NativeExperimentEvidencePhase; commandId: string; eventId: string;
  eventSequence: number; recordDigest: string;
}
export interface NativeExperimentEvidence {
  reservation: NativeExperimentStageEvidence | null; preparation: NativeExperimentStageEvidence | null;
  configuration: NativeExperimentStageEvidence | null; intent: NativeExperimentStageEvidence | null;
  positive: NativeExperimentStageEvidence | null; restricted: NativeExperimentStageEvidence | null;
}
export interface NativeExperimentView {
  version: 1; revision: number; prepare: PrepareNativeExperimentRequest; experimentId: string;
  phase: NativeExperimentPhase; running: boolean; ownerRetained: boolean; stopRequested: boolean;
  activeCommandId: string | null; positiveCommandId: string | null; restrictedCommandId: string | null;
  persistencePending: boolean; issue: NativeExperimentIssue | null; evidence: NativeExperimentEvidence;
  executionAvailable: false;
}
export interface NativeExperimentHistory {
  version: 1; readCore: string; readGeneration: number; experimentId: string | null;
  volumeId: string | null; workspaceId: string | null; originatingCore: string | null;
  originatingGeneration: number | null; evidence: NativeExperimentEvidence;
  readOnly: true; executionAvailable: false;
}
export interface NativeExperimentApi {
  prepareNativeExperiment(request: PrepareNativeExperimentRequest): Promise<NativeExperimentView>;
  runExperimentPositiveControl(request: RunExperimentPositiveRequest): Promise<NativeExperimentView>;
  runExperimentRestrictedCanary(request: RunExperimentRestrictedRequest): Promise<NativeExperimentView>;
  getNativeExperimentStatus(): Promise<NativeExperimentView | null>;
  getNativeExperimentHistory(): Promise<NativeExperimentHistory>;
  stopNativeExperiment(request: StopNativeExperimentRequest): Promise<NativeExperimentView>;
}
