/** Saved command definitions and exact User approval only. No check execution. */
export interface CheckDefinition {
  title: string;
  purpose: string;
  kind: "build" | "test" | "lint" | "custom";
  program: string;
  args: string[];
  relativeCwd: string;
  timeoutMs: number;
  target: "worker" | "integration";
  requiredEnvironmentNames: string[];
  network: "denied";
}
export interface CheckSource { commandId: string; eventId: string; eventSequence: number; revision: number; }
export interface CheckProvenance { actor: "user"; coreInstance: string; coreGeneration: number; }
export interface CheckDefinitionVersion {
  revision: number; hash: string; definition: CheckDefinition; proposedBy: CheckProvenance; source: CheckSource;
}
export interface CheckApproval {
  definitionRevision: number; definitionHash: string; authorizationGeneration: number; approvedBy: CheckProvenance; source: CheckSource;
}
export type CheckStatus = "draft" | "approved" | "disabled" | "revoked";
export interface CheckCatalogItem {
  checkId: string; status: CheckStatus; authorizationGeneration: number; version: CheckDefinitionVersion; approval: CheckApproval | null;
}
export interface ProjectCheckCatalogRequest { expectedProjectId: string; expectedProjectRevision: number; }
export interface ProjectCheckCatalogView {
  projectId: string; projectRevision: number; catalogRevision: number; checks: CheckCatalogItem[];
  limits: { checks: 32; versionsPerCheck: 64; historyPage: 16; definitionBytes: 8192 }; executionAvailable: false;
}
export type ProjectCheckOperation =
  | { kind: "propose"; checkId: string; expectedDefinitionRevision: number; definition: CheckDefinition }
  | { kind: "approve" | "disable" | "revoke"; checkId: string; definitionRevision: number; definitionHash: string };
export interface ProjectCheckMutationRequest extends ProjectCheckCatalogRequest {
  commandId: string; expectedCatalogRevision: number; operation: ProjectCheckOperation;
}
export interface ProjectCheckReceiptRequest { projectId: string; commandId: string; }
export interface ProjectCheckReceipt {
  commandId: string; projectId: string; checkId: string; catalogRevision: number; definitionRevision: number;
  definitionHash: string; authorizationGeneration: number; status: CheckStatus;
  operation: "propose" | "approve" | "disable" | "revoke"; source: CheckSource; duplicate: boolean; executionAvailable: false;
}
export interface ProjectCheckHistoryRequest { projectId: string; checkId: string; beforeRevision: number | null; limit: number; }
export interface ProjectCheckHistoryPage {
  projectId: string; checkId: string;
  items: { version: CheckDefinitionVersion; revoked: boolean; current: boolean }[];
  nextBeforeRevision: number | null; executionAvailable: false;
}
