import { StrictMode } from "react";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ScmDiff, ScmOperation, ScmOperationRequest, ScmStatus } from "@codeswitchos/shared";
import { SourceControl, SourceControlDiff } from "./SourceControl";
import { sourceControlOwner, type ScmApi } from "./source-control-owner";
import sourceControlWire from "./__fixtures__/source-control-desktop-wire.json";

const projectId = "project-one", repositoryId = "repo-one";
function status(overrides: Partial<ScmStatus> = {}): ScmStatus {
  return { projectId, projectRevision: 3, repositoryId, rootPath: "/projects/one", branch: "main", head: "abc123", stateToken: "state-one",
    entries: [{ path: "src/both.ts", oldPath: null, indexStatus: "M", worktreeStatus: "M", conflicted: false },
      { path: "new.txt", oldPath: null, indexStatus: "?", worktreeStatus: "?", conflicted: false }],
    branches: [{ name: "main", current: true }, { name: "feature", current: false }], remotes: ["origin", "backup"], upstream: "origin/main", ahead: 1, behind: 0,
    workingCopies: [{ id: repositoryId, name: "Original project", path: "/projects/one", kind: "original", writable: true, blockedReason: null }],
    writable: true, writeBlockedReason: null, observedAt: "2026-09-22T12:00:00Z", ...overrides };
}
function diff(overrides: Partial<ScmDiff> = {}): ScmDiff {
  return { projectId, projectRevision: 3, repositoryId, stateToken: "state-one", path: "src/both.ts", layer: "working",
    patch: "diff --git a/src/both.ts b/src/both.ts\n--- a/src/both.ts\n+++ b/src/both.ts\n@@ -1 +1 @@\n-before text\n+after text\n",
    before: "before text\n", after: "after text\n", binary: false, truncated: false, ...overrides };
}
function receipt(request: ScmOperationRequest, phase: ScmOperation["phase"] = "succeeded"): ScmOperation {
  return { requestId: request.requestId, projectId: request.expectedProjectId, repositoryId: request.repositoryId, kind: request.action.kind,
    phase, message: phase === "succeeded" ? "Git operation completed." : "Git operation is running.", output: "", startedAt: "2026-09-22T12:00:00Z", finishedAt: phase === "running" ? null : "2026-09-22T12:00:01Z" };
}
function deferred<T>() { let resolve!: (value: T) => void; let reject!: (error: unknown) => void; const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; }); return { promise, resolve, reject }; }
function fixture(view = status()) {
  const api = { transport: "native" as const,
    getSourceControlStatus: vi.fn().mockResolvedValue(view),
    getSourceControlDiff: vi.fn().mockImplementation(async request => diff({ ...request, projectId: request.expectedProjectId, projectRevision: request.expectedProjectRevision })),
    startSourceControlOperation: vi.fn().mockImplementation(async (request: ScmOperationRequest) => receipt(request)),
    getSourceControlOperation: vi.fn().mockResolvedValue(null),
  };
  const props = { api, projectId: view.projectId, projectRevision: view.projectRevision, active: true, onDiff: vi.fn(), onStatus: vi.fn() };
  return { api, props };
}
async function loaded() { await screen.findByRole("button", { name: "Stage new.txt" }); await waitFor(() => expect(screen.getByRole("button", { name: "Refresh source control" })).toBeEnabled()); }
afterEach(() => { cleanup(); vi.useRealTimers(); vi.restoreAllMocks(); vi.unstubAllGlobals(); });

