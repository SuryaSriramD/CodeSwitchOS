import type { LearningApi } from "./learning";
export * from "./learning";
/** Complete-bundle registry data only. Desired state is never invocation authority. */
export type SkillProvider = "claude" | "codex";
export type SkillRole = "supervisor" | "worker" | "conversation";
export type SkillFileClass =
  | "instruction"
  | "script"
  | "reference"
  | "asset"
  | "providerMetadata"
  | "other";
export interface SkillVersionRef {
  namespace: string;
  name: string;
  version: string;
  bundleHash: string;
}
export type SkillDependency =
  | { kind: "skill"; reference: SkillVersionRef }
  | { kind: "tool"; name: string; constraint: string }
  | { kind: "runtime"; provider: SkillProvider; constraint: string }
  | { kind: "authenticatedMcp"; server: string; capabilities: string[] };
export interface SkillSidecar {
  namespace: string;
  name: string;
  version: string;
  origin: string;
  license: string;
  entrypoints: string[];
  dependencies: SkillDependency[];
  declaredPermissions: string[];
  nativeOnly: SkillProvider | null;
  overlayBase: SkillVersionRef | null;
}
export interface SkillScope {
  expectedProjectId: string;
  expectedProjectRevision: number;
}
export interface SkillTarget {
  provider: SkillProvider;
  role: SkillRole;
}
export interface SkillInert {
  effectiveEnabled: false;
  executionAvailable: false;
}
export interface SkillFileView {
  path: string;
  class: SkillFileClass;
  mode: number;
  bytes: number;
  sha256: string;
}
export interface SkillPreview extends SkillInert {
  projectId: string;
  projectRevision: number;
  previewId: string;
  inputHash: string;
  reference: SkillVersionRef;
  sidecar: SkillSidecar;
  files: SkillFileView[];
  rawBytes: number;
  quarantine: true;
}
export interface SkillPreviewRequest {
  scope: SkillScope;
  content: string;
}
export interface SkillImportRequest {
  commandId: string;
  scope: SkillScope;
  expectedRegistryRevision: number;
  previewId: string;
  inputHash: string;
  reference: SkillVersionRef;
}
export interface SkillScopeRequest {
  commandId: string;
  scope: SkillScope;
  expectedRegistryRevision: number;
  reference: SkillVersionRef;
  target: SkillTarget;
  inspectionDigest: string;
  desiredEnabled: boolean;
}
export type SkillMutation =
  | { kind: "import"; request: SkillImportRequest }
  | { kind: "scopeApproval"; request: SkillScopeRequest };
