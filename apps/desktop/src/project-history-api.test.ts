import { describe, expect, it, vi } from "vitest";
import { createProjectHistoryApi } from "./project-history-api";
import { readSelectedHistoryFile, historyFileName } from "./project-history-file";
import { selectedFile } from "./project-history-test-fixtures";
const methods = [
    ["discoverProviderHistory", "discover_provider_history"], ["previewProviderHistory", "preview_provider_history"],
    ["previewProjectHistory", "preview_project_history"], ["importProjectHistory", "import_project_history"],
    ["getProjectHistoryReceipt", "get_project_history_receipt"], ["getProjectHistory", "get_project_history"],
    ["readProjectHistory", "read_project_history"], ["searchProjectHistory", "search_project_history"],
    ["selectProjectHistoryContext", "select_project_history_context"], ["previewProjectHistoryContext", "preview_project_history_context"],
    ["exportProjectHistory", "export_project_history"], ["saveProjectHistoryExport", "save_project_history_export"],
] as const;
describe("selected history file and IPC", () => {
    it("maps all explicit native calls with their exact request and no startup calls", async () => {
        const invoke = vi.fn().mockResolvedValue({});
        const api = createProjectHistoryApi(invoke);
        expect(invoke).not.toHaveBeenCalled();
        for (const [method, command] of methods) {
            const request = { original: method };
            await (api[method] as (request: unknown) => Promise<unknown>)(request);
            expect(invoke).toHaveBeenLastCalledWith(command, { request });
        }
    });
    it("rejects every browser history operation without native effects", async () => { const api = createProjectHistoryApi(null); for (const [method] of methods)
        await expect((api[method] as (request: unknown) => Promise<unknown>)({})).rejects.toThrow("native desktop"); });
    it.each(["\ufeffBOM\r\n雪", "line1\r\nline2\n", "🙂é雪"])("preserves the selected UTF-8 bytes exactly: %s", async (text) => { expect(await readSelectedHistoryFile(selectedFile(text), "text")).toBe(text); });
    it("rejects oversized files before reading and rejects malformed UTF-8", async () => {
        const arrayBuffer = vi.fn();
        await expect(readSelectedHistoryFile({ name: "notes.txt", size: 1048577, arrayBuffer }, "text")).rejects.toThrow("1 MiB");
        expect(arrayBuffer).not.toHaveBeenCalled();
        await expect(readSelectedHistoryFile({ name: "bad.txt", size: 2, arrayBuffer: async () => new Uint8Array([0xc3, 0x28]).buffer }, "text")).rejects.toThrow("UTF-8");
    });
    it("rejects changed size and all control/path file names", async () => { await expect(readSelectedHistoryFile({ name: "notes.txt", size: 7, arrayBuffer: async () => new ArrayBuffer(3) }, "text")).rejects.toThrow("changed"); for (const name of ["../x", "a/b", "a\\b", "\u0085bad", ""])
        expect(historyFileName(name)).toBe(false); });
});
