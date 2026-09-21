import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import type { HistoryPage, HistoryReceipt } from "@codeswitchos/shared";
import { discoveryApi, discoveryPage, discoveryPreview, projection } from "./provider-history-test-fixtures";
import { ProjectHistory } from "./ProjectHistory";
import { apiFixture, container, content, deferred, hash, id, origin, page, preview, project, receipt, section, selectedFile, snapshot } from "./project-history-test-fixtures";
async function refresh() { fireEvent.click(screen.getByRole("button", { name: "Refresh saved history" })); await waitFor(() => expect(screen.getByRole("button", { name: "Refresh saved history" })).toBeEnabled()); }
async function previewFile() { fireEvent.change(screen.getByLabelText("Choose history file"), { target: { files: [selectedFile()] } }); fireEvent.click(screen.getByRole("button", { name: "Preview selected file" })); await screen.findByText(/1 documents ·/); fireEvent.click(within(screen.getByRole("region", { name: "History import preview" })).getByRole("checkbox", { name: "notes.txt" })); }
async function beginImport() { await refresh(); await previewFile(); fireEvent.click(screen.getByRole("button", { name: "Import selected documents" })); }
describe("selected history journey", () => {
    it("does not read files or invoke import/context on navigation", () => { const api = apiFixture(); render(<ProjectHistory api={api} snapshot={snapshot()}/>); expect(api.getProjectHistory).not.toHaveBeenCalled(); expect(api.previewProjectHistory).not.toHaveBeenCalled(); expect(api.importProjectHistory).not.toHaveBeenCalled(); expect(api.previewProjectHistoryContext).not.toHaveBeenCalled(); const file = selectedFile(); fireEvent.change(screen.getByLabelText("Choose history file"), { target: { files: [file] } }); expect(file.arrayBuffer).not.toHaveBeenCalled(); });
    it("requires explicit preview, document selection and import, without automatic context inclusion", async () => { const api = apiFixture(); render(<ProjectHistory api={api} snapshot={snapshot()}/>); await beginImport(); await waitFor(() => expect(api.importProjectHistory).toHaveBeenCalledOnce()); expect(api.previewProjectHistory.mock.calls[0][0].content).toBe(content); expect(api.importProjectHistory.mock.calls[0][0]).toMatchObject({ expectedProjectId: project.id, expectedProjectRevision: 7, expectedHistoryRevision: 0, documentIds: [id(2)] }); expect(api.selectProjectHistoryContext).not.toHaveBeenCalled(); expect(api.previewProjectHistoryContext).not.toHaveBeenCalled(); });
    it("previews a portable multi-document file and imports only the explicitly selected document", async () => {
        const api = apiFixture();
        api.previewProjectHistory.mockImplementation(async (request) => { const first = preview(request); return { ...first, documents: [{ ...first.documents[0], priorContainer: container }, { ...first.documents[0], documentId: id(22), fileName: "other.txt", rawHash: hash("Other"), rawBytes: 5, excerpt: "Other", priorContainer: container }], totalBytes: first.totalBytes + 5 }; });
        render(<ProjectHistory api={api} snapshot={snapshot()}/>);
        await refresh();
        fireEvent.change(screen.getByLabelText("History file format"), { target: { value: "codeswitchosHistoryV1" } });
        const portableContent = JSON.stringify({ format: "codeswitchos.history.v1", documents: [{ fileName: "notes.txt", rawHash: hash(content), text: content, origin, container }, { fileName: "other.txt", rawHash: hash("Other"), text: "Other", origin, container }] });
        const file = selectedFile(portableContent);
        api.importProjectHistory.mockImplementation(async (request) => ({ ...receipt({ kind: "import", request }), conversationIds: request.documentIds, container: { sourceFormat: "codeswitchosHistoryV1", fileName: "notes.txt", sourceHash: hash(portableContent) } }));
        fireEvent.change(screen.getByLabelText("Choose history file"), { target: { files: [file] } });
        fireEvent.click(screen.getByRole("button", { name: "Preview selected file" }));
        fireEvent.click(await screen.findByRole("checkbox", { name: "other.txt" }));
        fireEvent.click(screen.getByRole("button", { name: "Import selected documents" }));
        await waitFor(() => expect(api.importProjectHistory).toHaveBeenCalledOnce());
        expect(api.previewProjectHistory.mock.calls[0][0].format).toBe("codeswitchosHistoryV1");
        expect(api.importProjectHistory.mock.calls[0][0].documentIds).toEqual([id(22)]);
        await screen.findByText(/Saved import for First/);
    });
    it("retains original unresolved command across navigation and reconciles from another project", async () => { const api = apiFixture(); api.importProjectHistory.mockRejectedValue("lost reply"); const view = render(<ProjectHistory api={api} snapshot={snapshot()}/>); await beginImport(); await screen.findByRole("alert"); const original = api.importProjectHistory.mock.calls[0][0]; view.rerender(<ProjectHistory api={api} snapshot={snapshot({ ...project, id: id(9), name: "Second" }, 8)}/>); expect(screen.getByRole("region", { name: "Pending history command" })).toHaveTextContent("First"); api.getProjectHistoryReceipt.mockResolvedValue(receipt({ kind: "import", request: original })); fireEvent.click(screen.getByRole("button", { name: "Check saved history outcome" })); await waitFor(() => expect(screen.queryByRole("region", { name: "Pending history command" })).not.toBeInTheDocument()); expect(api.getProjectHistoryReceipt).toHaveBeenCalledWith({ projectId: project.id, mutation: { kind: "import", request: original } }); expect(api.importProjectHistory).toHaveBeenCalledOnce(); expect(screen.getByText(/Saved import for First/)).toBeInTheDocument(); });
    it("checks absence after terminal attempt before retrying the same immutable request", async () => { const api = apiFixture(); api.importProjectHistory.mockRejectedValueOnce("unavailable"); render(<ProjectHistory api={api} snapshot={snapshot()}/>); await beginImport(); await screen.findByRole("alert"); expect(screen.queryByRole("button", { name: "Retry exact history request" })).not.toBeInTheDocument(); fireEvent.click(screen.getByRole("button", { name: "Check saved history outcome" })); fireEvent.click(await screen.findByRole("button", { name: "Retry exact history request" })); await waitFor(() => expect(api.importProjectHistory).toHaveBeenCalledTimes(2)); expect(api.importProjectHistory.mock.calls[1][0]).toEqual(api.importProjectHistory.mock.calls[0][0]); });
    it.each(["success", "failure"] as const)("retains single-flight mutation through remount and late %s", async (outcome) => { const api = apiFixture(), pending = deferred<HistoryReceipt>(); api.importProjectHistory.mockReturnValue(pending.promise); const old = render(<ProjectHistory api={api} snapshot={snapshot()}/>); await beginImport(); const request = api.importProjectHistory.mock.calls[0][0]; old.unmount(); render(<ProjectHistory api={api} snapshot={snapshot()}/>); expect(screen.getByRole("button", { name: "Check saved history outcome" })).toBeEnabled(); await act(async () => { if (outcome === "success")
        pending.resolve(receipt({ kind: "import", request }));
    else
        pending.reject("lost"); }); await waitFor(() => expect(screen.getByRole("button", { name: "Refresh saved history" })).toBeEnabled()); expect(api.importProjectHistory).toHaveBeenCalledOnce(); if (outcome === "failure")
        expect(screen.getByRole("button", { name: "Check saved history outcome" })).toBeEnabled(); });
    it("drops late list replies after project switching and API replacement", async () => { const api = apiFixture(), pending = deferred<HistoryPage>(); api.getProjectHistory.mockReturnValue(pending.promise); const ui = render(<ProjectHistory api={api} snapshot={snapshot()}/>); fireEvent.click(screen.getByRole("button", { name: "Refresh saved history" })); const next = apiFixture(); next.getProjectHistory.mockResolvedValue({ ...page(), projectId: id(9), projectRevision: 8 }); ui.rerender(<ProjectHistory api={next} snapshot={snapshot({ ...project, id: id(9), name: "Second" }, 8)}/>); await refresh(); await act(async () => pending.resolve(page(true))); expect(screen.queryByRole("button", { name: "Read notes.txt" })).not.toBeInTheDocument(); expect(screen.getByText("No selected history has been imported.")).toBeInTheDocument(); });
    it("keeps last validated readable text when a later read fails", async () => { const api = apiFixture(); api.getProjectHistory.mockResolvedValue(page(true)); render(<ProjectHistory api={api} snapshot={snapshot()}/>); await refresh(); fireEvent.click(screen.getByRole("button", { name: "Read notes.txt" })); await screen.findByRole("region", { name: "Read imported history" }); api.readProjectHistory.mockRejectedValue("temporary read failure"); fireEvent.click(screen.getByRole("button", { name: "Read notes.txt" })); await screen.findByRole("alert"); expect(within(screen.getByRole("region", { name: "Read imported history" })).getByText(content, { normalizer: text => text })).toBeInTheDocument(); expect(document.querySelector("instruction")).toBeNull(); });
    it("saves exact section pins separately and never compiles automatically", async () => { const api = apiFixture(); api.getProjectHistory.mockResolvedValue(page(true)); render(<ProjectHistory api={api} snapshot={snapshot()}/>); await refresh(); fireEvent.click(screen.getByRole("button", { name: "Read notes.txt" })); fireEvent.click(await screen.findByRole("checkbox", { name: "Select this exact section for context" })); expect(api.selectProjectHistoryContext).not.toHaveBeenCalled(); fireEvent.click(screen.getByRole("button", { name: "Save context selection" })); await waitFor(() => expect(api.selectProjectHistoryContext).toHaveBeenCalledOnce()); expect(api.selectProjectHistoryContext.mock.calls[0][0]).toMatchObject({ expectedHistoryRevision: 1, expectedSelectionRevision: 0, pins: [section.pin] }); expect(api.previewProjectHistoryContext).not.toHaveBeenCalled(); });
    it("allows clearing a saved selection after more than 127 mutations", async () => { const api = apiFixture(); api.getProjectHistory.mockResolvedValue({ ...page(true, true), historyRevision: 200, selectionRevision: 199 }); render(<ProjectHistory api={api} snapshot={snapshot()}/>); await refresh(); fireEvent.click(screen.getByRole("button", { name: "Clear draft selection" })); fireEvent.click(screen.getByRole("button", { name: "Save context selection" })); await waitFor(() => expect(api.selectProjectHistoryContext).toHaveBeenCalledOnce()); expect(api.selectProjectHistoryContext.mock.calls[0][0]).toMatchObject({ expectedHistoryRevision: 200, expectedSelectionRevision: 199, pins: [] }); });
    it("keeps original export scope while the save panel is pending across navigation", async () => { const api = apiFixture(), save = deferred<Awaited<ReturnType<typeof api.saveProjectHistoryExport>>>(); api.getProjectHistory.mockResolvedValue(page(true)); api.saveProjectHistoryExport.mockReturnValue(save.promise); const ui = render(<ProjectHistory api={api} snapshot={snapshot()}/>); await refresh(); fireEvent.click(screen.getByRole("checkbox", { name: "Export notes.txt" })); fireEvent.click(screen.getByRole("button", { name: "Save portable history (1)" })); const request = api.saveProjectHistoryExport.mock.calls[0][0]; ui.rerender(<ProjectHistory api={api} snapshot={snapshot({ ...project, id: id(9), name: "Second" }, 8)}/>); expect(screen.getByText(/Save dialog open for First/)).toBeInTheDocument(); await act(async () => save.resolve({ status: "cancelled", projectId: project.id, projectRevision: 7, historyRevision: 1, fileName: "history.json", contentHash: "c".repeat(64), documentCount: 1, rawBytes: 20, writtenBytes: 0, executionAvailable: false })); expect(screen.getByText(/save cancelled · First/)).toBeInTheDocument(); expect(request).toMatchObject({ expectedProjectId: project.id, expectedProjectRevision: 7 }); expect(api.saveProjectHistoryExport).toHaveBeenCalledOnce(); });
    it("preserves the previous page after rejecting a malformed refresh", async () => { const api = apiFixture(); api.getProjectHistory.mockResolvedValue(page(true)); render(<ProjectHistory api={api} snapshot={snapshot()}/>); await refresh(); api.getProjectHistory.mockResolvedValue({ ...page(true), items: [] }); await refresh(); await screen.findByRole("alert"); expect(screen.getByRole("button", { name: "Read notes.txt" })).toBeInTheDocument(); expect(screen.getByText(/refresh required before changes/)).toBeInTheDocument(); });
    it("keeps browser preview inert", () => { const api = { ...apiFixture(), transport: "browser-preview" as const }; render(<ProjectHistory api={api} snapshot={snapshot()}/>); expect(screen.getByRole("button", { name: "Refresh saved history" })).toBeDisabled(); expect(screen.queryByLabelText("Choose history file")).not.toBeInTheDocument(); expect(api.getProjectHistory).not.toHaveBeenCalled(); });
});
describe("discovered history import journey", () => {
    async function discoverAndPreview() {
        fireEvent.click(screen.getByRole("button", { name: "Find Codex sources" }));
        fireEvent.click(await screen.findByRole("button", { name: "Choose conversation codex-original-1" }));
        fireEvent.click(screen.getByRole("button", { name: "Preview chosen conversation" }));
        await screen.findByRole("region", { name: "History import preview" });
    }
    it("connects explicit discovery to selected-document import and saved read without implicit context", async () => {
        const api = discoveryApi(), discovered = discoveryPreview().preview, document = discovered.documents[0];
        api.importProjectHistory.mockImplementation(async (request) => ({ ...receipt({ kind: "import", request }), container: discovered.container }));
        render(<ProjectHistory api={api} snapshot={snapshot()}/>);
        expect(api.discoverProviderHistory).not.toHaveBeenCalled();
        await discoverAndPreview();
        expect(api.previewProjectHistory).not.toHaveBeenCalled();
        expect(api.importProjectHistory).not.toHaveBeenCalled();
        expect(screen.getByRole("checkbox", { name: "codex-history.txt" })).not.toBeChecked();
        expect(screen.getByRole("button", { name: "Import selected documents" })).toBeDisabled();
        expect(screen.getByRole("region", { name: "Provider text projection provenance" })).toHaveTextContent("Tool items (2)");
        expect(screen.getByRole("region", { name: "Provider text projection provenance" })).toHaveTextContent("not a complete provider transcript");
        fireEvent.click(screen.getByRole("checkbox", { name: "codex-history.txt" }));
        await refresh();
        fireEvent.click(screen.getByRole("button", { name: "Import selected documents" }));
        await screen.findByText(/Saved import for First/);
        expect(api.importProjectHistory).toHaveBeenCalledWith({ ...scopeFromSnapshot(), commandId: expect.any(String), expectedHistoryRevision: 0, previewId: discovered.previewId, previewDigest: discovered.previewDigest, documentIds: [document.documentId] });
        expect(api.selectProjectHistoryContext).not.toHaveBeenCalled();
        expect(api.previewProjectHistoryContext).not.toHaveBeenCalled();
        const saved = { ...page(true).items[0], fileName: document.fileName, rawHash: document.rawHash, rawBytes: document.rawBytes, origin: document.origin, container: discovered.container };
        api.getProjectHistory.mockResolvedValue({ ...page(true), items: [saved] });
        api.readProjectHistory.mockResolvedValue({ projectId: project.id, projectRevision: 7, historyRevision: 1, conversation: saved, sections: [{ ...section, pin: { ...section.pin, rawHash: saved.rawHash, sectionHash: hash(projection) }, byteStart: 0, byteEnd: document.rawBytes, text: projection }], nextAfter: null, executionAvailable: false });
        await refresh();
        fireEvent.click(screen.getByRole("button", { name: "Read codex-history.txt" }));
        const read = await screen.findByRole("region", { name: "Read imported history" });
        expect(within(read).getByText(projection, { normalizer: text => text })).toBeInTheDocument();
        expect(api.importProjectHistory).toHaveBeenCalledOnce();
    });
    function scopeFromSnapshot() { return { expectedProjectId: project.id, expectedProjectRevision: 7 }; }
    it("invalidates the previous import preview when a different provider source is chosen", async () => {
        const api = discoveryApi(), sources = discoveryPage();
        sources.items.push({ ...sources.items[0], sourceId: id(60), nativeId: "codex-second" });
        api.discoverProviderHistory.mockResolvedValue(sources);
        render(<ProjectHistory api={api} snapshot={snapshot()}/>);
        await discoverAndPreview();
        fireEvent.click(screen.getByRole("checkbox", { name: "codex-history.txt" }));
        fireEvent.click(screen.getByRole("button", { name: "Choose conversation codex-second" }));
        expect(screen.queryByRole("region", { name: "History import preview" })).not.toBeInTheDocument();
        expect(api.previewProviderHistory).toHaveBeenCalledOnce();
        expect(api.importProjectHistory).not.toHaveBeenCalled();
    });
    it("recovers a never-settling import from another project while keeping new mutations bounded", async () => {
        const api = discoveryApi(), original = deferred<HistoryReceipt>();
        api.importProjectHistory.mockReturnValue(original.promise);
        const ui = render(<ProjectHistory api={api} snapshot={snapshot()}/>);
        await beginImport();
        const request = api.importProjectHistory.mock.calls[0][0];
        ui.rerender(<ProjectHistory api={api} snapshot={snapshot({ ...project, id: id(9), name: "Second" }, 8)}/>);
        api.getProjectHistoryReceipt.mockResolvedValue(receipt({ kind: "import", request }));
        fireEvent.click(screen.getByRole("button", { name: "Check saved history outcome" }));
        await screen.findByText(/The saved outcome is known/);
        expect(screen.queryByRole("region", { name: "Pending history command" })).not.toBeInTheDocument();
        expect(api.getProjectHistoryReceipt).toHaveBeenCalledWith({ projectId: project.id, mutation: { kind: "import", request } });
        expect(screen.getByRole("button", { name: "Refresh saved history" })).toBeEnabled();
        expect(api.importProjectHistory).toHaveBeenCalledOnce();
    });
    it.each(["success", "failure"] as const)("preserves a newer prepared preview after recovered import then late original %s", async (outcome) => {
        const api = discoveryApi(), original = deferred<HistoryReceipt>();
        api.importProjectHistory.mockReturnValue(original.promise);
        render(<ProjectHistory api={api} snapshot={snapshot()}/>);
        await beginImport();
        const request = api.importProjectHistory.mock.calls[0][0];
        api.getProjectHistoryReceipt.mockResolvedValue(receipt({ kind: "import", request }));
        fireEvent.click(screen.getByRole("button", { name: "Check saved history outcome" }));
        await screen.findByText(/The saved outcome is known/);
        await discoverAndPreview();
        fireEvent.click(screen.getByRole("checkbox", { name: "codex-history.txt" }));
        expect(screen.getByRole("button", { name: "Import selected documents" })).toBeDisabled();
        await act(async () => { if (outcome === "success")
            original.resolve(receipt({ kind: "import", request }));
        else
            original.reject("late rejected reply"); });
        expect(screen.getByRole("checkbox", { name: "codex-history.txt" })).toBeChecked();
        expect(screen.queryByRole("alert")).not.toBeInTheDocument();
        expect(api.importProjectHistory).toHaveBeenCalledOnce();
    });
    it("keeps a newer pending preview live when a recovered original import finally settles", async () => {
        const api = discoveryApi(), original = deferred<HistoryReceipt>(), prepared = deferred<ReturnType<typeof discoveryPreview>>();
        api.importProjectHistory.mockReturnValue(original.promise);
        render(<ProjectHistory api={api} snapshot={snapshot()}/>);
        await beginImport();
        const request = api.importProjectHistory.mock.calls[0][0];
        api.getProjectHistoryReceipt.mockResolvedValue(receipt({ kind: "import", request }));
        fireEvent.click(screen.getByRole("button", { name: "Check saved history outcome" }));
        await screen.findByText(/The saved outcome is known/);
        api.previewProviderHistory.mockReturnValue(prepared.promise);
        fireEvent.click(screen.getByRole("button", { name: "Find Codex sources" }));
        fireEvent.click(await screen.findByRole("button", { name: "Choose conversation codex-original-1" }));
        fireEvent.click(screen.getByRole("button", { name: "Preview chosen conversation" }));
        await act(async () => original.reject("late"));
        await act(async () => prepared.resolve(discoveryPreview()));
        expect(screen.getByRole("checkbox", { name: "codex-history.txt" })).not.toBeChecked();
    });
});
