import { act, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import type { PrepareAssignmentWorkspaceRequest, ProductionPlanView, ProjectBaselineView, WorkspaceExecutorView } from "@codeswitchos/shared";
import { ManagedWorkspaces } from "./ManagedWorkspaces";
import { createDemoApi } from "./demo";

const actor = { actor: { type: "user" as const }, coreInstance: "core", coreGeneration: 1, redacted: false };
const assignment = { id: "assignment", workerId: "worker", generation: 1, provider: "codex" as const,
  title: "Build API", scope: ["api"], deliverables: ["Endpoint"], acceptanceChecks: ["Tests pass"], dependsOn: [] };
const plan: ProductionPlanView = {
  projectId: "project", executionEligible: false, executionDetail: "Unavailable",
  selection: { revision: 1, projectId: "project", teamId: "team", conversationId: "conversation", supervisorId: "supervisor",
    supervisorProvider: "codex", objective: "Build API", redacted: false, slots: [{ assignmentId: "assignment", workerId: "worker" }], registrationDigest: "digest" },
  team: { revision: 3, teamId: "team", projectId: "project", conversationId: "conversation", supervisorId: "supervisor",
    supervisorProvider: "codex", supervisorGeneration: 1, objectiveRevision: 1, objective: "Build API", draftRevision: 1,
    status: "approved", draft: null, approved: { revision: 1, contentHash: "a".repeat(64), assignments: [assignment], approvedBy: actor },
    assignmentHistory: { assignment }, lastChange: actor },
};
const baseline: ProjectBaselineView = { projectId: "project", selectionRevision: 4,
  selected: { captureId: "capture", snapshotId: "snapshot", captureDigest: "digest", fileCount: 1, rawBytes: 10, sourceHead: null, selectedPaths: ["api"] },
  captureStatus: { phase: "idle", request: null } };
const request: PrepareAssignmentWorkspaceRequest = {
  commandId: "original", selection: { expectedProjectId: "project", expectedSelectionRevision: 1, expectedTeamId: "team" },
  approvedPlanRevision: 1, approvedPlanHash: "a".repeat(64), assignmentId: "assignment", assignmentGeneration: 1,
  expectedCaptureSelectionRevision: 4, expectedRevision: 0,
};
const job = (input = request, fields: Partial<WorkspaceExecutorView> = {}): WorkspaceExecutorView => ({
  revision: 4, phase: "ready", live: true, cancellationRequested: false, error: null,
  job: { revision: 8, jobId: "job", request: input, projectId: "project", teamId: "team", captureId: "capture", snapshotId: "snapshot",
    captureDigest: "digest", workspaceId: "workspace", volumeId: "volume", volumeSizeMib: 4096, stage: "prepared", status: "prepared",
    executionEligible: false, originatingCore: "core", originatingGeneration: 1 }, ...fields,
});
const native = () => ({ ...createDemoApi(), transport: "native" as const,
  getProductionPlan: vi.fn().mockResolvedValue(plan), getProjectBaseline: vi.fn().mockResolvedValue(baseline),
  getWorkspacePreparations: vi.fn().mockResolvedValue([]),
  prepareAssignmentWorkspace: vi.fn().mockImplementation(async (r: PrepareAssignmentWorkspaceRequest) => job(r)),
  cancelWorkspacePreparation: vi.fn().mockImplementation(async (r) => ({ request: r, state: "requested", cancellationRequested: true })),
});

describe("managed workspace preparation", () => {
  it("keeps native effects unavailable in browser preview", () => {
    const api = createDemoApi(); api.getWorkspacePreparations = vi.fn();
    render(<ManagedWorkspaces api={api} projectId="project" />);
    expect(screen.getByText(/Open the desktop app/)).toBeInTheDocument();
    expect(api.getWorkspacePreparations).not.toHaveBeenCalled();
  });
  it("prepares only on an explicit click with exact approved assignment and capture revisions", async () => {
    const api = native(); render(<ManagedWorkspaces api={api} projectId="project" />);
    const button = await screen.findByRole("button", { name: "Prepare Build API" });
    expect(api.prepareAssignmentWorkspace).not.toHaveBeenCalled();
    await userEvent.click(button);
    expect(api.prepareAssignmentWorkspace).toHaveBeenCalledTimes(1);
    expect(api.prepareAssignmentWorkspace.mock.calls[0][0]).toEqual({ ...request, commandId: expect.any(String) });
    expect(api.prepareAssignmentWorkspace.mock.calls[0][0]).not.toHaveProperty("actor");
    await screen.findByText(/Repository held by the live owner/);
    expect(screen.queryByRole("button", { name: /execute|resume|run provider/i })).not.toBeInTheDocument();
  });
  it("retains original preparation across a lost reply and navigation", async () => {
    const api = native(); api.prepareAssignmentWorkspace.mockRejectedValueOnce(new Error("lost acknowledgment"));
    const first = render(<ManagedWorkspaces api={api} projectId="project" />);
    await userEvent.click(await screen.findByRole("button", { name: "Prepare Build API" }));
    await screen.findByRole("alert");
    const original = api.prepareAssignmentWorkspace.mock.calls[0][0];
    first.unmount(); render(<ManagedWorkspaces api={api} projectId="project" />);
    await userEvent.click(await screen.findByRole("button", { name: "Retry original preparation" }));
    expect(api.prepareAssignmentWorkspace.mock.calls[1][0]).toEqual(original);
  });
  it("keeps stop responsive while plan reads are blocked and retries its exact request", async () => {
    const api = native(); api.getProductionPlan.mockReturnValue(new Promise(() => {}));
    api.getWorkspacePreparations.mockResolvedValue([job()]);
    api.cancelWorkspacePreparation.mockRejectedValueOnce(new Error("lost"));
    render(<ManagedWorkspaces api={api} projectId="project" />);
    await userEvent.click(await screen.findByRole("button", { name: "Stop workspace owner" }));
    await userEvent.click(await screen.findByRole("button", { name: "Retry original stop" }));
    expect(api.cancelWorkspacePreparation.mock.calls[1][0]).toEqual(api.cancelWorkspacePreparation.mock.calls[0][0]);
    expect(api.cancelWorkspacePreparation.mock.calls[0][0]).toEqual({ jobId: "job", expectedRevision: 4, commandId: expect.any(String) });
  });
  it("restored metadata offers reconciliation without a live owner", async () => {
    const api = native(); api.getWorkspacePreparations.mockResolvedValue([job(request, { live: false, phase: "reconciliationRequired" })]);
    render(<ManagedWorkspaces api={api} projectId="project" />);
    await screen.findByText(/There is no live workspace owner/);
    expect(screen.queryByRole("button", { name: "Stop workspace owner" })).not.toBeInTheDocument();
    expect(api.prepareAssignmentWorkspace).not.toHaveBeenCalled();
  });
  it("ignores late project reads after navigation", async () => {
    const api = native(); let resolve!: (p: ProductionPlanView) => void;
    api.getProductionPlan.mockReturnValueOnce(new Promise((r) => { resolve = r; }));
    const view = render(<ManagedWorkspaces api={api} projectId="project" />);
    await waitFor(() => expect(api.getProductionPlan).toHaveBeenCalledOnce());
    view.rerender(<ManagedWorkspaces api={api} projectId="different-project" />);
    await act(async () => resolve(plan));
    expect(screen.queryByRole("button", { name: "Prepare Build API" })).not.toBeInTheDocument();
  });
  it("does not treat a mismatched creation receipt as success", async () => {
    const api = native(); api.prepareAssignmentWorkspace.mockResolvedValue(job({ ...request, commandId: "different-command" }));
    render(<ManagedWorkspaces api={api} projectId="project" />);
    await userEvent.click(await screen.findByRole("button", { name: "Prepare Build API" }));
    await screen.findByRole("button", { name: "Retry original preparation" });
    expect(screen.queryByText(/Repository held by the live owner/)).not.toBeInTheDocument();
  });
  it("keeps an existing owner's Stop available while another preparation reply is delayed", async () => {
    const api = native();
    api.getWorkspacePreparations.mockResolvedValue([job({ ...request, assignmentId: "other-assignment" })]);
    api.prepareAssignmentWorkspace.mockReturnValue(new Promise(() => {}));
    render(<ManagedWorkspaces api={api} projectId="project" />);
    await userEvent.click(await screen.findByRole("button", { name: "Prepare Build API" }));
    const stop = screen.getByRole("button", { name: "Stop workspace owner" });
    expect(stop).toBeEnabled();
    await userEvent.click(stop);
    expect(api.cancelWorkspacePreparation).toHaveBeenCalledOnce();
  });
  it("keeps Stop available for a known owner after status observation fails", async () => {
    const api = native();
    api.getWorkspacePreparations.mockResolvedValueOnce([job()]).mockRejectedValue(new Error("temporary read failure"));
    render(<ManagedWorkspaces api={api} projectId="project" />);
    await screen.findByText(/Repository held by the live owner/);
    await screen.findByText(/Current owner status is unavailable/, {}, { timeout: 2000 });
    expect(screen.queryByText(/There is no live workspace owner/)).not.toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Stop workspace owner" }));
    expect(api.cancelWorkspacePreparation).toHaveBeenCalledOnce();
  });
  it("does not let an older empty poll remove an acknowledged owner's Stop", async () => {
    const api = native(); let finish!: (v: WorkspaceExecutorView[]) => void;
    api.getWorkspacePreparations.mockReturnValueOnce(new Promise((r) => { finish = r; }));
    render(<ManagedWorkspaces api={api} projectId="project" />);
    await userEvent.click(await screen.findByRole("button", { name: "Prepare Build API" }));
    await screen.findByRole("button", { name: "Stop workspace owner" });
    await act(async () => finish([]));
    expect(screen.getByRole("button", { name: "Stop workspace owner" })).toBeEnabled();
  });
  it("does not call an ended owner still stopping", async () => {
    const api = native(); api.getWorkspacePreparations.mockResolvedValue([job(request, { live: false, phase: "ended", cancellationRequested: true })]);
    render(<ManagedWorkspaces api={api} projectId="project" />);
    await screen.findByText(/The owner ended after a stop request/);
    expect(screen.queryByText(/Waiting for the current operation/)).not.toBeInTheDocument();
  });
});
