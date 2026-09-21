import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { WorkerLaunches } from "./WorkerLaunches";
import type { CoordinatorApi, WorkerLaunchView, WorkerRequestView } from "@codeswitchos/shared";
import type { ToolScopeApi } from "./worker-tool-scope-owner";

function fixture(available = true) {
  const view: WorkerLaunchView = { jobId: "workspace-job", expectedJobRevision: 7, preparationAvailable: available, reason: available ? null : "No qualified profile is available.", request: null };
  const api: Pick<CoordinatorApi, "transport" | "getWorkerLaunches" | "prepareWorkerTurn" | "getWorkerQualification"> & ToolScopeApi = {
    transport: "native", getWorkerLaunches: vi.fn().mockResolvedValue([view]),
    prepareWorkerTurn: vi.fn(), getWorkerQualification: vi.fn(),
    getWorkerToolScopeContext: vi.fn(), setWorkerToolScope: vi.fn(), getWorkerToolScopeReceipt: vi.fn(),
    getWorkerToolScopeHistory: vi.fn(), getWorkerToolScopeStatus: vi.fn(),
  };
  return { api, view };
}

describe("native worker input preparation", () => {
  it("keeps explicit tool scope inspection separate from unavailable worker preparation", async () => {
    const { api, view } = fixture(false);
    vi.mocked(api.getWorkerToolScopeContext).mockReturnValue(new Promise(() => {}));
    render(<WorkerLaunches api={api} projectId="original-project" />);
    const inspect = await screen.findByRole("button", { name: "Inspect tool scope" });
    expect(api.getWorkerToolScopeContext).not.toHaveBeenCalled(); expect(api.setWorkerToolScope).not.toHaveBeenCalled();
    fireEvent.click(inspect);
    expect(api.getWorkerToolScopeContext).toHaveBeenCalledExactlyOnceWith({ jobId: view.jobId, expectedJobRevision: view.expectedJobRevision });
    expect(screen.getByRole("button", { name: "Prepare turn for review" })).toBeDisabled();
    expect(api.prepareWorkerTurn).not.toHaveBeenCalled();
    expect(screen.getByRole("heading", { name: "Tool scope request recovery" })).toBeInTheDocument();
  });
  it("does not queue a request without independently qualified configuration", async () => {
    const { api } = fixture(false);
    render(<WorkerLaunches api={api} />);
    expect(await screen.findByRole("button", { name: "Prepare turn for review" })).toBeDisabled();
    expect(api.prepareWorkerTurn).not.toHaveBeenCalled();
    expect(screen.getByText("No qualified profile is available.")).toBeInTheDocument();
  });

  it("retains one exact request across a lost reply and navigation", async () => {
    const { api } = fixture();
    vi.mocked(api.prepareWorkerTurn).mockRejectedValueOnce(new Error("lost"))
      .mockImplementationOnce(async request => ({ request, phase: "queued", dispatchId: null, error: null }));
    const first = render(<WorkerLaunches api={api} />);
    fireEvent.click(await screen.findByRole("button", { name: "Prepare turn for review" }));
    await screen.findByRole("button", { name: "Retry exact preparation" });
    first.unmount();
    render(<WorkerLaunches api={api} />);
    fireEvent.click(await screen.findByRole("button", { name: "Retry exact preparation" }));
    await waitFor(() => expect(api.prepareWorkerTurn).toHaveBeenCalledTimes(2));
    const calls = vi.mocked(api.prepareWorkerTurn).mock.calls;
    expect(calls[0][0]).toEqual(calls[1][0]);
    expect(Object.keys(calls[0][0]).sort()).toEqual(["commandId", "expectedJobRevision", "jobId"]);
    await screen.findByText(/Request state: queued/);
    expect(screen.queryByRole("button", { name: "Prepare turn for review" })).not.toBeInTheDocument();
  });

  it("navigation during a pending reply cannot create a second preparation", async () => {
    const { api } = fixture();
    let resolve!: (receipt: WorkerRequestView) => void;
    vi.mocked(api.prepareWorkerTurn).mockReturnValue(new Promise(r => { resolve = r; }));
    const first = render(<WorkerLaunches api={api} />);
    fireEvent.click(await screen.findByRole("button", { name: "Prepare turn for review" }));
    const request = vi.mocked(api.prepareWorkerTurn).mock.calls[0][0];
    first.unmount();
    render(<WorkerLaunches api={api} />);
    expect(await screen.findByRole("button", { name: "Preparing input…" })).toBeDisabled();
    expect(api.prepareWorkerTurn).toHaveBeenCalledOnce();
    await act(async () => resolve({ request, phase: "queued", dispatchId: null, error: null }));
  });

  it("an old status across navigation cannot reopen preparation after a receipt", async () => {
    const { api, view } = fixture();
    let finish!: (receipt: WorkerRequestView) => void;
    let oldStatus!: (views: WorkerLaunchView[]) => void;
    vi.mocked(api.prepareWorkerTurn).mockReturnValue(new Promise(r => { finish = r; }));
    const first = render(<WorkerLaunches api={api} />);
    fireEvent.click(await screen.findByRole("button", { name: "Prepare turn for review" }));
    const request = vi.mocked(api.prepareWorkerTurn).mock.calls[0][0];
    first.unmount();
    vi.mocked(api.getWorkerLaunches).mockReturnValueOnce(new Promise(r => { oldStatus = r; }));
    render(<WorkerLaunches api={api} />);
    await act(async () => finish({ request, phase: "queued", dispatchId: null, error: null }));
    await act(async () => oldStatus([view]));
    expect(screen.queryByRole("button", { name: "Prepare turn for review" })).not.toBeInTheDocument();
    await screen.findByText(/Request state: queued/, {}, { timeout: 2000 });
    expect(screen.queryByRole("button", { name: "Prepare turn for review" })).not.toBeInTheDocument();
    expect(api.prepareWorkerTurn).toHaveBeenCalledOnce();
  });

  it("a delayed queued reply preserves a terminal owner snapshot", async () => {
    const { api, view } = fixture();
    let finish!: (receipt: WorkerRequestView) => void;
    vi.mocked(api.prepareWorkerTurn).mockReturnValue(new Promise(r => { finish = r; }));
    render(<WorkerLaunches api={api} />);
    fireEvent.click(await screen.findByRole("button", { name: "Prepare turn for review" }));
    const request = vi.mocked(api.prepareWorkerTurn).mock.calls[0][0];
    const terminal: WorkerRequestView = { request, phase: "ended", dispatchId: "dispatch", error: null };
    vi.mocked(api.getWorkerLaunches).mockResolvedValue([{ ...view, preparationAvailable: false, request: terminal }]);
    await screen.findByText(/Request state: ended/, {}, { timeout: 2000 });
    await act(async () => finish({ request, phase: "queued", dispatchId: null, error: null }));
    expect(screen.getByText(/Request state: ended/)).toBeInTheDocument();
    expect(screen.queryByText(/Request state: queued/)).not.toBeInTheDocument();
    expect(screen.getByText("dispatch")).toBeInTheDocument();
  });
});
