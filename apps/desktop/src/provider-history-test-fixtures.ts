/** Synthetic protocol fixtures for frontend behavior; these are not Rust producer evidence. */
import { vi } from "vitest";
import type { ProviderHistoryPage, ProviderHistoryPreview, ProviderHistoryProvenance } from "@codeswitchos/shared";
import { apiFixture, hash, id, preview, scope } from "./project-history-test-fixtures";
export const projection = "User: original question\nAssistant: original answer\n";
export const discoveryProvenance: ProviderHistoryProvenance = {
    schemaVersion: 1, provider: "codex", nativeId: "codex-original-1", runtimeVersion: "reader-fixture-1",
    capturedResponseDigest: hash("synthetic captured RPC envelope"), derivedTextHash: hash(projection),
    coverage: "textProjection", omissionCounts: { toolItems: 2, reasoningItems: 1, attachmentBlocks: 3, otherItems: 0 }, nonAtomic: true,
};
export function discoveryPage(): ProviderHistoryPage {
    return { projectId: scope.expectedProjectId, projectRevision: scope.expectedProjectRevision, discoveryId: id(40), archived: false,
        items: [{ sourceId: id(41), nativeId: discoveryProvenance.nativeId, title: "Original source", preview: "Original question", cwd: "/projects/first", createdAt: 100, updatedAt: 200, runtimeVersion: "creator-fixture-0", historyMode: "paginated" }],
        nextCursor: null, coverage: "stateDatabaseOnly", executionAvailable: false };
}
export function discoveryPreview(): ProviderHistoryPreview {
    const fileName = "codex-history.txt", rawHash = hash(projection), rawBytes = new TextEncoder().encode(projection).length;
    const value = preview({ ...scope, format: "text", fileName, content: projection });
    value.documents = [{ documentId: id(42), fileName, rawHash, rawBytes, sectionCount: 1, excerpt: projection,
            origin: { sourceFormat: "text", fileName, sourceHash: rawHash, provider: null, runtimeVersion: null, nativeId: null, discovery: structuredClone(discoveryProvenance) }, priorContainer: null }];
    value.totalBytes = rawBytes;
    return { discoveryId: id(40), sourceId: id(41), preview: value };
}
export function discoveryApi() {
    return { ...apiFixture(), discoverProviderHistory: vi.fn().mockResolvedValue(discoveryPage()), previewProviderHistory: vi.fn().mockResolvedValue(discoveryPreview()) };
}
