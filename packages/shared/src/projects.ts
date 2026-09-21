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
  operation: { kind: "register"; name: string; rootPath: string } | { kind: "select"; projectId: string };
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