describe("source control panel", () => {
  it("accepts the real Rust status, diff and operation serialization through owner validation", async () => {
    // Captured from native current_project_alias_opaque_ids_diff_and_wire_contract,
    // which operates on a disposable Git repository. Keep the wire payload intact.
    const wire = sourceControlWire as unknown as { status: ScmStatus; diff: ScmDiff; operation: ScmOperation };
    const { props, api } = fixture(wire.status);
    api.getSourceControlDiff.mockResolvedValue(wire.diff);
    api.startSourceControlOperation.mockResolvedValue(wire.operation);
    vi.spyOn(crypto, "randomUUID").mockReturnValue(wire.operation.requestId as ReturnType<Crypto["randomUUID"]>);
    render(<SourceControl {...props} />);
    await waitFor(() => expect(screen.getByRole("button", { name: "Stage a.txt" })).toBeEnabled());
    expect(props.onStatus).toHaveBeenLastCalledWith(sourceControlWire.status);
    expect(api.getSourceControlStatus).toHaveBeenCalledWith({ expectedProjectId: wire.status.projectId, expectedProjectRevision: wire.status.projectRevision, repositoryId: "original" });
    fireEvent.click(screen.getByRole("button", { name: "View working diff for a.txt" }));
    await waitFor(() => expect(props.onDiff).toHaveBeenLastCalledWith(sourceControlWire.diff));
    expect(api.getSourceControlDiff).toHaveBeenCalledWith({ expectedProjectId: wire.status.projectId, expectedProjectRevision: wire.status.projectRevision, repositoryId: wire.status.repositoryId, stateToken: wire.status.stateToken, path: "a.txt", layer: "working" });
    fireEvent.click(screen.getByRole("button", { name: "Stage a.txt" }));
    await screen.findByText(wire.operation.message);
    expect(api.startSourceControlOperation).toHaveBeenCalledExactlyOnceWith({ expectedProjectId: wire.status.projectId, expectedProjectRevision: wire.status.projectRevision, repositoryId: wire.status.repositoryId, stateToken: wire.status.stateToken, requestId: wire.operation.requestId, action: { kind: "stage", paths: ["a.txt"] } });
    const owner = sourceControlOwner(api, wire.status.projectId);
    expect(owner.operation?.value).toEqual(sourceControlWire.operation);
    expect(owner.operation?.error).toBeNull();
    expect(owner.pending).toBe(false);
  });

  it("groups staged, working and conflicted paths without hiding partially staged files", async () => {
    const view = status(); view.entries.push({ path: "conflict.ts", oldPath: null, indexStatus: "U", worktreeStatus: "U", conflicted: true });
    const { props, api } = fixture(view); render(<SourceControl {...props} />); await loaded();
    expect(within(screen.getByRole("region", { name: "Staged changes" })).getByRole("button", { name: "View staged diff for src/both.ts" })).toBeInTheDocument();
    expect(within(screen.getByRole("region", { name: "Changes" })).getByRole("button", { name: "View working diff for src/both.ts" })).toBeInTheDocument();
    expect(within(screen.getByRole("region", { name: "Conflicts" })).getByRole("button", { name: "Stage resolution for conflict.ts" })).toBeInTheDocument();
    expect(screen.getAllByRole("button", { name: /View working diff for conflict.ts/ })).toHaveLength(1);
    expect(api.getSourceControlStatus).toHaveBeenCalledWith({ expectedProjectId: projectId, expectedProjectRevision: 3, repositoryId: "original" });
    expect(api.startSourceControlOperation).not.toHaveBeenCalled();
    fireEvent.change(screen.getByRole("textbox", { name: "Commit message" }), { target: { value: "Fix files" } });
    expect(screen.getByRole("button", { name: "Commit staged changes" })).toBeDisabled();
  });

  it("submits one exact staged path for duplicate clicks and checks a lost reply without replay", async () => {
    const { props, api } = fixture(), pending = deferred<ScmOperation>();
    api.startSourceControlOperation.mockImplementation(() => pending.promise);
    const mounted = render(<StrictMode><SourceControl {...props} /></StrictMode>); await loaded();
    const stage = screen.getByRole("button", { name: "Stage new.txt" });
    fireEvent.click(stage); fireEvent.click(stage);
    expect(api.startSourceControlOperation).toHaveBeenCalledOnce();
    const original = api.startSourceControlOperation.mock.calls[0][0];
    expect(original).toEqual({ expectedProjectId: projectId, expectedProjectRevision: 3, repositoryId, stateToken: "state-one", requestId: expect.any(String), action: { kind: "stage", paths: ["new.txt"] } });
    await act(async () => pending.reject(new Error("reply lost")));
    mounted.unmount();
    render(<SourceControl {...props} />);
    await waitFor(() => expect(api.getSourceControlOperation).toHaveBeenCalled());
    expect(api.getSourceControlOperation).toHaveBeenLastCalledWith({ expectedProjectId: projectId, expectedProjectRevision: 3, repositoryId, requestId: original.requestId });
    expect(screen.getByText(/No receipt is available/)).toBeInTheDocument();
    expect(api.startSourceControlOperation).toHaveBeenCalledOnce();
    api.getSourceControlOperation.mockResolvedValue(receipt(original));
    fireEvent.click(screen.getByRole("button", { name: "Check operation status" }));
    await screen.findByText("Git operation completed.");
    expect(api.startSourceControlOperation).toHaveBeenCalledOnce();
  });

  it("commits staged files only, retains drafts across remount and keeps a newer draft after success", async () => {
    const { props, api } = fixture(), pending = deferred<ScmOperation>();
    api.startSourceControlOperation.mockImplementation(() => pending.promise);
    const first = render(<SourceControl {...props} />); await loaded();
    fireEvent.change(screen.getByRole("textbox", { name: "Commit message" }), { target: { value: "First commit\n\nDetails" } });
    first.unmount(); render(<SourceControl {...props} />); await loaded();
    expect(screen.getByRole("textbox", { name: "Commit message" })).toHaveValue("First commit\n\nDetails");
    fireEvent.click(screen.getByRole("button", { name: "Commit staged changes" }));
    const request = api.startSourceControlOperation.mock.calls[0][0];
    expect(request.action).toEqual({ kind: "commit", message: "First commit\n\nDetails" });
    fireEvent.change(screen.getByRole("textbox", { name: "Commit message" }), { target: { value: "Next commit" } });
    await act(async () => pending.resolve(receipt(request)));
    expect(screen.getByRole("textbox", { name: "Commit message" })).toHaveValue("Next commit");
    expect(api.startSourceControlOperation).toHaveBeenCalledOnce();
  });

  it("does not offer commit when only unstaged changes exist", async () => {
    const { props } = fixture(status({ entries: [{ path: "new.txt", oldPath: null, indexStatus: "?", worktreeStatus: "?", conflicted: false }] }));
    render(<SourceControl {...props} />); await loaded();
    fireEvent.change(screen.getByRole("textbox", { name: "Commit message" }), { target: { value: "Not staged" } });
    expect(screen.getByRole("button", { name: "Commit staged changes" })).toBeDisabled();
  });

  it("restores a durable unfinished operation after a fresh renderer and reads with the current revision", async () => {
    const original: ScmOperationRequest = { expectedProjectId: projectId, expectedProjectRevision: 2, repositoryId, requestId: "saved-operation", stateToken: "older-state", action: { kind: "commit", message: "Saved commit" } };
    const { props, api } = fixture(status({ pendingOperation: { request: original, operation: receipt(original, "unknown") } }));
    render(<SourceControl {...props} />); await loaded();
    expect(screen.getByRole("button", { name: "Stage new.txt" })).toBeDisabled();
    expect(api.startSourceControlOperation).not.toHaveBeenCalled();
    api.getSourceControlOperation.mockResolvedValue(receipt(original, "failed"));
    api.getSourceControlStatus.mockResolvedValue(status({ stateToken: "after-recovery", pendingOperation: null }));
    fireEvent.click(screen.getByRole("button", { name: "Check operation status" }));
    await waitFor(() => expect(screen.getByRole("button", { name: "Stage new.txt" })).toBeEnabled());
    expect(api.getSourceControlOperation).toHaveBeenCalledWith({ expectedProjectId: projectId, expectedProjectRevision: 3, repositoryId, requestId: original.requestId });
    expect(sourceControlOwner(api, projectId).operation?.request).toEqual(original);
    expect(api.startSourceControlOperation).not.toHaveBeenCalled();
  });

  it("shows a definitive stale-state rejection and refreshes without retrying the rejected action", async () => {
    const { props, api } = fixture();
    api.startSourceControlOperation.mockImplementation(async request => ({ ...receipt(request, "failed"), message: "The working copy changed before this action could start." }));
    render(<SourceControl {...props} />); await loaded();
    api.getSourceControlStatus.mockResolvedValue(status({ stateToken: "external-change" }));
    fireEvent.click(screen.getByRole("button", { name: "Stage new.txt" }));
    await screen.findByText("The working copy changed before this action could start.");
    await waitFor(() => expect(screen.getByRole("button", { name: "Stage new.txt" })).toBeEnabled());
    expect(sourceControlOwner(api, projectId).status?.stateToken).toBe("external-change");
    expect(api.startSourceControlOperation).toHaveBeenCalledOnce();
  });

  it("selects authoritative working copies and preserves separate commit drafts", async () => {
    const copies = [...status().workingCopies, { id: "other-copy", name: "Feature worktree", path: "/projects/feature", kind: "worktree" as const, writable: true, blockedReason: null }];
    const { props, api } = fixture(status({ workingCopies: copies }));
    api.getSourceControlStatus.mockImplementation(async request => status({ workingCopies: copies, repositoryId: request.repositoryId === "original" ? repositoryId : request.repositoryId }));
    render(<SourceControl {...props} />); await loaded();
    fireEvent.change(screen.getByRole("textbox", { name: "Commit message" }), { target: { value: "Original draft" } });
    fireEvent.change(screen.getByRole("combobox", { name: "Working copy" }), { target: { value: "other-copy" } }); await loaded();
    expect(screen.getByRole("textbox", { name: "Commit message" })).toHaveValue("");
    expect(api.getSourceControlStatus).toHaveBeenLastCalledWith({ expectedProjectId: projectId, expectedProjectRevision: 3, repositoryId: "other-copy" });
    fireEvent.change(screen.getByRole("combobox", { name: "Working copy" }), { target: { value: repositoryId } }); await loaded();
    expect(screen.getByRole("textbox", { name: "Commit message" })).toHaveValue("Original draft");
    expect(api.startSourceControlOperation).not.toHaveBeenCalled();
  });

  it("pins diff reads to the selected layer and rejects foreign replies", async () => {
    const { props, api } = fixture();
    render(<SourceControl {...props} />); await loaded();
    fireEvent.click(screen.getByRole("button", { name: "View staged diff for src/both.ts" }));
    await waitFor(() => expect(props.onDiff).toHaveBeenLastCalledWith(expect.objectContaining({ layer: "staged", path: "src/both.ts" })));
    expect(api.getSourceControlDiff).toHaveBeenCalledWith({ expectedProjectId: projectId, expectedProjectRevision: 3, repositoryId, stateToken: "state-one", path: "src/both.ts", layer: "staged" });
    api.getSourceControlDiff.mockResolvedValue(diff({ projectId: "foreign" }));
    fireEvent.click(screen.getByRole("button", { name: "View working diff for src/both.ts" }));
    await screen.findByText(/diff no longer matches/);
    expect(props.onDiff).toHaveBeenLastCalledWith(null);
  });

  it("fences late project and diff replies when the selected project changes", async () => {
    const old = fixture(), next = fixture(status({ projectId: "project-two", projectRevision: 4 })), pending = deferred<ScmDiff>();
    old.api.getSourceControlDiff.mockImplementation(() => pending.promise);
    const mounted = render(<SourceControl {...old.props} />); await loaded();
    fireEvent.click(screen.getByRole("button", { name: "View working diff for src/both.ts" }));
    mounted.rerender(<SourceControl {...next.props} />); await loaded();
    await act(async () => pending.resolve(diff()));
    expect(next.props.onDiff).not.toHaveBeenCalledWith(expect.objectContaining({ projectId }));
    expect(next.props.onStatus).toHaveBeenLastCalledWith(expect.objectContaining({ projectId: "project-two" }));
  });

  it("preserves an original pending request across project revision changes", async () => {
    const { props, api } = fixture(), pending = deferred<ScmOperation>();
    api.startSourceControlOperation.mockImplementation(() => pending.promise);
    const mounted = render(<SourceControl {...props} />); await loaded();
    fireEvent.click(screen.getByRole("button", { name: "Stage new.txt" }));
    const original = api.startSourceControlOperation.mock.calls[0][0];
    api.getSourceControlStatus.mockResolvedValue(status({ projectRevision: 4, stateToken: "state-new" }));
    mounted.rerender(<SourceControl {...props} projectRevision={4} />); await loaded();
    fireEvent.click(screen.getByRole("button", { name: "Check operation status" }));
    await waitFor(() => expect(api.getSourceControlOperation).toHaveBeenCalledWith({ expectedProjectId: projectId, expectedProjectRevision: 4, repositoryId, requestId: original.requestId }));
    expect(original.expectedProjectRevision).toBe(3);
    expect(screen.getByRole("button", { name: "Stage new.txt" })).toBeDisabled();
    await act(async () => pending.resolve(receipt(original)));
    await waitFor(() => expect(screen.getByRole("button", { name: "Stage new.txt" })).toBeEnabled());
    expect(api.startSourceControlOperation).toHaveBeenCalledOnce();
  });

  it("rejects mismatched receipts and does not regress success from a late running reply", async () => {
    const { props, api } = fixture(), pending = deferred<ScmOperation>();
    api.startSourceControlOperation.mockImplementation(() => pending.promise);
    render(<SourceControl {...props} />); await loaded(); fireEvent.click(screen.getByRole("button", { name: "Stage new.txt" }));
    const original = api.startSourceControlOperation.mock.calls[0][0];
    api.getSourceControlOperation.mockResolvedValue({ ...receipt(original), requestId: "foreign" });
    fireEvent.click(screen.getByRole("button", { name: "Check operation status" }));
    await screen.findByText(/original Git operation status could not be verified/);
    expect(screen.getByRole("button", { name: "Stage new.txt" })).toBeDisabled();
    api.getSourceControlOperation.mockResolvedValue(receipt(original));
    fireEvent.click(screen.getByRole("button", { name: "Check operation status" })); await screen.findByText("Git operation completed.");
    await act(async () => pending.resolve(receipt(original, "running")));
    expect(screen.getByText("Git operation completed.")).toBeInTheDocument();
    expect(screen.queryByText("Git operation is running.")).not.toBeInTheDocument();
  });

  it("refreshes on focus only while active and clears a diff after external edits", async () => {
    const { props, api } = fixture();
    const mounted = render(<SourceControl {...props} active={false} />);
    expect(api.getSourceControlStatus).not.toHaveBeenCalled();
    mounted.rerender(<SourceControl {...props} />); await loaded();
    fireEvent.click(screen.getByRole("button", { name: "View working diff for src/both.ts" }));
    await waitFor(() => expect(props.onDiff).toHaveBeenLastCalledWith(expect.objectContaining({ stateToken: "state-one" })));
    api.getSourceControlStatus.mockResolvedValue(status({ stateToken: "external-edit" }));
    fireEvent(window, new Event("focus"));
    await waitFor(() => expect(props.onDiff).toHaveBeenLastCalledWith(null));
    const calls = api.getSourceControlStatus.mock.calls.length;
    mounted.rerender(<SourceControl {...props} active={false} />);
    fireEvent(window, new Event("focus"));
    expect(api.getSourceControlStatus).toHaveBeenCalledTimes(calls);
  });

  it("keeps an agent-owned working copy read-only while allowing diffs", async () => {
    const view = status({ writable: false, writeBlockedReason: "Owned by an active agent.", workingCopies: [{ id: repositoryId, kind: "agent", name: "Agent task", path: "/work/agent", writable: false, blockedReason: "Agent-owned" }] });
    const { props, api } = fixture(view);
    const owner = sourceControlOwner(api, projectId); owner.repositoryId = repositoryId;
    render(<SourceControl {...props} />); await loaded();
    expect(screen.getByText(/Agent-owned working copy/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Stage new.txt" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Fetch" })).toBeDisabled();
    fireEvent.click(screen.getByRole("button", { name: "View working diff for src/both.ts" }));
    await waitFor(() => expect(api.getSourceControlDiff).toHaveBeenCalledOnce());
    expect(api.startSourceControlOperation).not.toHaveBeenCalled();
  });

  it("switches and creates branches and publishes with the explicit remote and upstream choice", async () => {
    const { props, api } = fixture(status({ upstream: null })); render(<SourceControl {...props} />); await loaded();
    expect(screen.getByRole("button", { name: "Pull" })).toBeDisabled();
    fireEvent.change(screen.getByRole("combobox", { name: "Current branch" }), { target: { value: "feature" } });
    await waitFor(() => expect(api.startSourceControlOperation).toHaveBeenCalledTimes(1));
    expect(api.startSourceControlOperation.mock.calls[0][0].action).toEqual({ kind: "switchBranch", name: "feature" });
    await waitFor(() => expect(screen.getByRole("button", { name: "Create branch" })).toBeEnabled());
    fireEvent.click(screen.getByRole("button", { name: "Create branch" }));
    fireEvent.change(screen.getByRole("textbox", { name: "New branch name" }), { target: { value: "feature/new" } });
    fireEvent.click(screen.getByRole("button", { name: /^Create$/ }));
    await waitFor(() => expect(api.startSourceControlOperation).toHaveBeenCalledTimes(2));
    expect(api.startSourceControlOperation.mock.calls[1][0].action).toEqual({ kind: "createBranch", name: "feature/new" });
    await waitFor(() => expect(screen.getByRole("button", { name: "Push and set upstream" })).toBeEnabled());
    fireEvent.change(screen.getByRole("combobox", { name: "Remote" }), { target: { value: "backup" } });
    fireEvent.click(screen.getByRole("button", { name: "Push and set upstream" }));
    await waitFor(() => expect(api.startSourceControlOperation).toHaveBeenCalledTimes(3));
    expect(api.startSourceControlOperation.mock.calls[2][0].action).toEqual({ kind: "push", remote: "backup", branch: "main", setUpstream: true });
  });

  it("renders unavailable states honestly without native calls or a missing-adapter crash", () => {
    const { api, props } = fixture();
    const mounted = render(<SourceControl {...props} api={{ ...api, transport: "browser-preview" }} />);
    expect(screen.getByText(/Browser preview does not read or change/)).toBeInTheDocument();
    expect(api.getSourceControlStatus).not.toHaveBeenCalled();
    mounted.rerender(<SourceControl {...props} api={{ transport: "native" } as ScmApi} />);
    expect(screen.getByText(/unavailable in this adapter/)).toBeInTheDocument();
  });
});

