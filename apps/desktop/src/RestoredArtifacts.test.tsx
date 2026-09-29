import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { OfflineRecoveryRequest, RestoredDirectoryPage, RestoredGeneration } from "@codeswitchos/shared";
import { ManagedRootSummary, RestoredArtifacts } from "./RestoredArtifacts";
import { deferred, fixture, id, session, summary } from "./offline-backup-test-fixtures";

const request: OfflineRecoveryRequest = { sessionId: session, requestId: id(60), operation: "inspectRestored" };
function generation(): RestoredGeneration {
  return { id: id(61), directory: "/restored/generation", active: false, managedWorkspaces: false, copies: [],
    rootMappings: [{ kind: "peer-integrations", sourcePrefix: "/original/peer-integrations", restoredPrefix: "/restored/generation/peer-integrations" }],
    artifacts: [{ kind: "peer-integrations", recordId: null, projectId: null, savedRoot: "/original/peer-integrations", restoredRoot: "/restored/generation/peer-integrations", inspectionOnly: true }],
  };
}
function setup() {
  const { api } = fixture(), restored = generation();
  api.listRestoredDirectory = vi.fn(async query => ({ sessionId: query.sessionId, requestId: query.requestId, generationId: restored.id,
    page: { kind: query.kind, relativePath: query.relativePath, entries: [], nextCursor: null } as RestoredDirectoryPage }));
  api.readRestoredFile = vi.fn(async query => ({ sessionId: query.sessionId, requestId: query.requestId, generationId: restored.id, kind: query.kind, relativePath: query.relativePath, bytes: 17, binary: false, content: "recovered content" }));
  const busy = vi.fn();
  return { api, restored, busy, mount: () => render(<RestoredArtifacts api={api} request={request} generation={restored} disabled={false} onBusy={busy}/>) };
}
afterEach(cleanup);

