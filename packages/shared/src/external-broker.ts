/** Native metadata and explicit read choices. No credential or activation fields. */
export type ExternalActionPhase = "queued" | "prepared" | "dispatchClaimed" | "completed" | "stoppedBeforeDispatch" | "failedBeforeDispatch" | "uncertain" | "rejectedBeforeDispatch";
export interface ExternalActionStatus {
  original: string;
  phase: ExternalActionPhase;
  stopped: boolean;
  failure: "stopped" | "unavailable" | "bound" | "protocol" | "authentication" | "transport" | "journal" | "catalogChanged" | "qualification" | null;
}
export interface ExternalBrokerView {
  original: string;
  approvalOriginal: string;
  project: string;
  phase: "qualificationRequired" | "starting" | "running" | "recoveryRequired";
  stopped: boolean;
  starterJoined: boolean;
  sdkJoined: boolean;
  actions: ExternalActionStatus[];
}
export type ExternalReadSelection = { kind: "issue" | "pullRequest"; number: number } | { kind: "file"; path: string; ref: string };
export interface ExternalBrokerApi {
  prepare(approvalOriginal: string): Promise<ExternalBrokerView>;
  start(original: string): Promise<ExternalBrokerView>;
  status(original: string): Promise<ExternalBrokerView>;
  list(): Promise<ExternalBrokerView[]>;
  stop(original: string): Promise<void>;
  prepareRead(original: string, selection: ExternalReadSelection): Promise<ExternalActionStatus>;
  submitRead(original: string, action: string): Promise<ExternalActionStatus>;
  stopRead(original: string, action: string): Promise<void>;
}
