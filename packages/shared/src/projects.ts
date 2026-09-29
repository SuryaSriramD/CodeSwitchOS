import type { EvidenceEvent, Project } from "./index";

export interface ProjectCatalogView {
  revision: number;
  projectRevision: number;
  selectedProjectId: string | null;
  projects: Project[];
  limit: 64;
  executionAvailable: false;
}
export interface OpenProjectRequest {
  commandId: string;
  expectedProjectId: string | null;
  expectedProjectRevision: number;
  expectedCatalogRevision: number;
  operation: { kind: "register"; name: string; rootPath: string } | { kind: "select"; projectId: string } |
    /** Remove a non-selected project from the list, preserving its files and saved history. */
    { kind: "remove"; projectId: string };
}
export interface ProjectOpenReceipt {
  commandId: string;
  projectId: string;
  projectRevision: number;
  catalogRevision: number;
  duplicate: boolean;
  executionAvailable: false;
}
export interface ProjectEvidenceRequest {
  expectedProjectId: string;
  expectedProjectRevision: number;
  query: string;
}
export interface ProjectEvidenceView {
  projectId: string;
  projectRevision: number;
  events: EvidenceEvent[];
}

/** Read-only native folder choice; registration remains an explicit openLocalProject request. */
export interface ChooseLocalProjectFolderRequest {
  expectedProjectId: string | null;
  expectedProjectRevision: number;
}
export interface LocalProjectFolderSelection { name: string; rootPath: string; }
