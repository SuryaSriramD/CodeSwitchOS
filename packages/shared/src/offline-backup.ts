import type { StartupStatus } from "./index";

export type OfflineSelectionKind = "package" | "destination" | "attempt";
export interface OfflineSelection { sessionId: string; selectionId: string; kind: OfflineSelectionKind; displayName: string }
export interface OfflineSummary {
  requestId: string; databaseBytes: number; databaseSha256: string; schemaVersion: number;
  blobCount: number; ciphertextBytes: number; managedWorkspaceContentsIncluded: false;
  keyRecoveryIncluded: false; executionAvailable: false;
}
export interface OfflineInspection { sessionId: string; inspectionId: string; packageId: string; summary: OfflineSummary }
export type OfflineOperation =
  | { kind: "choosePackage" } | { kind: "chooseDestination" } | { kind: "chooseAttempt" }
  | { kind: "backup"; destinationId: string }
  | { kind: "inspect"; packageId: string }
  | { kind: "restore"; inspectionId: string; destinationId: string }
  | { kind: "inspectAttempt"; attemptId: string }
  | { kind: "lookupAttempt"; originalRequestId: string };
export interface OfflineRequest { sessionId: string; requestId: string; operation: OfflineOperation }
export type OfflineResult =
  | { kind: "selection"; selection: OfflineSelection }
  | { kind: "cancelled" }
  | { kind: "backup"; summary: OfflineSummary; destinationName: string }
  | { kind: "inspection"; inspection: OfflineInspection }
  | { kind: "restored"; requestId: string; backup: OfflineSummary; destinationName: string }
  | { kind: "attempt"; requestId: string; destinationName: string; restoration: boolean; published: boolean; backup: OfflineSummary | null };
export interface OfflineOperationStatus {
  request: OfflineRequest; state: "running" | "succeeded" | "failed";
  stopRequested: boolean; result: OfflineResult | null; error: string | null;
}
export interface OfflineStatus {
  sessionId: string; revision: number; inFlight: boolean; operation: OfflineOperationStatus | null;
  selections: OfflineSelection[]; inspections: OfflineInspection[];
}
export interface OfflineStatusRequest { sessionId: string; requestId?: string | null }
export interface OfflineStopRequest { sessionId: string; requestId: string }
export interface OfflineBackupApi {
  enterOfflineBackup(): Promise<StartupStatus>;
  leaveOfflineBackup(request: { sessionId: string }): Promise<StartupStatus>;
  startOfflineBackupOperation(request: OfflineRequest): Promise<OfflineStatus>;
  getOfflineBackupStatus(request: OfflineStatusRequest): Promise<OfflineStatus>;
  stopOfflineBackupOperation(request: OfflineStopRequest): Promise<OfflineStatus>;
}