describe("source control diff", () => {
  it("defaults narrow screens to unified and switches to aligned side-by-side hunks", () => {
    vi.stubGlobal("matchMedia", vi.fn(() => ({ matches: false, addEventListener: vi.fn(), removeEventListener: vi.fn() })));
    const onClose = vi.fn(); render(<SourceControlDiff diff={diff()} onClose={onClose} />);
    expect(screen.getByRole("button", { name: "Unified diff" })).toHaveAttribute("aria-pressed", "true");
    expect(screen.getByLabelText("Unified diff for src/both.ts")).toHaveTextContent("-before text");
    fireEvent.click(screen.getByRole("button", { name: "Side-by-side diff" }));
    expect(screen.getByLabelText("Side-by-side diff for src/both.ts")).toHaveTextContent("before text");
    expect(screen.getByLabelText("Side-by-side diff for src/both.ts")).toHaveTextContent("after text");
    fireEvent.click(screen.getByRole("button", { name: "Close diff" })); expect(onClose).toHaveBeenCalledOnce();
    vi.unstubAllGlobals();
  });
  it("labels binary, unavailable and truncated previews without fabricating content", () => {
    const mounted = render(<SourceControlDiff diff={diff({ binary: true, before: null, after: null, patch: "" })} onClose={vi.fn()} />);
    expect(screen.getByText(/Binary file/)).toBeInTheDocument();
    mounted.rerender(<SourceControlDiff diff={diff({ before: null, after: null, patch: "" })} onClose={vi.fn()} />);
    expect(screen.getByText(/Text content is unavailable/)).toBeInTheDocument();
    mounted.rerender(<SourceControlDiff diff={diff({ truncated: true })} onClose={vi.fn()} />);
    expect(screen.getByRole("status")).toHaveTextContent("preview is truncated");
    mounted.rerender(<SourceControlDiff diff={null} onClose={vi.fn()} />);
    expect(screen.getByText(/Select a changed file/)).toBeInTheDocument();
  });
});