describe("read-only restored artifact inspection", () => {
  it("browses unassociated legacy files, pages a directory and previews text without passing absolute paths", async () => {
    const f = setup();
    vi.mocked(f.api.listRestoredDirectory!).mockImplementation(async query => ({ sessionId: session, requestId: request.requestId, generationId: f.restored.id,
      page: { kind: query.kind, relativePath: query.relativePath,
        entries: query.relativePath ? [
          { name: "draft.ts", relativePath: "unassociated/draft.ts", kind: "file", bytes: 17 },
          { name: "redirect", relativePath: "unassociated/redirect", kind: "symlink", bytes: 30 },
        ] : query.cursor ? [{ name: "summary.txt", relativePath: "summary.txt", kind: "file", bytes: 10 }] : [{ name: "unassociated", relativePath: "unassociated", kind: "directory", bytes: 32 }],
        nextCursor: query.relativePath || query.cursor ? null : { afterName: "unassociated", directoryToken: "listing-one" },
      } }));
    f.mount(); await screen.findByRole("button", { name: "unassociated/" });
    expect(screen.getByText("All files, including unassociated results", { exact: false })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Load more recovered files" })); await screen.findByRole("button", { name: "summary.txt" });
    expect(f.api.listRestoredDirectory).toHaveBeenLastCalledWith({ sessionId: session, requestId: request.requestId, kind: "peer-integrations", relativePath: "", cursor: { afterName: "unassociated", directoryToken: "listing-one" } });
    fireEvent.click(screen.getByRole("button", { name: "unassociated/" })); await screen.findByRole("button", { name: "draft.ts" });
    expect(screen.queryByRole("button", { name: /redirect/ })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "draft.ts" }));
    const preview = await screen.findByRole("region", { name: "Read-only recovered file preview" }); expect(within(preview).getByText("recovered content")).toBeVisible();
    expect(f.api.readRestoredFile).toHaveBeenCalledExactlyOnceWith({ sessionId: session, requestId: request.requestId, kind: "peer-integrations", relativePath: "unassociated/draft.ts" });
    expect(screen.queryByRole("textbox")).not.toBeInTheDocument(); expect(screen.queryByRole("button", { name: /save|execute|resume/i })).not.toBeInTheDocument();
    expect(f.api.startOfflineRecoveryOperation).not.toHaveBeenCalled();
    await waitFor(() => expect(f.busy).toHaveBeenLastCalledWith(false));
  });

  it("rejects another generation's page and never advances a duplicate page cursor", async () => {
    const f = setup(), first: RestoredDirectoryPage = { kind: "peer-integrations", relativePath: "", entries: [{ name: "first.txt", relativePath: "first.txt", kind: "file", bytes: 2 }], nextCursor: { afterName: "first.txt", directoryToken: "same-directory" } };
    vi.mocked(f.api.listRestoredDirectory!).mockResolvedValueOnce({ sessionId: session, requestId: request.requestId, generationId: f.restored.id, page: first })
      .mockResolvedValueOnce({ sessionId: session, requestId: request.requestId, generationId: id(999), page: first })
      .mockResolvedValueOnce({ sessionId: session, requestId: request.requestId, generationId: f.restored.id, page: first })
      .mockResolvedValueOnce({ sessionId: session, requestId: request.requestId, generationId: f.restored.id, page: first });
    f.mount(); await screen.findByRole("button", { name: "first.txt" });
    fireEvent.click(screen.getByRole("button", { name: "Load more recovered files" })); await screen.findByText(/did not match this inspection/);
    expect(screen.getByRole("button", { name: "Load more recovered files" })).toBeDisabled();
    fireEvent.click(screen.getByRole("button", { name: "Refresh recovered folder" })); await waitFor(() => expect(screen.getByRole("button", { name: "Load more recovered files" })).toBeEnabled());
    fireEvent.click(screen.getByRole("button", { name: "Load more recovered files" })); await screen.findByText(/directory pages changed/);
    expect(screen.getAllByRole("button", { name: "first.txt" })).toHaveLength(1);
  });

  it("does not show a late preview in another recovered root and retains busy state until the read returns", async () => {
    const f = setup(), pending = deferred<Awaited<ReturnType<NonNullable<typeof f.api.readRestoredFile>>>>();
    f.restored.rootMappings.unshift({ kind: "workspaces", sourcePrefix: "/original/workspaces", restoredPrefix: "/restored/generation/workspaces" });
    vi.mocked(f.api.listRestoredDirectory!).mockImplementation(async query => ({ sessionId: session, requestId: request.requestId, generationId: f.restored.id, page: { kind: query.kind, relativePath: "", entries: [{ name: `${query.kind}.txt`, relativePath: `${query.kind}.txt`, kind: "file", bytes: 5 }], nextCursor: null } }));
    vi.mocked(f.api.readRestoredFile!).mockReturnValueOnce(pending.promise);
    f.mount(); await screen.findByRole("button", { name: "workspaces.txt" }); fireEvent.click(screen.getByRole("button", { name: "workspaces.txt" }));
    fireEvent.change(screen.getByRole("combobox", { name: "Recovered folder" }), { target: { value: "peer-integrations" } }); await screen.findByRole("button", { name: "peer-integrations.txt" });
    expect(f.busy).toHaveBeenLastCalledWith(true);
    await act(async () => { pending.resolve({ sessionId: session, requestId: request.requestId, generationId: f.restored.id, kind: "workspaces", relativePath: "workspaces.txt", bytes: 11, binary: false, content: "stale draft" }); });
    expect(screen.queryByText("stale draft")).not.toBeInTheDocument(); await waitFor(() => expect(f.busy).toHaveBeenLastCalledWith(false));
  });

  it("shows all v3 root coverage without claiming old formats measured file counts", () => {
    const mounted = render(<ManagedRootSummary value={{ ...summary(), formatVersion: 3, managedRoots: [
      { kind: "workspaces", included: true, entryCount: 2, plaintextBytes: 100, archiveBytes: 128 },
      { kind: "peer-integrations", included: true, entryCount: 4, plaintextBytes: 200, archiveBytes: 220 },
      { kind: "learning-evaluations", included: false, entryCount: 0, plaintextBytes: 0, archiveBytes: 0 },
    ] }}/>);
    expect(screen.getByText(/Combined agent results:.*4 entries/)).toBeInTheDocument(); expect(screen.getByText(/Learning evaluations: not present/)).toBeInTheDocument();
    mounted.rerender(<ManagedRootSummary value={{ ...summary(), formatVersion: 2, managedRoots: [{ kind: "workspaces", included: true, entryCount: 0, plaintextBytes: 0, archiveBytes: 128 }] }}/>);
    expect(screen.queryByText(/0 entries/)).not.toBeInTheDocument(); expect(screen.getByText(/Managed working copies: included/)).toBeInTheDocument();
  });

  it("rejects oversized and mismatched text previews instead of rendering their content", async () => {
    const f = setup();
    vi.mocked(f.api.listRestoredDirectory!).mockResolvedValue({ sessionId: session, requestId: request.requestId, generationId: f.restored.id, page: { kind: "peer-integrations", relativePath: "", entries: [{ name: "result.txt", relativePath: "result.txt", kind: "file", bytes: 40000 }], nextCursor: null } });
    vi.mocked(f.api.readRestoredFile!).mockResolvedValue({ sessionId: session, requestId: request.requestId, generationId: f.restored.id, kind: "peer-integrations", relativePath: "result.txt", bytes: 40000, binary: false, content: "x".repeat(40000) });
    f.mount(); fireEvent.click(await screen.findByRole("button", { name: "result.txt" }));
    await screen.findByText(/exceeded the preview limit/); expect(screen.queryByRole("region", { name: "Read-only recovered file preview" })).not.toBeInTheDocument();
    vi.mocked(f.api.readRestoredFile!).mockResolvedValue({ sessionId: session, requestId: request.requestId, generationId: f.restored.id, kind: "peer-integrations", relativePath: "result.txt", bytes: 1, binary: false, content: "wrong byte count" });
    fireEvent.click(screen.getByRole("button", { name: "result.txt" })); await screen.findByText(/exceeded the preview limit/);
    expect(screen.queryByText("wrong byte count")).not.toBeInTheDocument();
  });
});
