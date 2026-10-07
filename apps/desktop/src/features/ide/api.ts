import type { TerminalEvidence, TerminalStartInput, TerminalHistoryInput, TerminalRequestInspectInput, TerminalRequestStopResult, TerminalEvidencePageInput, NativeProcessHistory, NativeProcessPage, TaskStartInput, TaskStartResult } from "@codeswitchos/shared";
import { invoke } from "@tauri-apps/api/core";
import type { ScmWorkingCopy } from "@codeswitchos/shared";
import type { WorkingCopyBinding } from "@codeswitchos/shared";
import type { DevelopmentSession } from "./services";
import type { GitHistoryCursor, GitHistoryPage } from "../git/types";

export interface IdeScope { expectedProjectId: string; expectedProjectRevision: number; workingCopy?: WorkingCopyBinding; }
export interface IdeGitHistory extends GitHistoryPage { projectId: string; workingCopy: WorkingCopyBinding; repositoryId: string; }
export interface IdeEntry { name: string; path: string; kind: "directory" | "file" | "symlink" | "other"; size: number; version?: string; }
export interface IdeDirectory { projectId: string; path: string; entries: IdeEntry[]; truncated: boolean; }
export interface IdeFile { projectId: string; path: string; content: string; version: string; }
export interface IdeSearchResult { projectId: string; matches: { path: string; line: number; column: number; text: string }[]; truncated: boolean; }
/** Native shell-process observations; terminal text is not structured command/check evidence. */
export interface IdeTerminalObservation {
  startedAtMs: number; endedAtMs: number | null; durationMs: number | null;
  exitCode: number | null; signal: string | null;
  commandCoverage: "unstructured"; outputCoverage: "partial";
}
export interface IdeTerminal {
  projectId: string; sessionId: string; binding?: WorkingCopyBinding; phase: "running" | "stopping" | "exited" | "unknown";
  output: string; nextSequence: number; reset: boolean; message: string | null; rootPath: string;
  observation: IdeTerminalObservation;
  evidence?: TerminalEvidence;
}
export interface IdeTerminalScope { projectId: string; sessionId: string; }
export interface TerminalRequestInspection extends TerminalRequestInspectInput {
  failedStartSettled?: boolean;
  history: NativeProcessHistory | null; terminal: IdeTerminal | null; executionAvailable: false;
}
export type IdeEntryOperation = { kind: "createFile" | "createDirectory"; path: string } | { kind: "rename"; path: string; destination: string; expectedVersion: string } | { kind: "trash"; path: string; expectedVersion: string };
export interface IdeEntryChange { projectId: string; commandId: string; path: string; destination: string | null; }
export interface IdeEntryRequest extends IdeScope { commandId: string; operation: IdeEntryOperation; }
export interface IdeEntryRecovery {
  request: { projectId: string; originalProjectRevision: number; requestedBinding: WorkingCopyBinding | null; commandId: string; operation: IdeEntryOperation };
  binding: WorkingCopyBinding; revision: number;
  phase: "prepared" | "running" | "completed" | "rejected" | "unknown";
  result: IdeEntryChange | null; detail: string | null; writeFenceRetained: boolean;
  originalCoreMatches: boolean; executionAvailable: false;
}
export interface IdeEntryNotAdmitted { status: "notAdmitted"; request: IdeEntryRecovery["request"]; detail: string; }
export interface IdeWatch { watchId: string; binding: WorkingCopyBinding; sequence: number; changes: { sequence: number; path: string }[]; rescan: boolean; error: string | null; }
export interface EditorDraftCheckpoint { binding: WorkingCopyBinding; path: string; content: string; baseContent: string; baseVersion: string; selectionLine: number; }
export type EditorDraftChange = { kind: "upsert"; document: EditorDraftCheckpoint } | { kind: "remove"; binding: WorkingCopyBinding; path: string };
export interface EditorRecoveryView { epoch: number; sequence: number; documents: EditorDraftCheckpoint[]; }
export interface EditorCheckpointRequest { rendererId: string; epoch: number; sequence: number; changes: EditorDraftChange[]; }
export interface IdeApi {
  available: boolean;
  resolveWorkingCopy?(request: IdeScope & { workingCopyId:string }):Promise<{binding:WorkingCopyBinding;rootPath:string}>;
  listDirectory(request: IdeScope & { path: string }): Promise<IdeDirectory>;
  readFile(request: IdeScope & { path: string }): Promise<IdeFile>;
  saveFile(request: IdeScope & { path: string; content: string; expectedVersion: string }): Promise<IdeFile>;
  search(request: IdeScope & { query: string; caseSensitive: boolean }): Promise<IdeSearchResult>;
  gitHistory(request: IdeScope & { cursor?: GitHistoryCursor }): Promise<IdeGitHistory>;
  worktrees(request: IdeScope): Promise<{ projectId: string; workingCopies: ScmWorkingCopy[] }>;
  startTerminal(request: TerminalStartInput): Promise<IdeTerminal>;
  recoverTerminalRequest?(request: TerminalStartInput): Promise<TerminalRequestInspection>;
  inspectTerminalRequest?(request: TerminalRequestInspectInput): Promise<TerminalRequestInspection>;
  stopTerminalRequest?(request: TerminalRequestInspectInput): Promise<TerminalRequestStopResult>;
  readTerminal(request: IdeTerminalScope & { afterSequence: number }): Promise<IdeTerminal>;
  writeTerminal(request: IdeTerminalScope & { data: string }): Promise<void>;
  resizeTerminal(request: IdeTerminalScope & { rows: number; cols: number }): Promise<void>;
  stopTerminal(request: IdeTerminalScope): Promise<IdeTerminal>;
  changeEntry?(request: IdeEntryRequest): Promise<IdeEntryChange | IdeEntryNotAdmitted>;
  inspectEntryChange?(request: { projectId: string; commandId: string }): Promise<IdeEntryRecovery | null>;
  entryChangeRecovery?(request: IdeScope): Promise<IdeEntryRecovery | null>;
  watchStart?(request: IdeScope): Promise<IdeWatch>;
  watchRead?(request: { watchId: string; afterSequence: number }): Promise<IdeWatch>;
  watchStop?(request: { watchId: string }): Promise<void>;
  openRecovery?(request: { rendererId: string }): Promise<EditorRecoveryView>;
  checkpointRecovery?(request: EditorCheckpointRequest): Promise<EditorRecoveryView>;
  terminalHistory?(request: TerminalHistoryInput): Promise<NativeProcessHistory>;
  terminalEvidencePage?(request: TerminalEvidencePageInput): Promise<NativeProcessPage>;
  startTask?(request: TaskStartInput): Promise<TaskStartResult>;
  serviceStart?(request: IdeScope & { mode: "language" | "tools" }): Promise<DevelopmentSession>;
  serviceRequest?(request: { sessionId: string; binding: WorkingCopyBinding; payload: unknown }): Promise<unknown>;
  serviceStop?(request: { sessionId: string; binding: WorkingCopyBinding }): Promise<DevelopmentSession>;
}

