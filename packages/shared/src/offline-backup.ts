import type { StartupStatus } from "./index";

export type OfflineSelectionKind = "package" | "destination" | "attempt";
export interface OfflineSelection { sessionId: string; selectionId: string; kind: OfflineSelectionKind; displayName: string }
export interface OfflineSummary {
  requestId: string; databaseBytes: number; databaseSha256: string; schemaVersion: number;
  blobCount: number; ciphertextBytes: number; managedWorkspaceContentsIncluded: boolean;
  formatVersion?: number; managedRoots?: ManagedRootCoverage[];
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
export type OfflineRecoveryOperation = "exportKey" | "importKey" | "activateRestored" | "inspectRestored" | "trashRestored";
export interface OfflineRecoveryRequest { sessionId: string; requestId: string; operation: OfflineRecoveryOperation }
export interface OfflineRecoveryStatus { requestId: string; operation: OfflineRecoveryOperation; phase: "running" | "succeeded" | "cancelled" | "failed"; message: string | null; inspection?: RestoredGeneration | null }
export type ManagedRootKind = "workspaces" | "peer-integrations" | "learning-evaluations";
export interface ManagedRootCoverage { kind: ManagedRootKind; included: boolean; entryCount: number; plaintextBytes: number; archiveBytes: number }
export interface RestoredRootMapping { kind: ManagedRootKind; sourcePrefix: string; restoredPrefix: string }
export interface RestoredArtifactLocation { kind: ManagedRootKind; recordId: string | null; projectId: string | null; savedRoot: string; restoredRoot: string | null; inspectionOnly: boolean }
export interface RestoredGeneration { id: string; directory: string; active: boolean; managedWorkspaces: boolean; copies: { workingCopyId: string; projectId: string; savedRoot: string; restoredRoot: string | null }[]; rootMappings: RestoredRootMapping[]; artifacts: RestoredArtifactLocation[] }
export interface RestoredDirectoryCursor { afterName: string; directoryToken: string }
export interface RestoredDirectoryPage { kind: ManagedRootKind; relativePath: string; entries: { name: string; relativePath: string; kind: "file" | "directory" | "symlink"; bytes: number }[]; nextCursor: RestoredDirectoryCursor | null }
export interface RestoredReadRequest { sessionId: string; requestId: string; kind: ManagedRootKind; relativePath: string }
export interface RestoredResponseBinding { sessionId: string; requestId: string; generationId: string }
export interface RestoredFilePreview extends RestoredResponseBinding { kind: ManagedRootKind; relativePath: string; content: string | null; bytes: number; binary: boolean }
export interface OfflineBackupApi {
  listRestoredDirectory?(request: RestoredReadRequest & { cursor?: RestoredDirectoryCursor }): Promise<RestoredResponseBinding & { page: RestoredDirectoryPage }>;
  readRestoredFile?(request: RestoredReadRequest): Promise<RestoredFilePreview>;
  startOfflineRecoveryOperation(request: OfflineRecoveryRequest): Promise<OfflineRecoveryStatus>;
  getOfflineRecoveryStatus(request: OfflineRecoveryRequest): Promise<OfflineRecoveryStatus>;
  enterOfflineBackup(): Promise<StartupStatus>;
  leaveOfflineBackup(request: { sessionId: string }): Promise<StartupStatus>;
  startOfflineBackupOperation(request: OfflineRequest): Promise<OfflineStatus>;
  getOfflineBackupStatus(request: OfflineStatusRequest): Promise<OfflineStatus>;
  stopOfflineBackupOperation(request: OfflineStopRequest): Promise<OfflineStatus>;
}
