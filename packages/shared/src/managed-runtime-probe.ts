import type { CodexConfigurationSummary, ConnectionAuthMode } from "./index";
import type { WorkerQualificationBinding } from "./qualification";

/** Explicit fixed zero-model observation, never execution qualification. */
export interface StartManagedRuntimeProbeRequest { commandId: string; probeId: string; jobId: string; expectedJobRevision: number; }
export interface StopManagedRuntimeProbeRequest { commandId: string; probeId: string; jobId: string; }
export interface ManagedProbeReadRequest { jobId: string; }
export interface ManagedProbeFacts {
  authentication: "authenticated" | "unauthenticated" | "unknown";
  authMode: ConnectionAuthMode; accountFingerprint: string | null; accountReportsEqual: boolean;
  configuration: CodexConfigurationSummary; modelRequestsSent: 0;
  credentialPrecedenceVerified: false; executionEligible: false;
}
export type ManagedProbeStopReason = "processExited" | "stopRequested" | "controlEof" | "heartbeatExpired" | "runtimeExpired" | "protocolViolation" | "resultChannelLost" | "spawnFailed" | "internalFailure" | "startupExpired" | "inputBackpressure" | "inputClosed" | "outputBackpressure" | "outputIncomplete";
export interface ManagedProbeTerminal {
  reason: ManagedProbeStopReason; processId: number | null; exitCode: number | null; signal: number | null;
  cleanup: "notNeeded" | "processGroupStopCompleted" | "unknown";
  stream: { lastSequence: number; stdoutBytes: number; stderrBytes: number; inputBytes: number; inputClosed: boolean; complete: boolean } | null;
  descendantQuiescenceVerified: false; workspaceReconciled: false;
}
export interface ManagedProbeObservation {
  revision: number; probeId: string; phase: "intent" | "launchClaimed" | "started" | "stopping" | "observed" | "uncertain";
  lifecycleId: string | null; processId: number | null; frameCount: number; writtenFrames: number; responseCount: number;
  stdoutBytes: number; stderrBytes: number; facts: ManagedProbeFacts | null; filesRemeasuredEqual: boolean;
  terminal: ManagedProbeTerminal | null;
  fault: "authorityChanged" | "filesChanged" | "protocolRejected" | "transportFailed" | "deadlineExpired" | "stopRequested" | "persistenceFailed" | "incompleteTerminal" | "accountChanged" | null;
  executionAvailable: false;
}
export interface ManagedRuntimeProbeHistory {
  request: StartManagedRuntimeProbeRequest; binding: WorkerQualificationBinding;
  authorizationRevision: number; originatingCore: string; originatingGeneration: number;
  stopRequested: boolean; stopCommandId: string | null; record: ManagedProbeObservation | null;
  executionAvailable: false; historyOnly: true;
}
export interface ManagedRuntimeProbeView {
  request: StartManagedRuntimeProbeRequest; controlRevision: number;
  phase: "preparing" | "queued" | "running" | "stopping" | "persistencePending" | "ended" | "interrupted" | "history";
  live: boolean; stopRequested: boolean; persistencePending: boolean;
  /** Fresh read proof only; an explicit same-ID Start repeats all native checks. */
  retryableBeforeIntent: boolean;
  history: ManagedRuntimeProbeHistory | null; issue: string | null; executionAvailable: false;
}
