import { describe, expect, it } from "vitest";
import type { HistoryImportRequest, HistoryListRequest, HistoryPage, HistoryReadRequest, HistoryReadView, HistoryReceipt, ProviderHistoryDiscoverRequest, ProviderHistoryPage, ProviderHistoryPreview, ProviderHistoryPreviewRequest } from "@codeswitchos/shared";
import wire from "./__fixtures__/provider-history-desktop-wire.json";
import { validateProviderHistoryPage, validateProviderHistoryPreview } from "./provider-history-validation";
import { historySha256, validateHistoryPage, validateHistoryRead, validateHistoryReceipt } from "./project-history-validation";
// Root supplies only the unchanged output of the real native encrypted fixture producer.
// These casts form an untrusted JSON boundary; every consumed response is decoded below.
const fixture = wire as {
    discoveryRequest: ProviderHistoryDiscoverRequest;
    discovery: ProviderHistoryPage;
    previewRequest: ProviderHistoryPreviewRequest;
    preview: ProviderHistoryPreview;
    importRequest: HistoryImportRequest;
    receipt: HistoryReceipt;
    listRequest: HistoryListRequest;
    page: HistoryPage;
    readRequest: HistoryReadRequest;
    read: HistoryReadView;
};
describe("actual native provider history wire", () => {
    it("decodes the original native discovery and exact chosen preview without source substitution", () => {
        const page = validateProviderHistoryPage(fixture.discovery, fixture.discoveryRequest);
        const source = page.items.find(item => item.sourceId === fixture.previewRequest.sourceId);
        expect(source).toBeDefined();
        expect(fixture.previewRequest.discoveryId).toBe(page.discoveryId);
        const result = validateProviderHistoryPreview(fixture.preview, fixture.previewRequest, source!);
        expect(result.preview.documents).toHaveLength(1);
        const provenance = result.preview.documents[0].origin.discovery!;
        expect(provenance.coverage).toBe("textProjection");
        expect(provenance.nonAtomic).toBe(true);
        expect(result.preview.executionAvailable).toBe(false);
        expect(page.executionAvailable).toBe(false);
    });
    it("binds original import ACK to saved projection and preserves empty context selection", () => {
        const receipt = validateHistoryReceipt(fixture.receipt, { kind: "import", request: fixture.importRequest });
        const page = validateHistoryPage(fixture.page, fixture.listRequest);
        expect(fixture.importRequest.previewId).toBe(fixture.preview.preview.previewId);
        expect(fixture.importRequest.previewDigest).toBe(fixture.preview.preview.previewDigest);
        expect(fixture.importRequest.documentIds).toEqual(fixture.preview.preview.documents.map(document => document.documentId));
        expect(receipt.container).toEqual(fixture.preview.preview.container);
        expect(page.items.map(item => item.conversationId)).toEqual(receipt.conversationIds);
        expect(page.items[0].origin).toEqual(fixture.preview.preview.documents[0].origin);
        expect(page.selection).toEqual([]);
        expect(page.selectionRevision).toBe(0);
        expect(receipt.executionAvailable).toBe(false);
    });
    it("validates original persisted read bytes and their separate capture and derived identities", async () => {
        const read = await validateHistoryRead(fixture.read, fixture.readRequest);
        expect(read.sections.length).toBeGreaterThan(0);
        expect(read.nextAfter).toBeNull();
        const text = read.sections.map(section => section.text).join("");
        const derived = await historySha256(text), provenance = read.conversation.origin.discovery!;
        expect(provenance.derivedTextHash).toBe(derived);
        expect(read.conversation.rawHash).toBe(derived);
        expect(read.conversation.origin.sourceHash).toBe(derived);
        expect(provenance.capturedResponseDigest).not.toBe(derived);
        expect(read.executionAvailable).toBe(false);
    });
});
