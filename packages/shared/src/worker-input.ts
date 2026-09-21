/** Inert original-worker input views. Only the retained core owner can send bytes. */
export interface WorkerInputQuestion {
  id: string;
  header: string;
  question: string;
  isOther: boolean;
  isSecret: boolean;
  options: { label: string; description: string }[] | null;
}
export type WorkerInputAnswers = Record<string, string[]>;
export interface WorkerInputAnswerInput {
  commandId: string;
  dispatchId: string;
  inputId: string;
  /** Current input ledger head; distinct from the request's last-change revision. */
  expectedRevision: number;
  requestDigest: string;
  answers: WorkerInputAnswers;
}
export interface WorkerInputAnswerReceipt {
  commandId: string;
  request: WorkerInputAnswerInput;
  revision: number;
  state: "queued" | "applying" | "persisted" | "written" | "rejected" | "retryRequired" | "reconciliationRequired";
  message: string | null;
}
export interface WorkerInputRequestView {
  inputId: string;
  requestDigest: string;
  identityDigest: string;
  profileDigest: string;
  revision: number;
  binding: {
    coreInstance: string;
    coreGeneration: number;
    runId: string;
    actionId: string;
    dispatchId: string;
    authorityDigest: string;
  };
  nativeIdentity: {
    requestId: { kind: "number" | "text"; value: string };
    nativeSessionId: string;
    nativeTurnId: string;
    itemId: string;
  } | null;
  questions: WorkerInputQuestion[] | null;
  content: "fullSafe" | "unavailableSensitive" | "unavailableSize";
  deadlineMs: number;
  phase: "awaitingUser" | "intentRecorded" | "queued" | "written" | "resolved" | "invalidated" | "unknown";
  answerAvailable: boolean;
  nativeResolved: boolean;
  answerCommandId: string | null;
  answerDigest: string | null;
}
export interface WorkerInputTurnView {
  dispatchId: string;
  projectId: string;
  runId: string;
  actionId: string;
  revision: number;
  phase: "running" | "stopping" | "finished" | "retryRequired";
  requests: WorkerInputRequestView[];
  commands: WorkerInputAnswerReceipt[];
  live: boolean;
}
export interface WorkerInputApi {
  getWorkerInputRequests(): Promise<WorkerInputTurnView[]>;
  /** Exact duplicates first recover original history; never reconstruct an owner. */
  answerWorkerInput(request: WorkerInputAnswerInput): Promise<WorkerInputAnswerReceipt>;
}
