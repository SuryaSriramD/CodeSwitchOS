import { StrictMode } from "react";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import type { InboxRecipient, ProductionPlanView, TeamInboxRecipients, WorkerInputTurnView, WorkerTurnView } from "@codeswitchos/shared";
import { createDemoApi } from "./demo";
import planWire from "./__fixtures__/supervisor-review-selection.json";
import inputWire from "./__fixtures__/worker-input-wire.json";
import { NativeTeamWorkspace, type TeamContextTarget } from "./NativeTeamWorkspace";

const plan = () => structuredClone(planWire.plan) as ProductionPlanView;
const input = () => structuredClone(inputWire.cases.find(c => c.name === "waiting")!.turn) as WorkerInputTurnView;
// Synthetic display combinations; the original imported wire files are unmodified.
function fixture() {
  const p = plan(), team = p.team!, approved = team.approved!;
  const supervisor = structuredClone(planWire.page.recipient) as InboxRecipient;
  const recipients: TeamInboxRecipients = { teamId: team.teamId, teamRevision: team.revision,
    recipients: [supervisor, ...approved.assignments.map(a => ({ ...supervisor, role: "worker" as const, agentId: a.workerId,
      generation: a.generation, assignmentId: a.id, parentAgentId: team.supervisorId, parentGeneration: team.supervisorGeneration }))] };
  const a = approved.assignments[0], i = input(); i.projectId = p.projectId!;
  const worker: WorkerTurnView = { dispatchId: i.dispatchId, projectId: p.projectId!, runId: i.runId, actionId: i.actionId,
    teamId: team.teamId, assignmentId: a.id, assignmentGeneration: a.generation, approvedPlanRevision: approved.revision,
    approvedPlanHash: approved.contentHash, workspaceId: "10000000-0000-4000-8000-000000000001", revision: 1,
    contextManifestHash: "0".repeat(64), contextInputHash: "0".repeat(64), nativeSessionId: "synthetic-display-session",
    title: a.title, provider: "codex", accountLabel: null, runtimeVersion: "synthetic-display-fixture",
    reviewDigest: "0".repeat(64), frameDigest: "0".repeat(64), inputPreview: "", inputBytes: 0,
    inputTruncated: false, inputRedacted: false, chargeExposure: "unknown",
    chargeDisclosure: "Synthetic display fixture; charge status unknown.", expiresAtMs: 1_800_000_000_000,
    phase: "running", live: true, confirmAvailable: false, stopAvailable: true, confirmations: [], stops: [], error: null };
  const api = { ...createDemoApi(), transport: "native" as const,
    getProductionPlan: vi.fn(async () => p), getTeamInboxRecipients: vi.fn(async () => recipients),
    getWorkerTurns: vi.fn(async () => [worker]), getWorkerInputRequests: vi.fn(async () => [i]),
    getSupervisorRequests: vi.fn(async () => []), getSupervisorTurns: vi.fn(async () => []),
    getDependencyInputs: vi.fn(async () => ({ projectId: p.projectId!, projectRevision: 1, edges: [], executionAvailable: false as const })),
    previewTeamContext: vi.fn(), readTeamEvidence: vi.fn(), reconcileTeamInbox: vi.fn(),
    answerWorkerInput: vi.fn(), prepareWorkerTurn: vi.fn(), confirmWorkerTurn: vi.fn(), stopWorkerTurn: vi.fn(), prepareSupervisorTurn: vi.fn(),
  };
  const props = { api, projectId: p.projectId, projectRevision: 1, onNavigate: vi.fn(), onOpenContext: vi.fn() };
  return { p, api, props, recipients, worker, input: i };
}
function deferred<T>() { let resolve!: (v: T) => void; const promise = new Promise<T>(yes => { resolve = yes; }); return { promise, resolve }; }

