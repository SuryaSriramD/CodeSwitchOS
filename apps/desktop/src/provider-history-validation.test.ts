import { describe, expect, it } from "vitest";
import { validateProviderHistoryPage, validateProviderHistoryPreview } from "./provider-history-validation";
import { validateHistoryPage, validateHistoryPreview } from "./project-history-validation";
import { conversation, id, page, scope } from "./project-history-test-fixtures";
import { discoveryPage, discoveryPreview, projection } from "./provider-history-test-fixtures";
const listRequest = { ...scope, archived: false, cursor: null };
const previewRequest = { ...scope, discoveryId: id(40), sourceId: id(41) };
const accept = (value = discoveryPreview()) => validateProviderHistoryPreview(value, previewRequest, discoveryPage().items[0]);
describe("provider history response validation", () => {
    it("accepts exact bounded source observations without conflating creator and reader versions", () => {
        expect(validateProviderHistoryPage(discoveryPage(), listRequest)).toEqual(discoveryPage());
        expect(accept().preview.documents[0].origin.discovery?.runtimeVersion).toBe("reader-fixture-1");
        expect(discoveryPage().items[0].runtimeVersion).toBe("creator-fixture-0");
    });
    it("accepts an empty terminal first page and a full bounded page", () => {
        const empty = { ...discoveryPage(), items: [] };
        expect(validateProviderHistoryPage(empty, listRequest)).toEqual(empty);
        const full = discoveryPage();
        full.items = Array.from({ length: 16 }, (_, i) => ({ ...full.items[0], sourceId: id(100 + i), nativeId: `source-${i}` }));
        expect(() => validateProviderHistoryPage({ ...empty, nextCursor: id(90) }, listRequest)).toThrow();
        validateProviderHistoryPage(full, listRequest);
        full.items.push({ ...full.items[0], sourceId: id(200), nativeId: "extra" });
        expect(() => validateProviderHistoryPage(full, listRequest)).toThrow();
    });
    it("rejects wrong project revision, query, invented coverage and executable authority", () => {
        for (const changed of [{ projectId: id(9) }, { projectRevision: 8 }, { archived: true }, { coverage: "complete" }, { executionAvailable: true }, { extra: true }]) {
            expect(() => validateProviderHistoryPage({ ...discoveryPage(), ...changed } as never, listRequest)).toThrow();
        }
    });
    it("rejects duplicate sources and opaque cursor substitution or loops", () => {
        const value = discoveryPage();
        value.items.push({ ...value.items[0], sourceId: id(50) });
        expect(() => validateProviderHistoryPage(value, listRequest)).toThrow();
        expect(() => validateProviderHistoryPage({ ...discoveryPage(), nextCursor: "/provider/path" }, listRequest)).toThrow();
        expect(() => validateProviderHistoryPage({ ...discoveryPage(), nextCursor: id(60) }, { ...listRequest, cursor: id(60) })).toThrow();
    });
    it("rejects unsafe timestamps, oversized UTF-8 labels and unsupported modes", () => {
        for (const changed of [{ updatedAt: Number.MAX_SAFE_INTEGER + 1 }, { createdAt: -1 }, { title: "雪".repeat(171) }, { nativeId: "" }, { runtimeVersion: "a".repeat(129) }, { historyMode: "unknown" }]) {
            const value = discoveryPage();
            value.items[0] = { ...value.items[0], ...changed } as never;
            expect(() => validateProviderHistoryPage(value, listRequest)).toThrow();
        }
    });
    it("aligns field-specific controls and absolute lexical folder paths with the native provider contract", () => {
        for (const changed of [{ nativeId: "source\nline" }, { runtimeVersion: "version\t1" }, { cwd: "/project\rline" }, { cwd: "relative" }, { cwd: "/projects/../other" }, { cwd: "/projects/./first" }, { cwd: "/projects//first" }, { cwd: "/projects/first/" }, { updatedAt: 99 }]) {
            const value = discoveryPage();
            Object.assign(value.items[0], changed);
            expect(() => validateProviderHistoryPage(value, listRequest)).toThrow();
        }
        const multiline = discoveryPage();
        multiline.items[0].title = "Title\nsecond line";
        multiline.items[0].preview = "Text\tvalue\r\nline";
        validateProviderHistoryPage(multiline, listRequest);
    });
    it("rejects a preview from another source, discovery page or selected project", () => {
        for (const changed of [{ sourceId: id(99) }, { discoveryId: id(99) }])
            expect(() => accept({ ...discoveryPreview(), ...changed })).toThrow();
        const wrong = discoveryPreview();
        wrong.preview.projectId = id(99);
        expect(() => accept(wrong)).toThrow();
        const wrongNative = discoveryPreview();
        wrongNative.preview.documents[0].origin.discovery!.nativeId = "other";
        expect(() => accept(wrongNative)).toThrow();
    });
    it("requires present discovery provenance and rejects extra or forged transcript authority", () => {
        const absent = discoveryPreview();
        delete absent.preview.documents[0].origin.discovery;
        expect(() => accept(absent)).toThrow();
        for (const changed of [{ nonAtomic: false }, { coverage: "fullTranscript" }, { provider: "claude" }, { schemaVersion: 2 }, { extra: true }]) {
            const value = discoveryPreview();
            Object.assign(value.preview.documents[0].origin.discovery!, changed);
            expect(() => accept(value)).toThrow();
        }
    });
    it("binds container, raw text, historical origin and derived text hashes independently of capture digest", () => {
        const value = accept();
        expect(value.preview.container.sourceHash).not.toBe(value.preview.documents[0].origin.discovery!.capturedResponseDigest);
        for (const field of ["container", "raw", "origin", "derived"] as const) {
            const changed = discoveryPreview(), document = changed.preview.documents[0];
            if (field === "container")
                changed.preview.container.sourceHash = "f".repeat(64);
            if (field === "raw")
                document.rawHash = "f".repeat(64);
            if (field === "origin")
                document.origin.sourceHash = "f".repeat(64);
            if (field === "derived")
                document.origin.discovery!.derivedTextHash = "f".repeat(64);
            expect(() => accept(changed)).toThrow();
        }
    });
    it("requires exact one-document projection without a prior portable container", () => {
        const multiple = discoveryPreview();
        multiple.preview.documents.push({ ...multiple.preview.documents[0], documentId: id(51) });
        multiple.preview.totalBytes *= 2;
        expect(() => accept(multiple)).toThrow();
        const prior = discoveryPreview();
        prior.preview.documents[0].priorContainer = prior.preview.container;
        expect(() => accept(prior)).toThrow();
    });
    it("bounds every omission count and the total without accepting missing categories", () => {
        for (const counts of [{ toolItems: -1 }, { reasoningItems: 0.5 }, { attachmentBlocks: 65536 }, { otherItems: 65537 }]) {
            const value = discoveryPreview();
            Object.assign(value.preview.documents[0].origin.discovery!.omissionCounts, counts);
            expect(() => accept(value)).toThrow();
        }
        const missing = discoveryPreview();
        delete (missing.preview.documents[0].origin.discovery!.omissionCounts as {
            toolItems?: number;
        }).toolItems;
        expect(() => accept(missing)).toThrow();
    });
    it("keeps exact file preview validation separate from native-discovered preview authority", async () => {
        await expect(validateHistoryPreview(discoveryPreview().preview, { ...scope, format: "text", fileName: "codex-history.txt", content: projection })).rejects.toThrow();
        expect(accept()).toEqual(discoveryPreview());
    });
    it("reads saved discovery provenance as historical metadata with exact imported byte relationships", () => {
        const value = discoveryPreview().preview, document = value.documents[0];
        const record = { ...conversation, fileName: document.fileName, rawHash: document.rawHash, rawBytes: document.rawBytes, origin: document.origin, container: value.container };
        const request = { ...scope, expectedHistoryRevision: null, after: 0, limit: 16 };
        validateHistoryPage({ ...page(true), items: [record] }, request);
        expect(() => validateHistoryPage({ ...page(true), items: [{ ...record, rawHash: "f".repeat(64) }] }, request)).toThrow();
        const malformed = structuredClone(record);
        (malformed.origin as {
            discovery?: unknown;
        }).discovery = null;
        expect(() => validateHistoryPage({ ...page(true), items: [malformed] }, request)).toThrow();
    });
});
