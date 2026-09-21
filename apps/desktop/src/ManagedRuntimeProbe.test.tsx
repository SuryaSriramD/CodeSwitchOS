import { act, fireEvent, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import type { ManagedProbeObservation, ManagedRuntimeProbeView, StartManagedRuntimeProbeRequest, WorkspaceExecutorView } from "@codeswitchos/shared";
import { ManagedRuntimeProbe } from "./ManagedRuntimeProbe";
import { retainProbeView, validateProbeView } from "./managed-probe-validation";

const id = (n: number) => `00000000-0000-4000-8000-${n.toString(16).padStart(12, "0")}`;
const job = (n = 1): WorkspaceExecutorView => ({ revision: 9, phase: "ready", live: true, cancellationRequested: false, error: null,
  job: { revision: 8, jobId: id(n), projectId: id(101), teamId: id(102), workspaceId: id(103), captureId: id(104), snapshotId: "snapshot",
    captureDigest: "a".repeat(64), volumeId: id(105), volumeSizeMib: 4096, stage: "prepared", status: "prepared", executionEligible: false,
    originatingCore: id(106), originatingGeneration: 1, request: { commandId: id(107), selection: { expectedProjectId: id(101), expectedSelectionRevision: 2, expectedTeamId: id(102) },
      approvedPlanRevision: 1, approvedPlanHash: "b".repeat(64), assignmentId: id(108), assignmentGeneration: 1, expectedCaptureSelectionRevision: 3, expectedRevision: 0 } } });
const request = (n = 1): StartManagedRuntimeProbeRequest => ({ commandId: id(201), probeId: id(202), jobId: id(n), expectedJobRevision: 8 });
function view(r = request(), fields: Partial<ManagedRuntimeProbeView> = {}): ManagedRuntimeProbeView {
  return { request: r, controlRevision: 2, phase: "queued", live: true, stopRequested: false, persistencePending: false, retryableBeforeIntent: false, issue: null, executionAvailable: false,
    history: { request: r, binding: { jobId: r.jobId, jobRevision: r.expectedJobRevision, projectId: id(101), teamId: id(102), teamRevision: 5, selectionRevision: 2,
      workspaceId: id(103), assignmentId: id(108), assignmentGeneration: 1, approvedPlanRevision: 1, approvedPlanHash: "b".repeat(64), provider: "codex" },
      authorizationRevision: 1, originatingCore: id(106), originatingGeneration: 1, stopRequested: false, stopCommandId: null,
      record: null, executionAvailable: false, historyOnly: true }, ...fields };
}
function observation(): ManagedProbeObservation {
  return { revision: 12, probeId: id(202), phase: "uncertain", lifecycleId: id(203), processId: 123, frameCount: 5, writtenFrames: 5, responseCount: 4,
    stdoutBytes: 720, stderrBytes: 10, filesRemeasuredEqual: true, executionAvailable: false, fault: "persistenceFailed",
    facts: { authentication: "authenticated", authMode: "subscription", accountFingerprint: "c".repeat(64), accountReportsEqual: true, modelRequestsSent: 0,
      credentialPrecedenceVerified: false, executionEligible: false, configuration: { sandbox: "workspaceWrite", approval: "onRequest", forcedLogin: "chatgpt", modelProvider: "openai",
        workspaceNetworkAccess: null, customProvidersPresent: false, mcpConfigurationPresent: null, hooksConfigurationPresent: false } },
    terminal: { reason: "processExited", processId: 123, exitCode: 0, signal: null, cleanup: "processGroupStopCompleted", descendantQuiescenceVerified: false, workspaceReconciled: false,
      stream: { lastSequence: 15, stdoutBytes: 720, stderrBytes: 10, inputBytes: 400, inputClosed: true, complete: true } } };
}
const native = () => ({ transport: "native" as const, getManagedRuntimeProbe: vi.fn().mockResolvedValue(null),
  startManagedRuntimeProbe: vi.fn().mockImplementation(async (r: StartManagedRuntimeProbeRequest) => view(r)),
  stopManagedRuntimeProbe: vi.fn() });
function deferred<T>() { let resolve!: (v: T) => void; let reject!: (v: unknown) => void; const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; }); return { promise, resolve, reject }; }
const check = () => userEvent.click(screen.getByRole("button", { name: "Check saved probe status" }));
const start = () => userEvent.click(screen.getByRole("button", { name: "Start fixed zero-model probe" }));