export interface SkillSource {
  commandId: string;
  eventId: string;
  eventSequence: number;
  revision: number;
}
export interface SkillReceipt extends SkillInert {
  projectId: string;
  commandId: string;
  registryRevision: number;
  mutation: SkillMutation;
  source: SkillSource;
  coreInstance: string;
  coreGeneration: number;
  duplicate: boolean;
}
export interface SkillReceiptRequest {
  projectId: string;
  commandId: string;
  mutation: SkillMutation;
}
export interface SkillApproval extends SkillInert {
  reference: SkillVersionRef;
  target: SkillTarget;
  desiredEnabled: boolean;
  inspectionDigest: string;
  generation: number;
  commandId: string;
  coreInstance: string;
  coreGeneration: number;
}
export interface SkillSummary extends SkillInert {
  reference: SkillVersionRef;
  sidecar: SkillSidecar;
  fileCount: number;
  rawBytes: number;
  importSource: SkillSource;
  quarantine: true;
}
export interface SkillRegistryPage extends SkillInert {
  projectId: string;
  registryRevision: number;
  total: number;
  items: SkillSummary[];
  approvals: SkillApproval[];
  nextAfter: number | null;
}
export interface SkillListRequest {
  scope: SkillScope;
  expectedRegistryRevision: number | null;
  after: number;
  limit: number;
}
export interface SkillFact {
  basis: "declared" | "inspected" | "unverified";
  code: string;
  bundleHash: string;
  detail: string;
}
export interface SkillInspection extends SkillInert {
  reference: SkillVersionRef;
  target: SkillTarget;
  registryRevision: number;
  facts: SkillFact[];
  resolvedDependencies: SkillVersionRef[];
  blockers: string[];
  graphNodes: number;
  graphEdges: number;
  compatibility: "unverified" | "nativeTargetUnavailable";
  inspectionDigest: string;
}
export interface SkillInspectionRequest {
  scope: SkillScope;
  reference: SkillVersionRef;
  target: SkillTarget;
  expectedRegistryRevision: number;
}
export interface SkillSaveRequest {
  saveRequestId: string;
  scope: SkillScope;
  reference: SkillVersionRef;
  expectedRegistryRevision: number;
}
export interface SkillSaveReceipt extends SkillInert {
  request: SkillSaveRequest;
  stage: "prepared" | "writeClaimed" | "cancelled" | "saved" | "recoveryRequired";
  contentHash: string;
  fileCount: number;
  rawBytes: number;
  contentBytes: number;
  fileName: string | null;
  writtenBytes: number;
  receiptRevision: number;
}
export interface SkillSaveView {
  request: SkillSaveRequest;
  receipt: SkillSaveReceipt | null;
  activity: "preparing" | "chooser" | "writing" | "recoveryRequired" | "none";
}
export interface SkillDirectoryClass { path: string; class: SkillFileClass }
export interface SkillDirectorySelection extends SkillInert {
  projectId: string;
  projectRevision: number;
  captureId: string;
  captureDigest: string;
  files: SkillFileView[];
  rawBytes: number;
  nonAtomic: true;
}
export interface SkillDirectoryChooseRequest { scope: SkillScope }
export interface SkillDirectoryPreviewRequest {
  scope: SkillScope;
  captureId: string;
  captureDigest: string;
  sidecar: SkillSidecar;
  classes: SkillDirectoryClass[];
}
export interface SkillDirectoryApi {
  chooseSkillDirectory(request: SkillDirectoryChooseRequest): Promise<SkillDirectorySelection | null>;
  previewSkillDirectory(request: SkillDirectoryPreviewRequest): Promise<SkillPreview>;
}
export interface SkillSaveHistoryCursor { projectId: string; afterSequence: string; throughSequence: string }
export interface SkillSaveHistoryRequest { projectId: string; cursor: SkillSaveHistoryCursor | null }
export interface SkillSaveHistoryEntry { eventSequence: string; receipt: SkillSaveReceipt | null; unavailable: boolean }
export interface SkillSaveHistoryPage {
  projectId: string; throughSequence: string; nextCursor: SkillSaveHistoryCursor | null;
  entries: SkillSaveHistoryEntry[]; complete: false; executionAvailable: false;
}
export interface SkillsHubApi extends LearningApi, Partial<SkillDirectoryApi> {
  previewSkillBundle(request: SkillPreviewRequest): Promise<SkillPreview>;
  importSkillBundle(request: SkillImportRequest): Promise<SkillReceipt>;
  getSkills(request: SkillListRequest): Promise<SkillRegistryPage>;
  inspectSkill(request: SkillInspectionRequest): Promise<SkillInspection>;
  changeSkillScope(request: SkillScopeRequest): Promise<SkillReceipt>;
  getSkillReceipt(request: SkillReceiptRequest): Promise<SkillReceipt | null>;
  saveSkillBundle(request: SkillSaveRequest): Promise<SkillSaveView>;
  inspectSkillBundleSave(request: SkillSaveRequest): Promise<SkillSaveView>;
  getSkillSaveHistory(request: SkillSaveHistoryRequest): Promise<SkillSaveHistoryPage>;
  inspectSkillSaveHistory(request: SkillSaveRequest): Promise<SkillSaveReceipt | null>;
}
