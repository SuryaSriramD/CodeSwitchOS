import { act, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import type { DependencyCommand, DependencyReceipt, DependencyReceiptLookup, PrepareDependencyRequest } from "@codeswitchos/shared";
import { DependencyInputs } from "./DependencyInputs";
import { createDemoApi } from "./demo";
import { artifact, artifacts, id, overview, owner, readyOwner, receipt } from "./dependency-inputs-test-fixtures";

function native(initial: DependencyReceipt | null = null) {
  let saved = initial;
  return {
    ...createDemoApi(),
    transport: "native" as const,
    getDependencyInputs: vi.fn().mockImplementation(async ({ expectedProjectId }) => expectedProjectId === id(1) ? overview(saved) : {
      projectId: expectedProjectId,
      projectRevision: 1,
      edges: [],
      executionAvailable: false
    }),
    getDependencyArtifacts: vi.fn().mockImplementation(async () => artifacts()),
    changeDependencyInput: vi.fn().mockImplementation(async (r: DependencyCommand) => {
      saved = receipt(r);
      return saved;
    }),
    getDependencyInputReceipt: vi.fn().mockImplementation(async (r: DependencyCommand): Promise<DependencyReceiptLookup> => ({
      request: r,
      receipt: receipt(r),
      attempt: "terminal"
    })),
    prepareDependencyWorkspace: vi.fn().mockImplementation(async (r: PrepareDependencyRequest) => owner(r)),
    getDependencyWorkspaceOwners: vi.fn().mockResolvedValue([]),
    retryDependencyWorkspaceAck: vi.fn().mockImplementation(async request => ({ request, acknowledged: true })),
  };
}
async function read() {
  await userEvent.click(screen.getByRole("button", { name: "Refresh dependency inputs" }));
  await screen.findByRole("heading", { name: "Build API → Build client" });
}
async function chooseOld() {
  await userEvent.click(screen.getByRole("button", { name: "Read published versions from Build API" }));
  const select = await screen.findByRole("combobox", { name: "Exact artifact for Build client" });
  expect(select).toHaveValue("");
  await userEvent.selectOptions(select, artifact().artifactId);
}

describe("explicit first-use dependency inputs", () => {
  it("never queries or simulates consumption in browser preview", () => {
    const api = { ...native(), transport: "browser-preview" as const };
    // The real demo transport is used rather than inventing native readiness.
    const demo = createDemoApi();
    demo.getDependencyInputs = api.getDependencyInputs;
    render(<DependencyInputs api={demo} projectId={id(1)} />);
    expect(screen.queryByRole("heading", { name: "Exact dependency inputs" })).not.toBeInTheDocument();
    expect(api.getDependencyInputs).not.toHaveBeenCalled();
  });
  it("offers no version default and submits exactly the User-chosen older artifact", async () => {
    const api = native();
    render(<DependencyInputs api={api} projectId={id(1)} />);
    expect(api.getDependencyInputs).not.toHaveBeenCalled();
    await read();
    await chooseOld();
    expect(api.changeDependencyInput).not.toHaveBeenCalled();
    await userEvent.click(screen.getByRole("button", { name: "Select exact artifact for Build client from Build API" }));
    await waitFor(() => expect(api.changeDependencyInput).toHaveBeenCalledOnce());
    expect(api.changeDependencyInput.mock.calls[0][0].operation).toEqual({ kind: "select", artifact: artifact(1) });
    expect(api.prepareDependencyWorkspace).not.toHaveBeenCalled();
  });
  it("prepares only the selected exact version and leaves worker confirmation separate", async () => {
    const api = native(receipt());
    render(<DependencyInputs api={api} projectId={id(1)} />);
    await read();
    await userEvent.click(screen.getByRole("button", { name: "Prepare first Build client repository" }));
    await waitFor(() => expect(api.prepareDependencyWorkspace).toHaveBeenCalledOnce());
    const request = api.prepareDependencyWorkspace.mock.calls[0][0];
    expect(request.selected).toEqual(receipt().record.selection);
    expect(request.preparation.assignmentId).toBe(id(4));
    expect(request.preparation.expectedCaptureSelectionRevision).toBe(1);
    expect(request.preparation).not.toHaveProperty("path");
    await screen.findByText(/No worker runtime has started/);
    expect(screen.queryByRole("button", { name: /confirm|submit|run provider/i })).not.toBeInTheDocument();
  });
  it("retains uncertain selection through navigation and recovers the originating project receipt", async () => {
    const api = native();
    api.changeDependencyInput.mockRejectedValueOnce(new Error("lost reply"));
    const view = render(<DependencyInputs api={api} projectId={id(1)} />);
    await read();
    await chooseOld();
    await userEvent.click(screen.getByRole("button", { name: "Select exact artifact for Build client from Build API" }));
    await screen.findByRole("heading", { name: "Unresolved original selection" });
    const original = api.changeDependencyInput.mock.calls[0][0];
    view.rerender(<DependencyInputs api={api} projectId={id(50)} />);
    await userEvent.click(screen.getByRole("button", { name: "Check original selection receipt" }));
    expect(api.getDependencyInputReceipt.mock.calls[0][0]).toEqual(original);
    await screen.findByText(/Recovered original selected receipt for project/);
    expect(screen.getByRole("button", { name: "Refresh dependency inputs" })).toHaveFocus();
    expect(api.changeDependencyInput).toHaveBeenCalledOnce();
    expect(screen.queryByRole("heading", { name: "Build API → Build client" })).not.toBeInTheDocument();
  });
  it("does not retire absent receipts while native mutation may still be running", async () => {
    const api = native();
    api.changeDependencyInput.mockRejectedValueOnce(new Error("unknown"));
    api.getDependencyInputReceipt.mockImplementation(async r => ({
      request: r,
      receipt: null,
      attempt: "inFlight"
    }));
    render(<DependencyInputs api={api} projectId={id(1)} />);
    await read();
    await chooseOld();
    await userEvent.click(screen.getByRole("button", { name: "Select exact artifact for Build client from Build API" }));
    await userEvent.click(await screen.findByRole("button", { name: "Check original selection receipt" }));
    await screen.findByText(/does not authorize replacing it/);
    expect(screen.queryByRole("button", { name: "Retire absent original request" })).not.toBeInTheDocument();
    api.getDependencyInputReceipt.mockImplementation(async r => ({
      request: r,
      receipt: null,
      attempt: "terminal"
    }));
    await userEvent.click(screen.getByRole("button", { name: "Check original selection receipt" }));
    await userEvent.click(await screen.findByRole("button", { name: "Retire absent original request" }));
    expect(screen.getByRole("button", { name: "Refresh dependency inputs" })).toHaveFocus();
    expect(api.changeDependencyInput).toHaveBeenCalledOnce();
    expect(screen.queryByRole("heading", { name: "Unresolved original selection" })).not.toBeInTheDocument();
  });
  it("retries the original preparation unchanged after unmount", async () => {
    const api = native(receipt());
    api.prepareDependencyWorkspace.mockRejectedValueOnce(new Error("lost"));
    const first = render(<DependencyInputs api={api} projectId={id(1)} />);
    await read();
    await userEvent.click(screen.getByRole("button", { name: "Prepare first Build client repository" }));
    await screen.findByRole("heading", { name: "Unresolved original preparation" });
    const original = api.prepareDependencyWorkspace.mock.calls[0][0];
    first.unmount();
    render(<DependencyInputs api={api} projectId={id(1)} />);
    await read();
    await userEvent.click(screen.getByRole("button", { name: "Retry original dependent preparation" }));
    expect(api.prepareDependencyWorkspace.mock.calls[1][0]).toEqual(original);
  });
  it("does not convert restored consumption history into a live owner or a second repository", async () => {
    const api = native(receipt());
    const saved = overview(receipt());
    saved.edges[0].consumerJobId = id(32);
    api.getDependencyInputs.mockResolvedValue(saved);
    render(<DependencyInputs api={api} projectId={id(1)} />);
    await read();
    await screen.findByText(/Updating its input after preparation is not yet supported/);
    expect(screen.queryByRole("button", { name: "Prepare first Build client repository" })).not.toBeInTheDocument();
    expect(api.prepareDependencyWorkspace).not.toHaveBeenCalled();
  });
  it("ignores late project reads and artifact pages after navigation", async () => {
    const api = native();
    let resolve!: (v: ReturnType<typeof artifacts>) => void;
    api.getDependencyArtifacts.mockReturnValueOnce(new Promise(r => {
      resolve = r;
    }));
    const view = render(<DependencyInputs api={api} projectId={id(1)} />);
    await read();
    await userEvent.click(screen.getByRole("button", { name: "Read published versions from Build API" }));
    view.rerender(<DependencyInputs api={api} projectId={id(50)} />);
    await act(async () => resolve(artifacts()));
    expect(screen.queryByRole("combobox", { name: "Exact artifact for Build client" })).not.toBeInTheDocument();
    expect(api.changeDependencyInput).not.toHaveBeenCalled();
  });
  it("withdraws the original pin instead of a newest-version guess", async () => {
    const api = native(receipt());
    render(<DependencyInputs api={api} projectId={id(1)} />);
    await read();
    await userEvent.click(screen.getByRole("button", { name: "Withdraw selected input for Build client from Build API" }));
    expect(api.changeDependencyInput.mock.calls[0][0].operation).toEqual({ kind: "withdraw", expected: receipt().record.selection });
    await read();
    await screen.findByText(/Saved input: withdrawn/);
    expect(screen.getByRole("button", { name: "Prepare first Build client repository" })).toBeDisabled();
  });
  it("never exposes an advance retry for terminal native uncertainty", async () => {
    const api = native();
    const view = owner();
    view.terminalUncertainty = true;
    view.owner.error = "Original resources retained.";
    api.getDependencyWorkspaceOwners.mockResolvedValue([view]);
    render(<DependencyInputs api={api} projectId={id(1)} />);
    await screen.findByText(/will not repeat automatically/);
    expect(screen.queryByRole("button", { name: "Recover pending preparation save" })).not.toBeInTheDocument();
    expect(api.retryDependencyWorkspaceAck).not.toHaveBeenCalled();
  });
  it("retries lost acknowledgment controls with their original IDs and revisions", async () => {
    const api = native();
    const view = owner();
    view.acknowledgementPending = true;
    view.retryAvailable = true;
    api.getDependencyWorkspaceOwners.mockResolvedValue([view]);
    api.retryDependencyWorkspaceAck.mockRejectedValueOnce(new Error("lost"));
    render(<DependencyInputs api={api} projectId={id(1)} />);
    await userEvent.click(await screen.findByRole("button", { name: "Recover pending preparation save" }));
    const request = api.retryDependencyWorkspaceAck.mock.calls[0][0];
    await userEvent.click(await screen.findByRole("button", { name: "Retry original save recovery" }));
    expect(api.retryDependencyWorkspaceAck.mock.calls[1][0]).toEqual(request);
  });
  it("does not offer worker review from an impossible Ready reply", async () => {
    const api = native();
    const impossible = readyOwner();
    impossible.owner.job.status = "ownerEnded";
    api.getDependencyWorkspaceOwners.mockResolvedValue([impossible]);
    render(<DependencyInputs api={api} projectId={id(1)} />);
    await waitFor(() => expect(api.getDependencyWorkspaceOwners).toHaveBeenCalled());
    expect(screen.queryByText(/Open Worker turns/)).not.toBeInTheDocument();
    expect(screen.queryByRole("heading", { name: /Dependent workspace/ })).not.toBeInTheDocument();
  });

  it("announces preparation transitions without repeating stable polling or moving focus", async () => {
    const api = native();
    api.getDependencyWorkspaceOwners.mockResolvedValue([readyOwner()]);
    render(<DependencyInputs api={api} projectId={id(1)} />);
    await screen.findByText(/Dependent repository: repository prepared/);
    const announcement = screen.getByText(/Dependent repository: repository prepared/);
    expect(announcement).toHaveAttribute("role", "status");
    const refresh = screen.getByRole("button", { name: "Refresh dependency inputs" });
    refresh.focus();
    const changed = vi.fn();
    const observer = new MutationObserver(changed);
    observer.observe(announcement, {
      childList: true,
      characterData: true,
      subtree: true
    });
    try {
      await waitFor(() => expect(api.getDependencyWorkspaceOwners.mock.calls.length).toBeGreaterThan(1), { timeout: 3000 });
      expect(refresh).toHaveFocus();
      expect(changed).not.toHaveBeenCalled();
    } finally {
      observer.disconnect();
    }
    const ended = readyOwner();
    ended.owner.revision += 1;
    ended.owner.live = false;
    ended.owner.phase = "ended";
    ended.owner.job.revision += 1;
    ended.owner.job.status = "ownerEnded";
    api.getDependencyWorkspaceOwners.mockResolvedValue([ended]);
    await screen.findByText(/Dependent repository: preparation session ended/, {}, { timeout: 3000 });
    expect(refresh).toHaveFocus();
  });
  it("names each edge and repeated input action for its assignments", async () => {
    const api = native(receipt());
    render(<DependencyInputs api={api} projectId={id(1)} />);
    await read();
    expect(screen.getByRole("article", { name: "Build API → Build client" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Withdraw selected input for Build client from Build API" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Invalidate selected input for Build client from Build API" })).toBeInTheDocument();
    expect(screen.getByRole("combobox", { name: "Invalidation reason for Build client from Build API" })).toBeInTheDocument();
  });

});