function stopped(r: StartManagedRuntimeProbeRequest, commandId: string) {
  const v = view(r, { controlRevision: 5, phase: "stopping", stopRequested: true });
  v.history = { ...v.history!, authorizationRevision: 2, stopRequested: true, stopCommandId: commandId };
  return v;
}

describe("managed runtime probe controls", () => {
  it("has no mount effects and requires an explicit current saved-status check before fixed Start", async () => {
    const api = native(); render(<ManagedRuntimeProbe api={api} job={job()} ownerFresh selectionKey="current" />);
    expect(api.getManagedRuntimeProbe).not.toHaveBeenCalled(); expect(api.startManagedRuntimeProbe).not.toHaveBeenCalled();
    expect(screen.getByRole("button", { name: "Start fixed zero-model probe" })).toBeDisabled();
    await check(); await start();
    expect(api.getManagedRuntimeProbe).toHaveBeenCalledExactlyOnceWith({ jobId: id(1) });
    expect(api.startManagedRuntimeProbe).toHaveBeenCalledExactlyOnceWith({ commandId: expect.any(String), probeId: expect.any(String), jobId: id(1), expectedJobRevision: 8 });
    expect(screen.getByText(/Probe queued with/)).toBeInTheDocument();
    expect(screen.getByText(/Execution and native qualification remain unavailable/)).toBeInTheDocument();
  });
  it.each(["stale", "ended", "other project"])("cannot start from %s workspace scope or reconstruct an owner", async reason => {
    const api = native(); render(<ManagedRuntimeProbe api={api} job={reason === "ended" ? { ...job(), live: false, phase: "ended" } : job()}
      ownerFresh={reason !== "stale"} selectionKey={reason === "other project" ? null : "current"} />);
    await check(); expect(screen.getByRole("button", { name: "Start fixed zero-model probe" })).toBeDisabled();
    expect(api.startManagedRuntimeProbe).not.toHaveBeenCalled(); expect(screen.getByText(/Saved metadata cannot restore ownership/)).toBeInTheDocument();
  });
  it("checks a lost Start before exact retry and never replaces either request identity", async () => {
    const api = native(); api.startManagedRuntimeProbe.mockRejectedValueOnce(new Error("private runtime/path"));
    render(<ManagedRuntimeProbe api={api} job={job()} ownerFresh selectionKey="current" />);
    await check(); await start(); const original = api.startManagedRuntimeProbe.mock.calls[0][0];
    expect(screen.getByRole("button", { name: "Retry exact probe Start" })).toBeDisabled();
    expect(screen.queryByText(/private runtime/)).not.toBeInTheDocument();
    await check(); await userEvent.click(screen.getByRole("button", { name: "Retry exact probe Start" }));
    expect(api.startManagedRuntimeProbe.mock.calls[1][0]).toEqual(original);
    expect(screen.queryByRole("button", { name: /Start fixed|Retry exact probe Start/ })).not.toBeInTheDocument();
  });
  it("recovers a saved Start without invoking Start again", async () => {
    const api = native(); api.startManagedRuntimeProbe.mockRejectedValueOnce("lost");
    render(<ManagedRuntimeProbe api={api} job={job()} ownerFresh selectionKey="current" />);
    await check(); await start(); const original = api.startManagedRuntimeProbe.mock.calls[0][0];
    api.getManagedRuntimeProbe.mockResolvedValueOnce(view(original)); await check();
    expect(api.startManagedRuntimeProbe).toHaveBeenCalledOnce(); expect(screen.getByText(/Probe queued with/)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /Retry exact probe Start/ })).not.toBeInTheDocument();
  });
  it.each([true, false])("retains in-flight ownership across remount and notifies the new subscriber, success=%s", async succeeds => {
    const api = native(); const pending = deferred<ManagedRuntimeProbeView>(); api.startManagedRuntimeProbe.mockReturnValueOnce(pending.promise);
    const first = render(<ManagedRuntimeProbe api={api} job={job()} ownerFresh selectionKey="current" />); await check(); await start();
    const original = api.startManagedRuntimeProbe.mock.calls[0][0]; first.unmount(); render(<ManagedRuntimeProbe api={api} job={job()} ownerFresh selectionKey="current" />);
    expect(screen.getByRole("button", { name: "Starting probe…" })).toBeDisabled();
    await act(async () => { if (succeeds) pending.resolve(view(original)); else pending.reject("lost"); });
    if (succeeds) expect(screen.getByText(/Probe queued with/)).toBeInTheDocument();
    else expect(screen.getByRole("button", { name: "Retry exact probe Start" })).toBeDisabled();
    expect(api.startManagedRuntimeProbe).toHaveBeenCalledOnce();
  });
  it("allows immediate Stop during a pending Start and ignores its later pre-Stop reply", async () => {
    const api = native(); const pending = deferred<ManagedRuntimeProbeView>(); api.startManagedRuntimeProbe.mockReturnValueOnce(pending.promise);
    api.stopManagedRuntimeProbe.mockImplementation(async s => stopped(api.startManagedRuntimeProbe.mock.calls[0][0], s.commandId));
    render(<ManagedRuntimeProbe api={api} job={job()} ownerFresh selectionKey="current" />); await check(); await start();
    await userEvent.click(screen.getByRole("button", { name: "Stop probe" }));
    const original = api.startManagedRuntimeProbe.mock.calls[0][0];
    expect(api.stopManagedRuntimeProbe.mock.calls[0][0]).toEqual({ commandId: expect.any(String), probeId: original.probeId, jobId: original.jobId });
    await act(async () => pending.resolve(view(original)));
    expect(screen.getByText(/The original Stop request is saved/)).toBeInTheDocument();
    expect(screen.getByText(/Stop requested; waiting/)).toBeInTheDocument();
    expect(screen.queryByText(/Probe queued with/)).not.toBeInTheDocument();
  });
  it("requires a saved read before retrying the same Stop, including after navigation", async () => {
    const api = native(); api.getManagedRuntimeProbe.mockResolvedValue(view()); api.stopManagedRuntimeProbe.mockRejectedValueOnce("lost stop");
    const first = render(<ManagedRuntimeProbe api={api} job={job()} ownerFresh selectionKey="current" />); await check();
    await userEvent.click(screen.getByRole("button", { name: "Stop probe" })); const original = api.stopManagedRuntimeProbe.mock.calls[0][0];
    first.unmount(); render(<ManagedRuntimeProbe api={api} job={job()} ownerFresh={false} selectionKey={null} />);
    expect(screen.getByRole("button", { name: "Retry exact probe Stop" })).toBeDisabled();
    await check(); api.stopManagedRuntimeProbe.mockResolvedValueOnce(stopped(request(), original.commandId));
    await userEvent.click(screen.getByRole("button", { name: "Retry exact probe Stop" }));
    expect(api.stopManagedRuntimeProbe.mock.calls[1][0]).toEqual(original);
    expect(screen.getByText(/The original Stop request is saved/)).toBeInTheDocument();
  });
  it("does not treat an in-memory Stop latch as a durable Stop acknowledgment", async () => {
    const api = native(); api.getManagedRuntimeProbe.mockResolvedValue(view());
    api.stopManagedRuntimeProbe.mockResolvedValue(view(request(), { controlRevision: 3, phase: "stopping", stopRequested: true, persistencePending: true }));
    render(<ManagedRuntimeProbe api={api} job={job()} ownerFresh selectionKey="current" />); await check();
    await userEvent.click(screen.getByRole("button", { name: "Stop probe" }));
    expect(screen.queryByText(/The original Stop request is saved/)).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Retry exact probe Stop" })).toBeDisabled();
    const command = api.stopManagedRuntimeProbe.mock.calls[0][0].commandId;
    api.getManagedRuntimeProbe.mockResolvedValueOnce(stopped(request(), command)); await check();
    expect(screen.getByText(/The original Stop request is saved/)).toBeInTheDocument(); expect(api.stopManagedRuntimeProbe).toHaveBeenCalledOnce();
  });
  it("renders bounded partial historical facts with their original project and no eligibility", async () => {
    const api = native(); const saved = view(request(), { controlRevision: 0, phase: "history", live: false, issue: "untrusted private raw error" }); saved.history!.record = observation();
    api.getManagedRuntimeProbe.mockResolvedValue(saved);
    render(<ManagedRuntimeProbe api={api} job={job()} ownerFresh={false} selectionKey={null} />); await check();
    expect(screen.getByText("Partial observed facts")).toBeInTheDocument();
    expect(screen.getByText(/Model requests sent: 0/)).toBeInTheDocument(); expect(screen.getByText(/Lifecycle/)).toBeInTheDocument();
    expect(screen.queryByText(/untrusted private/)).not.toBeInTheDocument(); expect(screen.queryByRole("button", { name: /Start fixed/ })).not.toBeInTheDocument();
    expect(api.startManagedRuntimeProbe).not.toHaveBeenCalled();
  });
  it("fences late job and API reads from enabling a different selection", async () => {
    const api = native(); const pending = deferred<ManagedRuntimeProbeView | null>(); api.getManagedRuntimeProbe.mockReturnValueOnce(pending.promise);
    const rendered = render(<ManagedRuntimeProbe api={api} job={job()} ownerFresh selectionKey="current" />); await check();
    rendered.rerender(<ManagedRuntimeProbe api={api} job={job(2)} ownerFresh selectionKey="current" />);
    await act(async () => pending.resolve(null)); expect(screen.getByRole("button", { name: "Start fixed zero-model probe" })).toBeDisabled();
    const other = native(); rendered.rerender(<ManagedRuntimeProbe api={other} job={job()} ownerFresh selectionKey="current" />);
    expect(screen.getByRole("button", { name: "Start fixed zero-model probe" })).toBeDisabled(); expect(other.getManagedRuntimeProbe).not.toHaveBeenCalled();
  });
  it("does not use a late null read to remove a newly requested Stop or known intent", async () => {
    const api = native(); api.getManagedRuntimeProbe.mockResolvedValueOnce(view()); const pending = deferred<ManagedRuntimeProbeView | null>();
    render(<ManagedRuntimeProbe api={api} job={job()} ownerFresh selectionKey="current" />); await check();
    api.getManagedRuntimeProbe.mockReturnValueOnce(pending.promise); await check();
    api.stopManagedRuntimeProbe.mockImplementation(async s => stopped(request(), s.commandId)); await userEvent.click(screen.getByRole("button", { name: "Stop probe" }));
    await act(async () => pending.resolve(null));
    expect(screen.getByText(/The original Stop request is saved/)).toBeInTheDocument(); expect(screen.queryByRole("button", { name: /Start fixed/ })).not.toBeInTheDocument();
  });
  it("requires a new status check after remount or leaving and returning to the same selection", async () => {
    const api = native(); const first = render(<ManagedRuntimeProbe api={api} job={job()} ownerFresh selectionKey="current" />); await check();
    expect(screen.getByRole("button", { name: "Start fixed zero-model probe" })).toBeEnabled();
    first.rerender(<ManagedRuntimeProbe api={api} job={job()} ownerFresh selectionKey={null} />);
    first.rerender(<ManagedRuntimeProbe api={api} job={job()} ownerFresh selectionKey="current" />);
    expect(screen.getByRole("button", { name: "Start fixed zero-model probe" })).toBeDisabled();
    await check(); first.unmount(); render(<ManagedRuntimeProbe api={api} job={job()} ownerFresh selectionKey="current" />);
    expect(screen.getByRole("button", { name: "Start fixed zero-model probe" })).toBeDisabled(); expect(api.startManagedRuntimeProbe).not.toHaveBeenCalled();
  });
  it("keeps an unresolved Stop historical after restart without recreating its control lane", async () => {
    const api = native(); api.getManagedRuntimeProbe.mockResolvedValue(view());
    api.stopManagedRuntimeProbe.mockResolvedValue(view(request(), { controlRevision: 3, phase: "stopping", stopRequested: true, persistencePending: true }));
    render(<ManagedRuntimeProbe api={api} job={job()} ownerFresh selectionKey="current" />); await check();
    await userEvent.click(screen.getByRole("button", { name: "Stop probe" }));
    api.getManagedRuntimeProbe.mockResolvedValueOnce(view(request(), { controlRevision: 0, phase: "history", live: false })); await check();
    expect(screen.getByRole("button", { name: "Retry exact probe Stop" })).toBeDisabled();
    expect(screen.getByText(/Historical records cannot recreate a Stop lane/)).toBeInTheDocument(); expect(api.stopManagedRuntimeProbe).toHaveBeenCalledOnce();
  });
  it("rejects a foreign request found after a lost Start and does not clear its retained identity", async () => {
    const api = native(); api.startManagedRuntimeProbe.mockRejectedValueOnce("lost");
    render(<ManagedRuntimeProbe api={api} job={job()} ownerFresh selectionKey="current" />); await check(); await start();
    api.getManagedRuntimeProbe.mockResolvedValueOnce(view()); await check();
    expect(screen.getByRole("button", { name: "Retry exact probe Start" })).toBeDisabled();
    expect(screen.getByRole("alert")).toHaveTextContent(/could not be verified/); expect(api.startManagedRuntimeProbe).toHaveBeenCalledOnce();
  });
  it("rearms a previously observed Preparing lane only after fresh no-intent proof and explicit original retry", async () => {
    const api = native(); const firstReply = deferred<ManagedRuntimeProbeView>(); api.startManagedRuntimeProbe.mockReturnValueOnce(firstReply.promise);
    render(<ManagedRuntimeProbe api={api} job={job()} ownerFresh selectionKey="current" />); await check(); await start();
    const original = api.startManagedRuntimeProbe.mock.calls[0][0];
    api.getManagedRuntimeProbe.mockResolvedValueOnce(view(original, { controlRevision: 1, phase: "preparing", history: null })); await check();
    await act(async () => firstReply.reject("pre-intent measurement failure"));
    expect(screen.queryByRole("button", { name: /Retry.*Start/ })).not.toBeInTheDocument();
    api.getManagedRuntimeProbe.mockResolvedValueOnce(view(original, { controlRevision: 3, phase: "interrupted", live: false, history: null, retryableBeforeIntent: true }));
    await check(); expect(api.startManagedRuntimeProbe).toHaveBeenCalledOnce();
    api.startManagedRuntimeProbe.mockResolvedValueOnce(view(original, { controlRevision: 6 }));
    await userEvent.click(screen.getByRole("button", { name: "Retry original pre-intent Start" }));
    expect(api.startManagedRuntimeProbe.mock.calls[1][0]).toEqual(original);
    expect(screen.getByText(/Probe queued with/)).toBeInTheDocument();
  });
  it.each([true, false])("keeps explicit rearm pending across an old status read and requires new proof after failure, success=%s", async succeeds => {
    const api = native(); const interrupted = view(request(), { controlRevision: 3, phase: "interrupted", live: false, history: null, retryableBeforeIntent: true });
    api.getManagedRuntimeProbe.mockResolvedValue(interrupted); const retry = deferred<ManagedRuntimeProbeView>(); api.startManagedRuntimeProbe.mockReturnValueOnce(retry.promise);
    render(<ManagedRuntimeProbe api={api} job={job()} ownerFresh selectionKey="current" />); await check();
    await userEvent.click(screen.getByRole("button", { name: "Retry original pre-intent Start" }));
    await check(); expect(screen.getByRole("button", { name: "Starting probe…" })).toBeDisabled();
    await act(async () => { if (succeeds) retry.resolve(view(request(), { controlRevision: 6 })); else retry.reject("retry reply lost"); });
    if (succeeds) {
      expect(screen.getByText(/Probe queued with/)).toBeInTheDocument();
      expect(screen.queryByRole("button", { name: /Retry.*Start/ })).not.toBeInTheDocument();
    } else expect(screen.getByRole("button", { name: "Retry original pre-intent Start" })).toBeDisabled();
    expect(api.startManagedRuntimeProbe).toHaveBeenCalledOnce();
  });
  it("recovers the saved live result of an explicit pre-intent retry whose reply was lost", async () => {
    const api = native(); api.getManagedRuntimeProbe.mockResolvedValueOnce(view(request(), { controlRevision: 3, phase: "interrupted", live: false, history: null, retryableBeforeIntent: true }));
    api.startManagedRuntimeProbe.mockRejectedValueOnce("retry reply lost");
    render(<ManagedRuntimeProbe api={api} job={job()} ownerFresh selectionKey="current" />); await check();
    await userEvent.click(screen.getByRole("button", { name: "Retry original pre-intent Start" }));
    expect(api.startManagedRuntimeProbe).toHaveBeenCalledExactlyOnceWith(request());
    expect(screen.getByRole("button", { name: "Retry original pre-intent Start" })).toBeDisabled();
    api.getManagedRuntimeProbe.mockResolvedValueOnce(view(request(), { controlRevision: 6 })); await check();
    expect(screen.getByText(/Probe queued with/)).toBeInTheDocument(); expect(api.startManagedRuntimeProbe).toHaveBeenCalledOnce();
  });
  it.each(["unknown read", "saved intent", "Stop", "pending persistence"])("does not rearm after %s", async condition => {
    const api = native(); const interrupted = view(request(), { controlRevision: 3, phase: "interrupted", live: false, history: null });
    api.getManagedRuntimeProbe.mockResolvedValueOnce(interrupted);
    render(<ManagedRuntimeProbe api={api} job={job()} ownerFresh selectionKey="current" />); await check();
    if (condition === "unknown read") api.getManagedRuntimeProbe.mockRejectedValueOnce("database unavailable");
    else if (condition === "saved intent") api.getManagedRuntimeProbe.mockResolvedValueOnce(view(request(), { controlRevision: 4, phase: "interrupted", live: false }));
    else if (condition === "Stop") api.getManagedRuntimeProbe.mockResolvedValueOnce({ ...interrupted, controlRevision: 4, stopRequested: true });
    else api.getManagedRuntimeProbe.mockResolvedValueOnce({ ...interrupted, controlRevision: 4, persistencePending: true });
    await check(); expect(screen.queryByRole("button", { name: /Retry.*Start|Start fixed/ })).not.toBeInTheDocument();
    expect(api.startManagedRuntimeProbe).not.toHaveBeenCalled();
  });
  it("a local unresolved Stop blocks even a fresh reported pre-intent retry proof", async () => {
    const api = native(); api.startManagedRuntimeProbe.mockRejectedValueOnce("failed before intent"); api.stopManagedRuntimeProbe.mockRejectedValueOnce("not found yet");
    render(<ManagedRuntimeProbe api={api} job={job()} ownerFresh selectionKey="current" />); await check(); await start();
    const original = api.startManagedRuntimeProbe.mock.calls[0][0]; await userEvent.click(screen.getByRole("button", { name: "Stop probe" }));
    api.getManagedRuntimeProbe.mockResolvedValueOnce(view(original, { controlRevision: 3, phase: "interrupted", live: false, history: null, retryableBeforeIntent: true }));
    await check(); expect(screen.queryByRole("button", { name: /Retry.*Start|Start fixed/ })).not.toBeInTheDocument(); expect(api.startManagedRuntimeProbe).toHaveBeenCalledOnce();
  });
  it("bounds retained jobs at 64 without discarding prior intent identities", async () => {
    const api = native(); const rendered = render(<ManagedRuntimeProbe api={api} job={job()} ownerFresh selectionKey="current" />);
    for (let n = 1; n <= 64; n++) {
      rendered.rerender(<ManagedRuntimeProbe api={api} job={job(n)} ownerFresh selectionKey="current" />);
      // This regression targets retention bounds, not 64 repeated pointer/focus
      // sequences. Flush each explicit click and its mocked read without timers.
      await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Check saved probe status" })); });
    }
    rendered.rerender(<ManagedRuntimeProbe api={api} job={job(65)} ownerFresh selectionKey="current" />);
    expect(screen.getByRole("button", { name: "Check saved probe status" })).toBeDisabled();
    expect(screen.getByText(/64-job retained-request limit/)).toBeInTheDocument(); expect(api.getManagedRuntimeProbe).toHaveBeenCalledTimes(64);
  });
  it("has no native calls in browser preview", () => {
    const api = { ...native(), transport: "browser-preview" as const }; render(<ManagedRuntimeProbe api={api} job={job()} ownerFresh selectionKey="current" />);
    expect(screen.queryByRole("button")).not.toBeInTheDocument(); expect(api.getManagedRuntimeProbe).not.toHaveBeenCalled();
  });
});