describe("native selected conversation workspace", () => {
  it("shows declared work separately from observed activity and questions without submitting anything", async () => {
    const f = fixture(); render(<NativeTeamWorkspace {...f.props} />);
    await screen.findByText(/Observed: Turn running/);
    expect(screen.getByText(/Observed worker question: awaiting User input/)).toBeInTheDocument();
    expect(screen.getAllByText(/Declared assignment/)).toHaveLength(2);
    expect(screen.getByText(/command exiting zero does not validate/)).toBeInTheDocument();
    expect(screen.getByText(/Native children and unrecorded activity are unknown/)).toBeInTheDocument();
    for (const fn of [f.api.previewTeamContext, f.api.reconcileTeamInbox, f.api.answerWorkerInput, f.api.prepareWorkerTurn, f.api.confirmWorkerTurn, f.api.stopWorkerTurn, f.api.prepareSupervisorTurn]) expect(fn).not.toHaveBeenCalled();
  });
  it("passes an exact native recipient and team revision when opening context", async () => {
    const f = fixture(); render(<NativeTeamWorkspace {...f.props} />);
    const button = await screen.findByRole("button", { name: `Inspect shared context for ${f.p.team!.approved!.assignments[0].workerId}` });
    await waitFor(() => expect(button).toBeEnabled()); fireEvent.click(button);
    expect(f.props.onOpenContext).toHaveBeenCalledExactlyOnceWith({ recipient: f.recipients.recipients[1], teamRevision: f.p.team!.revision });
    expect(f.api.previewTeamContext).not.toHaveBeenCalled();
  });
  it("opens existing action screens without copying their mutation controls", async () => {
    const f = fixture(); render(<NativeTeamWorkspace {...f.props} />); await screen.findByText(/Observed: Turn running/);
    fireEvent.click(screen.getByRole("button", { name: "Open tool requests and worker questions" }));
    fireEvent.click(screen.getByRole("button", { name: "Open worker turns and recovery" }));
    fireEvent.click(screen.getByRole("button", { name: "Open dependency input controls" }));
    expect(f.props.onNavigate.mock.calls).toEqual([["approvals"], ["worker-turns"], ["managed-workspaces"]]);
    expect(screen.queryByRole("button", { name: /^Run|^Stop|^Approve|^Submit answer/ })).not.toBeInTheDocument();
  });
  it("never calls an empty live status finished and retains clear unknown activity", async () => {
    const f = fixture(); f.api.getWorkerTurns.mockResolvedValue([]); render(<NativeTeamWorkspace {...f.props} />);
    await screen.findByText(/sampled approved plan has no assignment dependencies/);
    expect(screen.getAllByText(/Activity is unknown, not finished/)).toHaveLength(2);
    expect(screen.queryByText(/Observed: Turn owner ended/)).not.toBeInTheDocument();
    expect(screen.queryByText(/Observed worker question/)).not.toBeInTheDocument();
  });
  it("does not join a foreign generation or a question from another action", async () => {
    const f = fixture(); f.api.getWorkerTurns.mockResolvedValue([{ ...f.worker, assignmentGeneration: 99 }]);
    const mounted = render(<NativeTeamWorkspace {...f.props} />); await screen.findByText(/sampled approved plan has no assignment dependencies/);
    expect(screen.queryByText(/Observed: Turn running/)).not.toBeInTheDocument(); mounted.unmount();
    const g = fixture(); g.api.getWorkerInputRequests.mockResolvedValue([{ ...g.input, requests: [], actionId: "10000000-0000-4000-8000-000000000003" }]);
    render(<NativeTeamWorkspace {...g.props} />); await screen.findByText(/Observed: Turn running/);
    expect(screen.queryByText(/Observed worker question/)).not.toBeInTheDocument();
  });
  it("keeps navigation and healthy refresh available while worker activity never replies", async () => {
    const f = fixture(); f.api.getWorkerTurns.mockImplementation(() => new Promise<WorkerTurnView[]>(() => {}));
    render(<NativeTeamWorkspace {...f.props} />); await screen.findByText(/sampled approved plan has no assignment dependencies/);
    fireEvent.click(screen.getByRole("button", { name: "Refresh worker questions" }));
    await waitFor(() => expect(f.api.getWorkerInputRequests).toHaveBeenCalledTimes(2));
    expect(screen.getByRole("button", { name: "Retry worker activity" })).toBeEnabled();
    fireEvent.click(screen.getByRole("button", { name: "Open worker turns and recovery" })); expect(f.props.onNavigate).toHaveBeenCalledWith("worker-turns");
  });
  it("keeps status refresh independent of a hung plan refresh while exact context stays gated", async () => {
    const f = fixture(); render(<NativeTeamWorkspace {...f.props} />); await screen.findByText(/Observed: Turn running/);
    f.api.getProductionPlan.mockImplementation(() => new Promise<ProductionPlanView>(() => {}));
    fireEvent.click(screen.getByRole("button", { name: "Refresh selected plan" }));
    expect(screen.getByText(/Showing the previously read team/)).toBeInTheDocument();
    const questions = screen.getByRole("button", { name: "Refresh worker questions" }); expect(questions).toBeEnabled();
    fireEvent.click(questions); await waitFor(() => expect(f.api.getWorkerInputRequests).toHaveBeenCalledTimes(2));
    expect(screen.getByRole("button", { name: `Inspect shared context for ${f.p.team!.supervisorId}` })).toBeDisabled();
    expect(f.api.previewTeamContext).not.toHaveBeenCalled();
  });
  it("shows a stale lane after refresh failure while preserving its prior observed record", async () => {
    const f = fixture(); render(<NativeTeamWorkspace {...f.props} />); await screen.findByText(/Observed: Turn running/);
    f.api.getWorkerTurns.mockRejectedValueOnce(new Error("private source path"));
    fireEvent.click(screen.getByRole("button", { name: "Refresh worker activity" }));
    await screen.findByText(/Worker activity: unavailable; any retained observation is stale/);
    expect(screen.getByText(/Observed: Turn running/)).toBeInTheDocument(); expect(screen.queryByText(/private source path/)).not.toBeInTheDocument();
  });
  it("does not accept an old project's pending plan after navigation", async () => {
    const f = fixture(), delayed = deferred<ProductionPlanView>(); f.api.getProductionPlan.mockReturnValueOnce(delayed.promise);
    const mounted = render(<NativeTeamWorkspace {...f.props} />);
    const other = "10000000-0000-4000-8000-000000000004";
    f.api.getProductionPlan.mockResolvedValue({ projectId: other, selection: null, team: null, executionEligible: false, executionDetail: "No execution authority" });
    mounted.rerender(<NativeTeamWorkspace {...f.props} projectId={other} projectRevision={2} />);
    await screen.findByText(/No conversation is selected/); await act(async () => delayed.resolve(f.p));
    expect(screen.queryByRole("heading", { name: f.p.team!.objective })).not.toBeInTheDocument(); expect(f.api.getWorkerTurns).not.toHaveBeenCalled();
  });
  it("requires explicit recipient selection and compilation on a directly opened Context page", async () => {
    const f = fixture(); render(<NativeTeamWorkspace {...f.props} mode="context" />);
    const selector = await screen.findByRole("combobox", { name: "Production context recipient" });
    await waitFor(() => expect(selector).toBeEnabled()); expect(selector).toHaveValue("");
    expect(screen.queryByRole("button", { name: "Compile shared context preview" })).not.toBeInTheDocument();
    fireEvent.change(selector, { target: { value: f.recipients.recipients[0].agentId } });
    expect(screen.getByRole("button", { name: "Compile shared context preview" })).toBeEnabled(); expect(f.api.previewTeamContext).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Compile shared context preview" }));
    await waitFor(() => expect(f.api.previewTeamContext).toHaveBeenCalledWith({ recipient: f.recipients.recipients[0], expectedTeamRevision: f.p.team!.revision, after: null, limit: 16, maxBytes: 32768, excludedEventIds: [] }));
  });
  it("refuses a retained context target after its plan or conversation changes", async () => {
    const f = fixture(), target: TeamContextTarget = { recipient: { ...f.recipients.recipients[0], conversationId: "10000000-0000-4000-8000-000000000009" }, teamRevision: f.p.team!.revision };
    render(<NativeTeamWorkspace {...f.props} mode="context" target={target} />);
    await screen.findByText(/original recipient is not verified/);
    await waitFor(() => expect(f.api.getTeamInboxRecipients).toHaveBeenCalledOnce());
    expect(screen.queryByRole("button", { name: "Compile shared context preview" })).not.toBeInTheDocument(); expect(f.api.previewTeamContext).not.toHaveBeenCalled();
  });
  it("focuses the destination heading only on explicit context navigation, never on background reads", async () => {
    const f = fixture(), target = { recipient: f.recipients.recipients[0], teamRevision: f.p.team!.revision };
    render(<NativeTeamWorkspace {...f.props} mode="context" target={target} />);
    const heading = screen.getByRole("heading", { name: "Production shared context" }); expect(heading).toHaveFocus();
    const button = screen.getByRole("button", { name: "Open plan and supervisor requests" }); button.focus();
    await screen.findByRole("button", { name: "Compile shared context preview" }); expect(button).toHaveFocus();
    fireEvent.click(screen.getByRole("button", { name: "Refresh recipient identities" }));
    await waitFor(() => expect(f.api.getTeamInboxRecipients).toHaveBeenCalledTimes(2)); expect(button).toHaveFocus();
  });
  it("supports StrictMode effect replay without losing its read owner", async () => {
    const f = fixture(); render(<StrictMode><NativeTeamWorkspace {...f.props} /></StrictMode>);
    await screen.findByText(/Observed: Turn running/); expect(within(screen.getByRole("region", { name: "Native agent roster" })).getAllByRole("article")).toHaveLength(3);
  });
  it("does not invoke native reads in browser preview", () => {
    const f = fixture(); render(<NativeTeamWorkspace {...f.props} api={{ ...f.api, transport: "browser-preview" }} />);
    expect(screen.getByText(/Native team observations require/)).toBeInTheDocument(); expect(f.api.getProductionPlan).not.toHaveBeenCalled();
  });
});
