import type { HistoryPreview, HistoryScope } from "./project-history";
/** Discovery reads provider history only. No execution or conversation selection authority. */
export interface ProviderHistoryProvenance {
    schemaVersion: 1;
    provider: "codex";
    nativeId: string;
    runtimeVersion: string;
    capturedResponseDigest: string;
    derivedTextHash: string;
    coverage: "textProjection";
    omissionCounts: {
        toolItems: number;
        reasoningItems: number;
        attachmentBlocks: number;
        otherItems: number;
    };
    nonAtomic: true;
}
export interface ProviderHistoryDiscoverRequest extends HistoryScope {
    archived: boolean;
    cursor: string | null;
}
export interface ProviderHistorySource {
    sourceId: string;
    nativeId: string;
    title: string | null;
    preview: string;
    cwd: string;
    createdAt: number;
    updatedAt: number;
    /** Creator version reported by the source, not the current history reader. */
    runtimeVersion: string;
    historyMode: "legacy" | "paginated";
}
export interface ProviderHistoryPage {
    projectId: string;
    projectRevision: number;
    discoveryId: string;
    archived: boolean;
    items: ProviderHistorySource[];
    nextCursor: string | null;
    coverage: "stateDatabaseOnly";
    executionAvailable: false;
}
export interface ProviderHistoryPreviewRequest extends HistoryScope {
    discoveryId: string;
    sourceId: string;
}
export interface ProviderHistoryPreview {
    discoveryId: string;
    sourceId: string;
    preview: HistoryPreview;
}
export interface ProviderHistoryApi {
    discoverProviderHistory(request: ProviderHistoryDiscoverRequest): Promise<ProviderHistoryPage>;
    previewProviderHistory(request: ProviderHistoryPreviewRequest): Promise<ProviderHistoryPreview>;
}
