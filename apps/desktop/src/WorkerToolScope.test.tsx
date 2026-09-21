import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import type { SetWorkerToolScope, WorkerToolScopeContext, WorkerToolScopeReceipt, WorkerToolScopeRules } from "@codeswitchos/shared";
import { WorkerToolScope, WorkerToolScopeRecovery } from "./WorkerToolScope";
import { workerToolScopeOwner, type ToolScopeApi } from "./worker-tool-scope-owner";

// Synthetic boundary inputs only; actual producer compatibility has its own wire suite.
const id = (n: number) => `00000000-0000-4000-8000-${String(n).padStart(12, "0")}`;
const digest = (n = 1) => n.toString(16).padStart(64, "0");
function contextFixture(): WorkerToolScopeContext {
  const identity = { jobId: id(1), projectId: id(2), conversationId: id(3), teamId: id(4), workspaceId: id(5),
    captureId: id(6), snapshotId: digest(6), captureDigest: digest(7), assignmentId: id(8), assignmentGeneration: 1,
    approvedPlanRevision: 2, approvedPlanHash: digest(9), provider: "codex" as const, originalJobDigest: digest(10) };
  return { request: { jobId: identity.jobId, expectedJobRevision: 3 }, identity,
    binding: { identity, observedJobRevision: 3, projectRevision: 2, selectionRevision: 1, teamRevision: 4,
      accountBindingId: null, accountGeneration: null, admissionPolicyRevision: null, digest: digest(11) },
    projectName: "Original project", conversationTitle: "Original conversation", assignmentTitle: "Implement parser",
    current: null, saveAvailable: true, revokeAvailable: false, unavailableReason: null,
    qualificationAvailable: false, executionAvailable: false };
}
const rules: WorkerToolScopeRules = { commands: { maxCommandBytes: 128 }, fileChanges: null };
function requestFixture(context = contextFixture(), command = 20): SetWorkerToolScope {
  if (!context.binding) throw new Error("synthetic binding required");
  return { commandId: id(command), binding: structuredClone(context.binding), expectedRevision: context.current?.record.revision ?? 0,
    operation: { kind: "set", rules: structuredClone(rules) } };
}
function receiptFixture(request = requestFixture()): WorkerToolScopeReceipt {
  const revision = request.expectedRevision + 1;
  return { record: { scopeId: request.binding.identity.workspaceId, revision, request: structuredClone(request),
    coreInstance: id(30), coreGeneration: 1, state: request.operation.kind === "set" ? "active" : "revoked" },
    source: { commandId: `worker-tool-scope:${request.binding.identity.workspaceId}:${request.commandId}`,
      eventId: id(40 + revision), eventSequence: revision + 100, revision },
    digest: digest(100 + revision), duplicate: false, executionAvailable: false };
}

function fixture() {
  const context = contextFixture();
  const api: ToolScopeApi = { transport: "native", getWorkerToolScopeContext: vi.fn().mockResolvedValue(context),
    setWorkerToolScope: vi.fn(), getWorkerToolScopeReceipt: vi.fn(), getWorkerToolScopeHistory: vi.fn(), getWorkerToolScopeStatus: vi.fn() };
  return { context, api };
}
function Scope({ api, projectId = id(2) }: { api: ToolScopeApi; projectId?: string }) {
  return <><WorkerToolScopeRecovery api={api} /><WorkerToolScope api={api} jobId={id(1)} jobRevision={3} projectId={projectId} /></>;
}
async function inspect() {
  fireEvent.click(screen.getByRole("button", { name: "Inspect tool scope" }));
  await screen.findByText("Implement parser");
}
async function reviewCommands() {
  fireEvent.click(screen.getByRole("checkbox", { name: "Consider command requests for individual review" }));
  fireEvent.change(screen.getByRole("spinbutton", { name: "Maximum command bytes (1–32768)" }), { target: { value: "128" } });
  fireEvent.click(screen.getByRole("button", { name: "Review scope choices" }));
}

