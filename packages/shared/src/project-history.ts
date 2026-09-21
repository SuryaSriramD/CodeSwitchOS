import type { ProviderHistoryApi, ProviderHistoryProvenance } from "./provider-history";
import type { ContextPackage } from "./index";
/** Opaque historical text. These DTOs never carry resume or execution authority. */
export interface HistoryScope {
    expectedProjectId: string;
    expectedProjectRevision: number;
}
export type HistoryInputFormat = "text" | "codeswitchosHistoryV1";
export interface HistoryPreviewRequest extends HistoryScope {
    format: HistoryInputFormat;
    fileName: string;
    content: string;
}
export interface HistoryLimits {
    sourceBytes: 1048576;
    inputBytes: 4194304;
    documents: 64;
    sectionsPerRead: 16;
    sectionBytes: 16384;
    contextSections: 16;
    contextBytes: 262144;
    page: 16;
}
export interface HistoryContainer {
    sourceFormat: HistoryInputFormat;
    fileName: string;
    sourceHash: string;
}
export interface HistoryOrigin {
    sourceFormat: HistoryInputFormat;
    fileName: string;
    sourceHash: string;
    provider: null;
    runtimeVersion: null;
    nativeId: null;
    discovery?: ProviderHistoryProvenance;
}
export interface HistoryPreviewDocument {
    documentId: string;
    fileName: string;
    rawHash: string;
    rawBytes: number;
    sectionCount: number;
    excerpt: string;
    origin: HistoryOrigin;
    priorContainer: HistoryContainer | null;
}
export interface HistoryPreview {
    projectId: string;
    projectRevision: number;
    previewId: string;
    previewDigest: string;
    container: HistoryContainer;
    documents: HistoryPreviewDocument[];
    totalBytes: number;
    limits: HistoryLimits;
    importLabel: "importedReadOnly";
    persistenceAvailable: true;
    executionAvailable: false;
}
export interface HistoryImportRequest extends HistoryScope {
    commandId: string;
    expectedHistoryRevision: number;
    previewId: string;
    previewDigest: string;
    documentIds: string[];
}
export interface HistoryPin {
    conversationId: string;
    rawHash: string;
    sectionIndex: number;
    sectionHash: string;
}
export interface HistorySelectionRequest extends HistoryScope {
    commandId: string;
    expectedHistoryRevision: number;
    expectedSelectionRevision: number;
    pins: HistoryPin[];
}
export type HistoryMutationRequest = {
    kind: "import";
    request: HistoryImportRequest;
} | {
    kind: "selectContext";
    request: HistorySelectionRequest;
};
export interface HistoryReceiptRequest {
    projectId: string;
    mutation: HistoryMutationRequest;
}
export interface HistorySource {
    commandId: string;
    eventId: string;
    eventSequence: number;
    revision: number;
}
export interface HistoryReceipt {
    projectId: string;
    commandId: string;
    requestDigest: string;
    historyRevision: number;
    selectionRevision: number;
    operation: "import" | "selectContext";
    conversationIds: string[];
    source: HistorySource;
    container: HistoryContainer | null;
    duplicate: boolean;
    executionAvailable: false;
}
export interface HistoryConversation {
    conversationId: string;
    fileName: string;
    rawHash: string;
    rawBytes: number;
    sectionCount: number;
    origin: HistoryOrigin;
    container: HistoryContainer;
    priorContainer: HistoryContainer | null;
    importedAt: string;
    source: HistorySource;
    importLabel: "importedReadOnly";
}
export interface HistoryListRequest extends HistoryScope {
    expectedHistoryRevision: number | null;
    after: number;
    limit: number;
}
export interface HistoryPage {
    projectId: string;
    projectRevision: number;
    historyRevision: number;
    selectionRevision: number;
    items: HistoryConversation[];
    selection: HistoryPin[];
    total: number;
    nextAfter: number | null;
    limits: HistoryLimits;
    executionAvailable: false;
}
export interface HistoryReadRequest extends HistoryScope {
    conversationId: string;
    rawHash: string;
    after: number;
    limit: number;
}
export interface HistorySection {
    pin: HistoryPin;
    eventId: string;
    byteStart: number;
    byteEnd: number;
    text: string;
}
export interface HistoryReadView {
    projectId: string;
    projectRevision: number;
    historyRevision: number;
    conversation: HistoryConversation;
    sections: HistorySection[];
    nextAfter: number | null;
    executionAvailable: false;
}
export interface HistorySearchRequest extends HistoryScope {
    query: string;
    limit: number;
}
export interface HistorySearchHit {
    conversation: HistoryConversation;
    pin: HistoryPin;
    excerpt: string;
}
export interface HistorySearchView {
    projectId: string;
    projectRevision: number;
    historyRevision: number;
    hits: HistorySearchHit[];
    hasMore: boolean;
    executionAvailable: false;
}
export interface HistoryContextRequest extends HistoryScope {
    expectedSelectionRevision: number;
    maxBytes: number;
    excludedPins: HistoryPin[];
}
export interface HistoryContextPlan {
    teamId: string;
    conversationId: string;
    teamRevision: number;
    supervisorId: string;
    supervisorGeneration: number;
    approvedPlanRevision: number;
}
export interface HistoryContextView {
    projectId: string;
    projectRevision: number;
    historyRevision: number;
    selectionRevision: number;
    sections: HistorySection[];
    text: string;
    contentHash: string;
    package: ContextPackage | null;
    plan: HistoryContextPlan | null;
    unavailableReason: "noApprovedPlan" | null;
    previewOnly: true;
    executionAvailable: false;
}
export interface HistoryExportPin {
    conversationId: string;
    rawHash: string;
}
export interface HistoryExportRequest extends HistoryScope {
    records: HistoryExportPin[];
}
export interface HistoryExportView {
    projectId: string;
    projectRevision: number;
    historyRevision: number;
    fileName: string;
    format: "codeswitchos.history.v1";
    content: string;
    contentHash: string;
    documentCount: number;
    rawBytes: number;
    executionAvailable: false;
}
/** Native broker retains the opaque core preview; import null-owner retry can only acknowledge a saved exact receipt. */
export interface ProjectHistoryApi extends Partial<ProviderHistoryApi> {
    previewProjectHistory(request: HistoryPreviewRequest): Promise<HistoryPreview>;
    importProjectHistory(request: HistoryImportRequest): Promise<HistoryReceipt>;
    getProjectHistoryReceipt(request: HistoryReceiptRequest): Promise<HistoryReceipt | null>;
    getProjectHistory(request: HistoryListRequest): Promise<HistoryPage>;
    readProjectHistory(request: HistoryReadRequest): Promise<HistoryReadView>;
    searchProjectHistory(request: HistorySearchRequest): Promise<HistorySearchView>;
    selectProjectHistoryContext(request: HistorySelectionRequest): Promise<HistoryReceipt>;
    previewProjectHistoryContext(request: HistoryContextRequest): Promise<HistoryContextView>;
    exportProjectHistory(request: HistoryExportRequest): Promise<HistoryExportView>;
}