describe("managed probe bounded response validation", () => {
  it.each(["foreign project", "oversized frames", "execution", "stop mismatch", "unbounded issue", "invalid model facts", "incomplete terminal"])("rejects %s", kind => {
    const v = view();
    if (kind === "foreign project") v.history!.binding.projectId = id(999);
    else if (kind === "oversized frames") { v.history!.record = observation(); v.history!.record.frameCount = 6; }
    else if (kind === "execution") Object.assign(v, { executionAvailable: true });
    else if (kind === "stop mismatch") v.history!.stopRequested = true;
    else if (kind === "unbounded issue") v.issue = "a".repeat(513);
    else if (kind === "incomplete terminal") { v.history!.record = observation(); v.history!.record.terminal!.stream!.complete = false; }
    else { v.history!.record = observation(); Object.assign(v.history!.record.facts!, { modelRequestsSent: 1 }); }
    expect(() => validateProbeView(v, job().job)).toThrow();
  });
  it("requires explicit exact control-revision rearm to accept a live response after no-intent interruption", () => {
    const prior = view(request(), { phase: "interrupted", live: false, history: null, controlRevision: 3, retryableBeforeIntent: true });
    const next = view(request(), { controlRevision: 6 });
    expect(retainProbeView(prior, next)).toBe(prior);
    expect(retainProbeView(prior, next, 2)).toBe(prior);
    expect(retainProbeView(prior, next, 3)).toBe(next);
    expect(retainProbeView({ ...prior, retryableBeforeIntent: false, history: next.history }, next, 3)).not.toBe(next);
    expect(() => validateProbeView({ ...next, retryableBeforeIntent: true }, job().job)).toThrow();
    expect(() => validateProbeView({ ...prior, stopRequested: true }, job().job)).toThrow();
  });
  it("retains only known fixed fields and never downgrades terminal or recorded revisions", () => {
    const v = view(request(), { phase: "ended", live: false, controlRevision: 20 }); v.history!.record = observation();
    const clean = validateProbeView(Object.assign(v, { rawOutput: "private", arbitrary: Array(1000).fill("unused") }), job().job);
    expect(clean).not.toHaveProperty("rawOutput"); expect(clean).not.toHaveProperty("arbitrary");
    expect(retainProbeView(clean, view())).toBe(clean);
    const restarted = validateProbeView({ ...v, phase: "history", controlRevision: 0 }, job().job);
    expect(retainProbeView(clean, restarted)).toEqual(restarted);
  });
});
