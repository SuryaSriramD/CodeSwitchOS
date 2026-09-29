import { chooseApplicationMenu } from "./app-test-navigation";
import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { RecoveryStatus, StartupRecoveryView } from "@codeswitchos/shared";
import { Recovery } from "./Recovery";
import { App } from "./App";
import { createDemoApi } from "./demo";

const view = (fields: Partial<StartupRecoveryView> = {}): StartupRecoveryView => ({
  revision: 3, coreInstance: "core-a", coreGeneration: 2,
  phase: "recoveringContext", inspectedRecords: 4, interruptedApprovals: 2,
  reconciledDeliveries: 1, reconciledWorkerHistories: 0, unresolvedRecords: 0, current: null, issues: [],
  issuesTruncated: false, executionAvailable: false, ...fields,
});
const status = (fields: Partial<RecoveryStatus> = {}): RecoveryStatus => ({
  phase: "finished", recovery: view({ phase: "complete" }), error: null, ...fields,
});
const native = () => ({
  ...createDemoApi(), transport: "native" as const,
  getRecoveryStatus: vi.fn().mockResolvedValue(status()),
  retryRecovery: vi.fn().mockResolvedValue(status()),
});
afterEach(() => vi.useRealTimers());

describe("saved history recovery", () => {
  it("shows worker-journal recovery separately from delivery and never offers execution", async () => {
    const api = native();
    api.getRecoveryStatus.mockResolvedValue(status({ phase: "running", recovery: view({
      phase: "recoveringWorkerHistory", reconciledWorkerHistories: 8,
      unresolvedRecords: 1, issues: [{ code: "invalidWorkerHistory", runId: null, actionId: "old-action", dispatchId: "old-dispatch" }],
    }) }));
    render(<Recovery api={api} />);
    await screen.findByText("Checking saved worker preparation, reviews and consent…");
    expect(screen.getByText("Worker histories checked")).toBeInTheDocument();
    expect(screen.getByText("8")).toBeInTheDocument();
    expect(screen.getByText("Saved worker preparation, review or consent evidence could not be verified.")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /run|confirm|resume|stop/i })).not.toBeInTheDocument();
  });
  it("opens the native recovery view through application navigation", async () => {
    const api = native();
    render(<App initialView="workspace" api={api} />);
    await screen.findByRole("button", { name: "Application menu" });
  chooseApplicationMenu("Settings");
    await userEvent.click(within(screen.getByRole("region", { name: "Workbench settings" })).getByRole("button", { name: "Workspace tools" }));
    const tools = await screen.findByRole("region", { name: "Workspace tools directory" });
    await userEvent.click(within(tools).getByRole("button", { name: /^Recovery/ }));
    await screen.findByRole("heading", { name: "Saved history checked" });
    expect(screen.getByRole("heading", { name: "Saved work recovery" })).toBeInTheDocument();
    expect(api.retryRecovery).not.toHaveBeenCalled();
  });
  it("does not invent recovery in the browser preview", async () => {
    const api = createDemoApi();
    api.getRecoveryStatus = vi.fn();
    render(<Recovery api={api} />);
    expect(screen.getByText(/Open the desktop app/)).toBeInTheDocument();
    expect(api.getRecoveryStatus).not.toHaveBeenCalled();
  });

  it("shows recovered facts without offering to resume execution", async () => {
    const api = native();
    render(<Recovery api={api} />);
    await screen.findByRole("heading", { name: "Saved history checked" });
    expect(screen.getByText("No provider input was resent and no work was resumed.")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /resume|approve/i })).not.toBeInTheDocument();
    expect(api.retryRecovery).not.toHaveBeenCalled();
  });

  it("polls sequentially and stops after a completed pass", async () => {
    vi.useFakeTimers();
    const api = native();
    let answer!: (next: RecoveryStatus) => void;
    api.getRecoveryStatus.mockImplementationOnce(() => new Promise((resolve) => { answer = resolve; }));
    render(<Recovery api={api} />);
    await act(async () => { await vi.advanceTimersByTimeAsync(5000); });
    expect(api.getRecoveryStatus).toHaveBeenCalledTimes(1);
    await act(async () => { answer(status({ phase: "running", recovery: view() })); });
    await act(async () => { await vi.advanceTimersByTimeAsync(500); });
    expect(api.getRecoveryStatus).toHaveBeenCalledTimes(2);
    await act(async () => { await vi.advanceTimersByTimeAsync(5000); });
    expect(api.getRecoveryStatus).toHaveBeenCalledTimes(2);
    expect(screen.getByRole("heading", { name: "Saved history checked" })).toBeInTheDocument();
  });

  it("retries only the core-owned operation and rereads its status", async () => {
    const api = native();
    api.getRecoveryStatus.mockResolvedValueOnce(status({ phase: "retryRequired", recovery: view(), error: "safe failure" }));
    render(<Recovery api={api} />);
    await userEvent.click(await screen.findByRole("button", { name: "Retry history recovery" }));
    await screen.findByRole("heading", { name: "Saved history checked" });
    expect(api.retryRecovery).toHaveBeenCalledExactlyOnceWith();
    expect(api.getRecoveryStatus).toHaveBeenCalledTimes(2);
  });

  it("keeps unresolved records visible after the pass ends", async () => {
    const api = native();
    api.getRecoveryStatus.mockResolvedValue(status({ recovery: view({
      phase: "needsAttention", unresolvedRecords: 37, issuesTruncated: true,
      issues: [{ code: "missingJournal", runId: "run", actionId: "action", dispatchId: "dispatch" }],
    }) }));
    render(<Recovery api={api} />);
    await screen.findByRole("heading", { name: "Some saved work needs review" });
    expect(screen.getByText("The original delivery journal is missing.")).toBeInTheDocument();
    expect(screen.getByText(/total above includes all unresolved/)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Retry history recovery" })).not.toBeInTheDocument();
  });

  it("rejects decreasing revisions and foreign cores at the same generation", async () => {
    const api = native();
    api.getRecoveryStatus
      .mockResolvedValueOnce(status({ recovery: view({ revision: 9, inspectedRecords: 55, phase: "complete" }) }))
      .mockResolvedValueOnce(status({ recovery: view({ revision: 3, inspectedRecords: 11, phase: "complete" }) }))
      .mockResolvedValueOnce(status({ recovery: view({ revision: 12, coreInstance: "foreign", inspectedRecords: 22, phase: "complete" }) }));
    render(<Recovery api={api} />);
    await screen.findByText("55");
    const user = userEvent.setup();
    await user.click(screen.getByRole("button", { name: "Refresh recovery" }));
    await waitFor(() => expect(api.getRecoveryStatus).toHaveBeenCalledTimes(2));
    await user.click(screen.getByRole("button", { name: "Refresh recovery" }));
    await waitFor(() => expect(api.getRecoveryStatus).toHaveBeenCalledTimes(3));
    expect(screen.getByText("55")).toBeInTheDocument();
    expect(screen.queryByText("11")).not.toBeInTheDocument();
    expect(screen.queryByText("22")).not.toBeInTheDocument();
  });

  it("discards late replies after navigation and reads current progress on return", async () => {
    vi.useFakeTimers();
    const api = native();
    let answer!: (next: RecoveryStatus) => void;
    api.getRecoveryStatus.mockImplementationOnce(() => new Promise((resolve) => { answer = resolve; }));
    const first = render(<Recovery api={api} />);
    first.unmount();
    await act(async () => { answer(status({ phase: "running", recovery: view() })); });
    await act(async () => { await vi.advanceTimersByTimeAsync(5000); });
    expect(api.getRecoveryStatus).toHaveBeenCalledTimes(1);
    render(<Recovery api={api} />);
    await act(async () => {});
    expect(screen.getByRole("heading", { name: "Saved history checked" })).toBeInTheDocument();
    expect(api.retryRecovery).not.toHaveBeenCalled();
  });

  it("keeps status failures explicit without exposing raw errors", async () => {
    const api = native();
    api.getRecoveryStatus.mockRejectedValueOnce("private file /secret/key and provider output");
    render(<Recovery api={api} />);
    await screen.findByRole("alert");
    expect(screen.queryByText(/secret\/key/)).not.toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Refresh recovery" }));
    await screen.findByRole("heading", { name: "Saved history checked" });
    expect(api.retryRecovery).not.toHaveBeenCalled();
  });
});
