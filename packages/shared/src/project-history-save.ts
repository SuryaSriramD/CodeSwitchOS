import type { HistoryExportRequest } from "./project-history";

/** A native save dialog writes only the core's exact screened portable export. */
export interface HistoryExportSaveView {
  status: "saved" | "cancelled";
  projectId: string;
  projectRevision: number;
  historyRevision: number;
  fileName: string;
  contentHash: string;
  documentCount: number;
  rawBytes: number;
  writtenBytes: number;
  executionAvailable: false;
}

export interface ProjectHistorySaveApi {
  saveProjectHistoryExport(request: HistoryExportRequest): Promise<HistoryExportSaveView>;
}