describe("worker tool scope explicit controls", () => {
  it("requires explicit inspection and no-default choices before separate review and save", async () => {
    const { api } = fixture(); render(<Scope api={api} />);
    expect(api.getWorkerToolScopeContext).not.toHaveBeenCalled(); expect(api.setWorkerToolScope).not.toHaveBeenCalled();
    await inspect();
    expect(screen.getAllByRole("checkbox").every(input => !(input as HTMLInputElement).checked)).toBe(true);
    expect(screen.getByRole("button", { name: "Review scope choices" })).toBeDisabled();
    await reviewCommands(); expect(api.setWorkerToolScope).not.toHaveBeenCalled();
    vi.mocked(api.setWorkerToolScope).mockImplementation(async request => receiptFixture(request));
    const save = screen.getByRole("button", { name: "Save review scope" }); save.focus(); fireEvent.click(save);
    await screen.findByText("The original scope request is saved. Native operation status is separate.");
    expect(api.setWorkerToolScope).toHaveBeenCalledOnce();
    const request = vi.mocked(api.setWorkerToolScope).mock.calls[0][0];
    expect(request.operation).toEqual({ kind: "set", rules });
    expect(request.binding.identity.assignmentId).toBe(id(8)); expect(request.expectedRevision).toBe(0);
    expect(screen.getByRole("heading", { name: "Tool review scope" })).toHaveFocus();
    expect(screen.queryByRole("button", { name: "Save review scope" })).not.toBeInTheDocument();
    expect(screen.getByText(/Native capability enrollment remains unavailable/)).toBeInTheDocument();
  });
  it("invalidates reviewed choices on any form edit and keeps file operations explicit", async () => {
    const { api } = fixture(); render(<Scope api={api} />); await inspect(); await reviewCommands();
    expect(screen.getByRole("button", { name: "Save review scope" })).toBeInTheDocument();
    fireEvent.change(screen.getByRole("spinbutton", { name: "Maximum command bytes (1–32768)" }), { target: { value: "256" } });
    expect(screen.queryByRole("button", { name: "Save review scope" })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("checkbox", { name: "Consider regular-file changes for individual review" }));
    expect(screen.getByRole("checkbox", { name: "Add regular files" })).not.toBeChecked();
    expect(screen.getByRole("button", { name: "Review scope choices" })).toBeDisabled();
    fireEvent.click(screen.getByRole("checkbox", { name: "Delete regular files" }));
    fireEvent.click(screen.getByRole("checkbox", { name: "Add regular files" }));
    fireEvent.change(screen.getByRole("spinbutton", { name: "Maximum files (1–32)" }), { target: { value: "2" } });
    fireEvent.change(screen.getByRole("spinbutton", { name: "Maximum total diff bytes (1–32768)" }), { target: { value: "1000" } });
    fireEvent.click(screen.getByRole("button", { name: "Review scope choices" }));
    vi.mocked(api.setWorkerToolScope).mockReturnValue(new Promise(() => {}));
    fireEvent.click(screen.getByRole("button", { name: "Save review scope" }));
    expect(vi.mocked(api.setWorkerToolScope).mock.calls[0][0].operation).toEqual({ kind: "set", rules: {
      commands: { maxCommandBytes: 256 }, fileChanges: { allowed: ["add", "delete"], maxFiles: 2, maxTotalDiffBytes: 1000 } } });
  });
  it("retains original intent across remount and keeps recovery independent of a hung save", async () => {
    const { api } = fixture(); vi.mocked(api.setWorkerToolScope).mockReturnValue(new Promise(() => {}));
    const view = render(<Scope api={api} />); await inspect(); await reviewCommands();
    fireEvent.click(screen.getByRole("button", { name: "Save review scope" })); const request = vi.mocked(api.setWorkerToolScope).mock.calls[0][0];
    view.unmount(); render(<Scope api={api} projectId={id(99)} />);
    expect(screen.getByText(/Original project: Original project · conversation: Original conversation · assignment: Implement parser/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Retry same scope request" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Refresh scope operation status" })).toBeEnabled();
    vi.mocked(api.getWorkerToolScopeReceipt).mockResolvedValue({ request, receipt: receiptFixture(request), conflict: null, inFlight: true });
    fireEvent.click(screen.getByRole("button", { name: "Look up original scope receipt" }));
    await screen.findByText("The original scope request is saved. Native operation status is separate.");
    expect(api.setWorkerToolScope).toHaveBeenCalledOnce();
    expect(api.getWorkerToolScopeReceipt).toHaveBeenCalledWith(request);
    expect(screen.getByRole("button", { name: "Finish scope recovery" })).toBeEnabled();
  });
  it("restores focus only when explicitly finishing the focused recovery control", async () => {
    const { api, context } = fixture(), owner = workerToolScopeOwner(api), request = requestFixture(context);
    vi.mocked(api.setWorkerToolScope).mockResolvedValue(receiptFixture(request)); await owner.begin(context, request);
    render(<Scope api={api} />);
    const user = userEvent.setup(), finish = screen.getByRole("button", { name: "Finish scope recovery" });
    finish.focus(); await user.keyboard("{Enter}");
    expect(screen.getByRole("heading", { name: "Tool scope request recovery" })).toHaveFocus();
    expect(screen.queryByRole("button", { name: "Finish scope recovery" })).not.toBeInTheDocument();
  });
  it("background receipt and failed recovery never steal user focus", async () => {
    const { api, context } = fixture(), owner = workerToolScopeOwner(api), request = requestFixture(context);
    vi.mocked(api.setWorkerToolScope).mockReturnValue(new Promise(() => {})); void owner.begin(context, request);
    let reply!: (value: Awaited<ReturnType<ToolScopeApi["getWorkerToolScopeReceipt"]>>) => void;
    vi.mocked(api.getWorkerToolScopeReceipt).mockReturnValueOnce(new Promise(resolve => { reply = resolve; })).mockRejectedValueOnce(new Error("failed"));
    render(<><input aria-label="Other work" /><Scope api={api} /></>);
    fireEvent.click(screen.getByRole("button", { name: "Look up original scope receipt" }));
    const other = screen.getByRole("textbox", { name: "Other work" }); other.focus();
    await act(async () => reply({ request, receipt: receiptFixture(request), conflict: null, inFlight: false }));
    expect(other).toHaveFocus();
    fireEvent.click(screen.getByRole("button", { name: "Look up original scope receipt" }));
    await screen.findByRole("alert"); expect(other).toHaveFocus();
    fireEvent.click(screen.getByRole("button", { name: "Finish scope recovery" })); expect(other).toHaveFocus();
  });
  it("requires separate explicit revocation for original scope after project eligibility loss", async () => {
    const { api, context } = fixture(), receipt = receiptFixture();
    vi.mocked(api.getWorkerToolScopeContext).mockResolvedValue({ ...context, current: receipt, binding: null, saveAvailable: false, revokeAvailable: true, unavailableReason: "Current job inputs changed" });
    vi.mocked(api.setWorkerToolScope).mockImplementation(async request => receiptFixture(request));
    render(<Scope api={api} projectId={id(99)} />); await inspect();
    expect(screen.getByText(/This scope belongs to another project/)).toBeInTheDocument();
    expect(screen.queryByRole("form")).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Review revocation" })); expect(api.setWorkerToolScope).not.toHaveBeenCalled();
    const revoke = screen.getByRole("button", { name: "Revoke saved scope" }); revoke.focus(); fireEvent.click(revoke);
    await screen.findByText("The original scope request is saved. Native operation status is separate.");
    const request = vi.mocked(api.setWorkerToolScope).mock.calls[0][0];
    expect(request.binding).toEqual(receipt.record.request.binding); expect(request.operation).toEqual({ kind: "revoke" });
    expect(request.expectedRevision).toBe(1); expect(screen.getByRole("heading", { name: "Tool review scope" })).toHaveFocus();
  });
  it("does not present earlier verified absence as current while an exact retry is pending", async () => {
    const { api, context } = fixture(), owner = workerToolScopeOwner(api), request = requestFixture(context);
    vi.mocked(api.setWorkerToolScope).mockRejectedValueOnce(new Error("lost")).mockReturnValueOnce(new Promise(() => {}));
    await owner.begin(context, request); const pending = owner.pending!;
    vi.mocked(api.getWorkerToolScopeStatus).mockResolvedValue({ request, operation: { request, revision: 2, inFlight: false,
      receipt: null, conflict: null, verifiedAbsent: true } });
    await owner.status(pending); render(<Scope api={api} />);
    expect(screen.getByText(/No receipt was found after the original native operation ended/)).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Retry same scope request" }));
    expect(screen.getByText(/A previous attempt’s native status is retained/)).toBeInTheDocument();
    expect(screen.queryByText(/No receipt was found after the original native operation ended/)).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Finish scope recovery" })).toBeDisabled();
    expect(pending.minimumRevision).toBe(3); expect(api.setWorkerToolScope).toHaveBeenCalledTimes(2);
  });
  it("displays authenticated assignment labels and distinguishes paged historical revisions", async () => {
    const { api, context } = fixture(), first = receiptFixture();
    const secondRequest = requestFixture(context, 21); secondRequest.expectedRevision = 1; const second = receiptFixture(secondRequest);
    vi.mocked(api.getWorkerToolScopeHistory).mockImplementation(async request => ({ request, identity: context.identity,
      items: [request.after ? second : first], nextCursor: request.after ? null : "original-upper", historicalDataOnly: true, executionAvailable: false }));
    render(<Scope api={api} />); await inspect();
    expect(api.getWorkerToolScopeHistory).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Read scope history" }));
    const history = await screen.findByRole("region", { name: `Historical tool scopes for job ${id(1)}` });
    expect(within(history).getByRole("article", { name: `Saved tool scope ${id(5)} revision 1` })).toBeInTheDocument();
    fireEvent.click(within(history).getByRole("button", { name: "Read next scope history page" }));
    await within(history).findByRole("article", { name: `Saved tool scope ${id(5)} revision 2` });
    expect(within(history).queryByRole("article", { name: `Saved tool scope ${id(5)} revision 1` })).not.toBeInTheDocument();
  });
  it("displays conflict as rejected original evidence without changed-request success", async () => {
    const { api, context } = fixture(), owner = workerToolScopeOwner(api), request = requestFixture(context), original = receiptFixture(request);
    request.operation = { kind: "set", rules: { commands: { maxCommandBytes: 256 }, fileChanges: null } };
    vi.mocked(api.setWorkerToolScope).mockRejectedValue(new Error("conflict")); await owner.begin(context, request);
    vi.mocked(api.getWorkerToolScopeReceipt).mockResolvedValue({ request, receipt: null, conflict: original, inFlight: false });
    render(<Scope api={api} />); fireEvent.click(screen.getByRole("button", { name: "Look up original scope receipt" }));
    await screen.findByText(/This request was rejected: its command ID already belongs/);
    expect(screen.queryByText("The original scope request is saved. Native operation status is separate.")).not.toBeInTheDocument();
    expect(screen.queryByText(/No saved receipt was found by this lookup/)).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Retry same scope request" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Finish scope recovery" })).toBeEnabled();
  });
  it("invalidates editable choices on navigation and fresh binding replacement", async () => {
    const { api, context } = fixture(), view = render(<Scope api={api} />); await inspect(); await reviewCommands();
    view.rerender(<Scope api={api} projectId={id(99)} />);
    expect(screen.queryByRole("button", { name: "Save review scope" })).not.toBeInTheDocument();
    expect(screen.getByText(/These scope details are stale/)).toBeInTheDocument();
    view.rerender(<Scope api={api} />);
    const changed = structuredClone(context); changed.binding!.teamRevision++; changed.binding!.digest = digest(99);
    vi.mocked(api.getWorkerToolScopeContext).mockResolvedValue(changed);
    fireEvent.click(screen.getByRole("button", { name: "Refresh tool scope" }));
    await waitFor(() => expect(screen.getByRole("button", { name: "Review scope choices" })).toBeDisabled());
    expect(screen.getByRole("checkbox", { name: "Consider command requests for individual review" })).not.toBeChecked();
    expect(api.setWorkerToolScope).not.toHaveBeenCalled();
  });
  it("shows browser capability absence without invoking native or simulated saves", () => {
    const { api } = fixture(); render(<Scope api={{ ...api, transport: "browser-preview" }} />);
    expect(screen.getByText(/Browser preview cannot save or qualify them/)).toBeInTheDocument();
    expect(screen.queryByRole("button")).not.toBeInTheDocument();
    expect(api.getWorkerToolScopeContext).not.toHaveBeenCalled(); expect(api.setWorkerToolScope).not.toHaveBeenCalled();
  });
});