function largeStatus(count=610){
 const view=status();
 view.entries.push(...Array.from({length:count},(_,index)=>({path:`src/generated-${String(index).padStart(4,'0')}.ts`,oldPath:null,indexStatus:'?',worktreeStatus:'?',conflicted:false})));
 return view;
}
describe('bounded source-control file navigation',()=>{
 it('pages beyond entry 500 and reviews and stages the exact path',async()=>{
  const {props,api}=fixture(largeStatus());render(<SourceControl {...props}/>);await screen.findByLabelText('Stage new.txt');await waitFor(()=>expect(screen.getByLabelText('Refresh source control')).toBeEnabled());
  const group=within(screen.getByRole('region',{name:'Changes'})),target='src/generated-0609.ts';
  expect(group.queryByLabelText(`Stage ${target}`)).not.toBeInTheDocument();
  expect(group.getAllByRole('button',{name:/^View working diff/,hidden:true})).toHaveLength(100);
  for(let index=0;index<6;index++)fireEvent.click(group.getByLabelText('Next changes page'));
  expect(group.getByRole('status')).toHaveTextContent('601–612 of 612');
  expect(group.getByLabelText('Next changes page')).toBeDisabled();
  fireEvent.click(group.getByLabelText(`View working diff for ${target}`));
  await waitFor(()=>expect(props.onDiff).toHaveBeenLastCalledWith(expect.objectContaining({path:target,stateToken:'state-one'})));
  expect(group.getByLabelText(`View working diff for ${target}`)).toHaveAttribute('aria-pressed','true');
  fireEvent.click(group.getByLabelText(`Stage ${target}`));
  await waitFor(()=>expect(api.startSourceControlOperation).toHaveBeenCalledOnce());
  expect(api.startSourceControlOperation.mock.calls[0][0]).toMatchObject({repositoryId,stateToken:'state-one',action:{kind:'stage',paths:[target]}});
 });
 it('filters every path and previous name without hiding the true staged commit scope',async()=>{
  const view=largeStatus();view.entries[611].oldPath='previous/renamed.ts';
  const {props}=fixture(view);render(<SourceControl {...props}/>);await screen.findByLabelText('Stage new.txt');await waitFor(()=>expect(screen.getByLabelText('Refresh source control')).toBeEnabled());
  const filter=screen.getByRole('searchbox',{name:'Filter changed files'});
  fireEvent.change(filter,{target:{value:'PREVIOUS/RENAMED'}});
  expect(screen.getByLabelText('Stage src/generated-0609.ts')).toBeEnabled();
  expect(screen.queryByRole('navigation',{name:'Changes pages'})).not.toBeInTheDocument();
  expect(screen.getByText('1 of 612 files match.')).toBeInTheDocument();
  fireEvent.change(screen.getByRole('textbox',{name:'Commit message'}),{target:{value:'Only staged changes'}});
  expect(screen.getByRole('button',{name:'Commit staged changes'})).toBeEnabled();
  fireEvent.change(filter,{target:{value:'no-such-path'}});
  expect(screen.getByText('No changed files match this filter.')).toBeInTheDocument();
  expect(screen.queryByText('Working tree clean')).not.toBeInTheDocument();
  fireEvent.change(filter,{target:{value:''}});
  expect(screen.getByLabelText('Previous changes page')).toBeDisabled();
 });
 it('keeps a pending last-page action bound to its original request through filtering and collection replacement',async()=>{
  const {props,api}=fixture(largeStatus()),pending=deferred<ScmOperation>();api.startSourceControlOperation.mockReturnValueOnce(pending.promise);
  render(<SourceControl {...props}/>);await screen.findByLabelText('Stage new.txt');await waitFor(()=>expect(screen.getByLabelText('Refresh source control')).toBeEnabled());
  const filter=screen.getByRole('searchbox',{name:'Filter changed files'}),target='src/generated-0609.ts';
  fireEvent.change(filter,{target:{value:'generated-0609'}});fireEvent.click(screen.getByLabelText(`Stage ${target}`));
  const original=api.startSourceControlOperation.mock.calls[0][0];
  fireEvent.change(filter,{target:{value:''}});
  const replacement=largeStatus(101);replacement.stateToken='changed-collection';api.getSourceControlStatus.mockResolvedValue(replacement);
  fireEvent.click(screen.getByLabelText('Refresh source control'));
  await waitFor(()=>expect(props.onStatus).toHaveBeenLastCalledWith(expect.objectContaining({stateToken:'changed-collection'})));
  expect(sourceControlOwner(api,projectId).operation?.request).toEqual(original);
  expect(original.action).toEqual({kind:'stage',paths:[target]});expect(original.stateToken).toBe('state-one');
  expect(screen.getByLabelText('Stage new.txt')).toBeDisabled();
  await act(async()=>pending.resolve(receipt(original)));
  await waitFor(()=>expect(screen.getByLabelText('Stage new.txt')).toBeEnabled());
  expect(api.startSourceControlOperation).toHaveBeenCalledOnce();
 });
 it('rejects callbacks from an older rendered collection even when the Git token is unchanged',async()=>{
  const {api}=fixture(largeStatus()),owner=sourceControlOwner(api,projectId);owner.bind(3);await owner.refresh();
  const rendered=owner.status!;
  api.getSourceControlStatus.mockResolvedValue({...rendered,entries:[...rendered.entries]});await owner.refresh();
  await owner.openDiff('src/generated-0609.ts','working',rendered);
  await owner.run({kind:'stage',paths:['src/generated-0609.ts']},rendered);
  expect(api.getSourceControlDiff).not.toHaveBeenCalled();expect(api.startSourceControlOperation).not.toHaveBeenCalled();
  await owner.openDiff('src/generated-0609.ts','working',owner.status!);
  expect(api.getSourceControlDiff).toHaveBeenCalledOnce();
 });
 it('resets navigation and rejects a late diff when the file collection changes',async()=>{
  const {props,api}=fixture(largeStatus()),pending=deferred<ScmDiff>();api.getSourceControlDiff.mockReturnValueOnce(pending.promise);
  render(<SourceControl {...props}/>);await screen.findByLabelText('Stage new.txt');await waitFor(()=>expect(screen.getByLabelText('Refresh source control')).toBeEnabled());
  for(let index=0;index<6;index++)fireEvent.click(screen.getByLabelText('Next changes page'));
  fireEvent.click(screen.getByLabelText('View working diff for src/generated-0609.ts'));
  api.getSourceControlStatus.mockResolvedValue({...largeStatus(201),stateToken:'new-collection'});
  fireEvent.click(screen.getByLabelText('Refresh source control'));
  await waitFor(()=>expect(props.onStatus).toHaveBeenLastCalledWith(expect.objectContaining({stateToken:'new-collection'})));
  expect(screen.getByLabelText('Previous changes page')).toBeDisabled();
  expect(screen.getByRole('navigation',{name:'Changes pages'})).toHaveTextContent('1–100 of 203');
  await act(async()=>pending.resolve(diff({path:'src/generated-0609.ts'})));
  expect(props.onDiff).toHaveBeenLastCalledWith(null);
  expect(screen.queryByLabelText('Stage src/generated-0609.ts')).not.toBeInTheDocument();
 });
});


