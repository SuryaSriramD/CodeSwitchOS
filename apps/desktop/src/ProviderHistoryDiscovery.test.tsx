import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import type { ProviderHistoryPage, ProviderHistoryPreview } from "@codeswitchos/shared";
import { ProviderHistoryDiscovery } from "./ProviderHistoryDiscovery";
import { apiFixture, deferred, id, scope } from "./project-history-test-fixtures";
import { discoveryApi, discoveryPage, discoveryPreview } from "./provider-history-test-fixtures";
async function find() {
    fireEvent.click(screen.getByRole("button", { name: "Find Codex sources" }));
    await screen.findByRole("button", { name: "Choose conversation codex-original-1" });
    await waitFor(() => expect(screen.getByRole("button", { name: "Find Codex sources" })).toBeEnabled());
}
function callbacks() { return { onInvalidatePreview: vi.fn(), onPreview: vi.fn() }; }
describe("explicit provider discovery", () => {
    it("does nothing on mount and requires independent find, choose and preview actions", async () => {
        const api = discoveryApi(), cb = callbacks();
        render(<ProviderHistoryDiscovery api={api} scope={scope} disabled={false} {...cb}/>);
        expect(api.discoverProviderHistory).not.toHaveBeenCalled();
        expect(api.previewProviderHistory).not.toHaveBeenCalled();
        await find();
        expect(api.discoverProviderHistory).toHaveBeenCalledWith({ ...scope, archived: false, cursor: null });
        const choose = screen.getByRole("button", { name: "Choose conversation codex-original-1" });
        expect(choose).toHaveAttribute("aria-pressed", "false");
        expect(screen.getByRole("button", { name: "Preview chosen conversation" })).toBeDisabled();
        fireEvent.click(choose);
        expect(api.previewProviderHistory).not.toHaveBeenCalled();
        fireEvent.click(screen.getByRole("button", { name: "Preview chosen conversation" }));
        await waitFor(() => expect(cb.onPreview).toHaveBeenCalledWith(discoveryPreview().preview));
        expect(api.previewProviderHistory).toHaveBeenCalledWith({ ...scope, discoveryId: id(40), sourceId: id(41) });
        expect(api.importProjectHistory).not.toHaveBeenCalled();
    });
    it("changes archived query only explicitly and clears old selection before a new find", async () => {
        const api = discoveryApi(), cb = callbacks();
        render(<ProviderHistoryDiscovery api={api} scope={scope} disabled={false} {...cb}/>);
        await find();
        fireEvent.click(screen.getByRole("button", { name: "Choose conversation codex-original-1" }));
        fireEvent.click(screen.getByRole("checkbox", { name: "Find archived conversations" }));
        expect(screen.queryByRole("button", { name: "Preview chosen conversation" })).not.toBeInTheDocument();
        expect(api.discoverProviderHistory).toHaveBeenCalledOnce();
        api.discoverProviderHistory.mockResolvedValue({ ...discoveryPage(), archived: true });
        await find();
        expect(api.discoverProviderHistory).toHaveBeenLastCalledWith({ ...scope, archived: true, cursor: null });
        expect(screen.getByRole("button", { name: "Preview chosen conversation" })).toBeDisabled();
    });
    it("uses only the opaque next cursor and binds the chosen source to its returned page", async () => {
        const api = discoveryApi(), cb = callbacks();
        api.discoverProviderHistory.mockResolvedValueOnce({ ...discoveryPage(), nextCursor: id(70) });
        render(<ProviderHistoryDiscovery api={api} scope={scope} disabled={false} {...cb}/>);
        await find();
        const next = { ...discoveryPage(), discoveryId: id(71) };
        api.discoverProviderHistory.mockResolvedValue(next);
        const button = screen.getByRole("button", { name: "Next Codex sources" });
        button.focus();
        fireEvent.click(button);
        await waitFor(() => expect(screen.queryByRole("button", { name: "Next Codex sources" })).not.toBeInTheDocument());
        expect(screen.getByRole("heading", { name: "Find Codex conversations" })).toHaveFocus();
        expect(api.discoverProviderHistory).toHaveBeenLastCalledWith({ ...scope, archived: false, cursor: id(70) });
        fireEvent.click(screen.getByRole("button", { name: "Choose conversation codex-original-1" }));
        fireEvent.click(screen.getByRole("button", { name: "Preview chosen conversation" }));
        expect(api.previewProviderHistory).toHaveBeenLastCalledWith({ ...scope, discoveryId: id(71), sourceId: id(41) });
    });
    it("drops a late source list after project navigation and bounds reads through remount", async () => {
        const api = discoveryApi(), pending = deferred<ProviderHistoryPage>(), cb = callbacks();
        api.discoverProviderHistory.mockReturnValue(pending.promise);
        const view = render(<ProviderHistoryDiscovery api={api} scope={scope} disabled={false} {...cb}/>);
        fireEvent.click(screen.getByRole("button", { name: "Find Codex sources" }));
        view.rerender(<ProviderHistoryDiscovery api={api} scope={{ expectedProjectId: id(9), expectedProjectRevision: 8 }} disabled={false} {...cb}/>);
        expect(screen.getByRole("button", { name: "Find Codex sources" })).toBeDisabled();
        fireEvent.click(screen.getByRole("button", { name: "Find Codex sources" }));
        expect(api.discoverProviderHistory).toHaveBeenCalledOnce();
        await act(async () => pending.resolve(discoveryPage()));
        expect(screen.queryByRole("button", { name: "Choose conversation codex-original-1" })).not.toBeInTheDocument();
        expect(cb.onPreview).not.toHaveBeenCalled();
        expect(screen.getByRole("button", { name: "Find Codex sources" })).toBeEnabled();
    });
    it("drops a late preview after same-project revision change and API replacement", async () => {
        const api = discoveryApi(), pending = deferred<ProviderHistoryPreview>(), cb = callbacks();
        api.previewProviderHistory.mockReturnValue(pending.promise);
        const view = render(<ProviderHistoryDiscovery api={api} scope={scope} disabled={false} {...cb}/>);
        await find();
        fireEvent.click(screen.getByRole("button", { name: "Choose conversation codex-original-1" }));
        fireEvent.click(screen.getByRole("button", { name: "Preview chosen conversation" }));
        view.rerender(<ProviderHistoryDiscovery api={discoveryApi()} scope={{ ...scope, expectedProjectRevision: 8 }} disabled={false} {...cb}/>);
        await act(async () => pending.resolve(discoveryPreview()));
        expect(cb.onPreview).not.toHaveBeenCalled();
    });
    it("rejects malformed lists and source-swapped previews without enabling import", async () => {
        const api = discoveryApi(), cb = callbacks();
        api.discoverProviderHistory.mockResolvedValueOnce({ ...discoveryPage(), projectRevision: 99 });
        render(<ProviderHistoryDiscovery api={api} scope={scope} disabled={false} {...cb}/>);
        fireEvent.click(screen.getByRole("button", { name: "Find Codex sources" }));
        await screen.findByRole("alert");
        expect(screen.queryByRole("button", { name: "Choose conversation codex-original-1" })).not.toBeInTheDocument();
        api.discoverProviderHistory.mockResolvedValue(discoveryPage());
        await find();
        api.previewProviderHistory.mockResolvedValue({ ...discoveryPreview(), sourceId: id(99) });
        fireEvent.click(screen.getByRole("button", { name: "Choose conversation codex-original-1" }));
        fireEvent.click(screen.getByRole("button", { name: "Preview chosen conversation" }));
        await screen.findByRole("alert");
        expect(cb.onPreview).not.toHaveBeenCalled();
        expect(api.importProjectHistory).not.toHaveBeenCalled();
    });
    it("renders source text as untrusted text and distinguishes equal titles by native ID", async () => {
        const api = discoveryApi(), cb = callbacks(), value = discoveryPage();
        value.items[0].preview = "<script>execute()</script>";
        value.items.push({ ...value.items[0], sourceId: id(50), nativeId: "codex-original-2" });
        api.discoverProviderHistory.mockResolvedValue(value);
        render(<ProviderHistoryDiscovery api={api} scope={scope} disabled={false} {...cb}/>);
        await find();
        expect(screen.getByRole("button", { name: "Choose conversation codex-original-2" })).toBeInTheDocument();
        expect(document.querySelector("script")).toBeNull();
        expect(screen.getAllByText("<script>execute()</script>")).toHaveLength(2);
    });
    it("reports capability absence accurately for browser preview and old native adapters", () => {
        const cb = callbacks(), api = discoveryApi();
        const view = render(<ProviderHistoryDiscovery api={{ ...api, transport: "browser-preview" }} scope={scope} disabled={false} {...cb}/>);
        expect(screen.getByText(/requires the native desktop discovery service/)).toBeInTheDocument();
        expect(api.discoverProviderHistory).not.toHaveBeenCalled();
        view.rerender(<ProviderHistoryDiscovery api={apiFixture()} scope={scope} disabled={false} {...cb}/>);
        expect(screen.queryByRole("button", { name: "Find Codex sources" })).not.toBeInTheDocument();
    });
});