export function createIdeApi(native: boolean): IdeApi {
  const call = <T>(command: string, request: unknown): Promise<T> => native
    ? invoke<T>(command, { request })
    : Promise.reject(new Error("Open the CodeSwitchOS desktop app to work with local files and terminals."));
  return {
    available: native,
    resolveWorkingCopy: request => call("ide_resolve_working_copy", request),
    listDirectory: request => call("ide_list_directory", request),
    readFile: request => call("ide_read_file", request),
    saveFile: request => call("ide_save_file", request),
    search: request => call("ide_search", request),
    gitHistory: request => call("ide_git_history", request),
    worktrees: request => call("ide_worktrees", request),
    startTerminal: request => call("ide_terminal_start", request),
    recoverTerminalRequest: request => call("ide_terminal_request_recover", request),
    inspectTerminalRequest: request => call("ide_terminal_request_inspect", request),
    stopTerminalRequest: request => call("ide_terminal_request_stop", request),
    readTerminal: request => call("ide_terminal_read", request),
    writeTerminal: request => call("ide_terminal_write", request),
    resizeTerminal: request => call("ide_terminal_resize", request),
    stopTerminal: request => call("ide_terminal_stop", request),
    changeEntry: request => call("ide_change_entry", request),
    inspectEntryChange: request => call("ide_inspect_entry_change", request),
    entryChangeRecovery: request => call("ide_entry_change_recovery", request),
    watchStart: request => call("ide_watch_start", request),
    watchRead: request => call("ide_watch_read", request),
    watchStop: request => call("ide_watch_stop", request),
    openRecovery: request => call("editor_recovery_open", request),
    checkpointRecovery: request => call("editor_recovery_checkpoint", request),
    terminalHistory: request => call("ide_terminal_history", request),
    terminalEvidencePage: request => call("ide_terminal_evidence_page", request),
    startTask: request => call("ide_task_start", request),
    serviceStart: request => call("ide_service_start", request),
    serviceRequest: request => call("ide_service_request", request),
    serviceStop: request => call("ide_service_stop", request),
  };
}