describe("unknown Git reconciliation", () => {
  function findings() { return { observedAt: "2026-10-04T00:00:00Z", observedProjectRevision: 3, evidenceDigest: "a".repeat(64), settlementVerified: false as const,
    findings: [{ area: "index", result: "matches" as const, summary: "Selected index entries match the original HEAD." }, { area: "settlement", result: "unavailable" as const, summary: "The original writer has not been proved ended." }] }; }
  it("shows findings while retaining the original unknown request and write fence", async () => {
    const { props, api } = fixture(); api.startSourceControlOperation.mockImplementation(async request => ({ ...receipt(request, "unknown"), reconciliation: findings() }));
    render(<SourceControl {...props} />); await loaded(); fireEvent.click(screen.getByRole("button", { name: "Stage new.txt" }));
    await screen.findByRole("region", { name: "Git reconciliation findings" });
    expect(screen.getByText("Selected index entries match the original HEAD.", { exact: false })).toBeInTheDocument();
    expect(screen.getByText("Outcome remains unknown. This working copy stays reserved.")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Stage new.txt" })).toBeDisabled();
    const request = api.startSourceControlOperation.mock.calls[0][0];
    api.getSourceControlOperation.mockResolvedValue({ ...receipt(request, "unknown"), reconciliation: findings() });
    fireEvent.click(screen.getByRole("button", { name: "Check operation status" }));
    await waitFor(() => expect(api.getSourceControlOperation).toHaveBeenCalledWith({ expectedProjectId: projectId, expectedProjectRevision: 3, repositoryId, requestId: request.requestId }));
    expect(api.startSourceControlOperation).toHaveBeenCalledOnce(); expect(sourceControlOwner(api, projectId).canWrite).toBe(false);
  });
  it.each(["settlement", "revision", "digest"])("rejects malformed %s findings without releasing ownership", async kind => {
    const { props, api } = fixture();
    api.startSourceControlOperation.mockImplementation(async request => {
      const evidence: any = findings(); if (kind === "settlement") evidence.settlementVerified = true; if (kind === "revision") evidence.observedProjectRevision = 4; if (kind === "digest") evidence.evidenceDigest = "invalid";
      return { ...receipt(request, "unknown"), reconciliation: evidence };
    });
    render(<SourceControl {...props} />); await loaded(); fireEvent.click(screen.getByRole("button", { name: "Stage new.txt" }));
    await screen.findByText(/The Git operation reply is unknown/);
    expect(screen.queryByRole("region", { name: "Git reconciliation findings" })).not.toBeInTheDocument();
    expect(sourceControlOwner(api, projectId).canWrite).toBe(false); expect(api.startSourceControlOperation).toHaveBeenCalledOnce();
  });
});
