import { act, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, it, expect, vi } from "vitest";
import type { ExternalHistoryReadView, ExternalHistoryValue, ProjectCatalogView } from "@codeswitchos/shared";
import { createDemoApi } from "./demo";
import { ExternalHistory } from "./ExternalHistory";
const original = "11111111-1111-4111-8111-111111111111", project = "22222222-2222-4222-8222-222222222222", action = "33333333-3333-4333-8333-333333333333";
const view = (): ExternalHistoryReadView => ({ original, project, started: false, stopped: false, returned: false, joined: false });
const key = `project.external.action.v1.${project}.${action}`;
const page = (): ExternalHistoryValue => ({ kind: "page", project, page: { actions: [{ original: action, phase: "uncertain", stopped: false, failure: "transport" }], after: key, upperBound: key, hasMore: false } });
function deferred<T>() { let resolve!: (v: T) => void; const promise = new Promise<T>(r => { resolve = r; }); return { promise, resolve }; }
function fixture() {
  const api = createDemoApi(); Object.defineProperty(api, "transport", { value: "native", writable: true });
  api.getProjectCatalog = vi.fn().mockResolvedValue({ revision: 1, projectRevision: 1, selectedProjectId: project, projects: [{ id: project, name: "Saved project" }], limit: 64, executionAvailable: false } as ProjectCatalogView);
  api.externalHistory = { prepare: vi.fn().mockResolvedValue(view()), read: vi.fn().mockResolvedValue(page()), status: vi.fn().mockResolvedValue({ ...view(), started: true, returned: true, joined: true }), list: vi.fn().mockResolvedValue([]), stop: vi.fn().mockResolvedValue(undefined) };
  return { api, native: api.externalHistory, user: userEvent.setup() };
}
describe("local GitHub history", () => {
  it("loads saved history without live credentials and never starts a broker", async () => {
    const { api, native, user } = fixture(); render(<ExternalHistory api={api} browser={false} />);
    expect(native.read).not.toHaveBeenCalled(); expect(api.externalCredentials).toBeNull();
    await user.click(screen.getByRole("button", { name: "Load selected project history" }));
    await screen.findByText("Outcome uncertain · transport");
    expect(native.prepare).toHaveBeenCalledExactlyOnceWith({ kind: "page", project, after: null, upperBound: null, limit: 32 });
    expect(native.read).toHaveBeenCalledExactlyOnceWith(original);
    expect(screen.getByRole("button", { name: "Next history page" })).toBeDisabled();
  });
  it("retains the original before awaiting the read and makes Stop independent across remount", async () => {
    const { api, native, user } = fixture(), pending = deferred<ExternalHistoryValue>(); vi.mocked(native.read).mockReturnValue(pending.promise);
    const mounted = render(<ExternalHistory api={api} browser={false} />);
    await user.click(screen.getByRole("button", { name: "Load selected project history" }));
    await waitFor(() => expect(native.read).toHaveBeenCalledTimes(1)); mounted.unmount(); render(<ExternalHistory api={api} browser={false} />);
    await user.click(screen.getByText("Local history reads and recovery"));
    await user.click(screen.getByRole("button", { name: `Stop history read ${original}` }));
    expect(native.stop).toHaveBeenCalledExactlyOnceWith(original);
    await act(async () => pending.resolve(page()));
    expect(screen.queryByText("Outcome uncertain · transport")).not.toBeInTheDocument(); expect(native.read).toHaveBeenCalledTimes(1);
    expect(screen.getByRole("button", { name: `Request history Stop again ${original}` })).toBeEnabled();
  });
  it("recovers lost preparation through metadata discovery without starting that read", async () => {
    const { api, native, user } = fixture(); vi.mocked(native.prepare).mockRejectedValue(new Error("private credential failure")); vi.mocked(native.list).mockResolvedValue([view()]);
    render(<ExternalHistory api={api} browser={false} />); await user.click(screen.getByRole("button", { name: "Load selected project history" })); await screen.findByRole("alert");
    expect(screen.queryByText("private credential failure")).not.toBeInTheDocument(); await user.click(screen.getByRole("button", { name: "Refresh active history reads" }));
    await user.click(await screen.findByText("Local history reads and recovery")); await user.click(screen.getByRole("button", { name: `Stop history read ${original}` }));
    expect(native.stop).toHaveBeenCalledExactlyOnceWith(original); expect(native.read).not.toHaveBeenCalled();
  });
  it("fences late content from a replaced native source", async () => {
    const { api, native, user } = fixture(), pending = deferred<ExternalHistoryValue>(); vi.mocked(native.read).mockReturnValue(pending.promise);
    const mounted = render(<ExternalHistory api={api} browser={false} />); await user.click(screen.getByRole("button", { name: "Load selected project history" })); await waitFor(() => expect(native.read).toHaveBeenCalledTimes(1));
    api.externalHistory = { ...native, read: vi.fn().mockResolvedValue(page()) }; mounted.rerender(<ExternalHistory api={api} browser={false} />);
    await act(async () => pending.resolve(page())); expect(screen.queryByText("Outcome uncertain · transport")).not.toBeInTheDocument(); expect(screen.queryByText("Saved project")).not.toBeInTheDocument();
  });
  it("shows remote response as escaped recorded content and preserves missing-result truth", async () => {
    const { api, native, user } = fixture(); render(<ExternalHistory api={api} browser={false} />);
    await user.click(screen.getByRole("button", { name: "Load selected project history" })); await screen.findByText("Outcome uncertain · transport");
    const evidence = { project, session: original, setupOriginal: original, approvalOriginal: original, status: { original: action, phase: "completed" as const, stopped: false, failure: null }, tool: "issue_read", arguments: {}, catalogDigest: "a".repeat(64), consentDigest: "b".repeat(64), wireDigest: null, sdkRequestId: null, result: { text: "<img src=x onerror=alert(1)>" } };
    vi.mocked(native.read).mockResolvedValue({ kind: "action", evidence }); await user.click(screen.getByRole("button", { name: `Inspect action ${action}` }));
    await screen.findByText("Recorded issue_read action"); await user.click(screen.getByText("Recorded response")); expect(screen.getByText(/<img src=x onerror=alert\(1\)>/)).toBeInTheDocument(); expect(document.querySelector("img")).toBeNull();
    vi.mocked(native.read).mockResolvedValue({ kind: "action", evidence: { ...evidence, result: null } }); await user.click(screen.getByRole("button", { name: `Inspect action ${action}` }));
    await screen.findByText(/No authenticated result was recorded/);
  });
  it("has no native history behavior in browser mode", () => { const { api, native } = fixture(); render(<ExternalHistory api={api} browser />); expect(screen.getByRole("button", { name: "Load selected project history" })).toBeDisabled(); expect(native.prepare).not.toHaveBeenCalled(); });
});

it("discovers cold issue tasks and inspects exact records without recreating a copy", async () => {
  const { api, native, user } = fixture(); render(<ExternalHistory api={api} browser={false} />);
  await user.click(screen.getByRole("button", {name:"Load selected project history"})); await screen.findByText("Saved project");
  const task = {original:action,project,revision:2 as const,phase:"prepared" as const,issueAction:original,issueNumber:17,owner:"org",repository:"repo",provider:"codex" as const,title:"Saved local task",instructions:"Retained original instructions",copyId:`agent:${action}`,baseline:"a".repeat(64),sourceCommit:"b".repeat(40),preparedCopy:{projectId:project,workingCopyId:`agent:${action}`,rootGeneration:"original-root"},baselineCommit:"c".repeat(40)};
  const cursor=`project.github.issue-task.v1.${project}.${action}`;
  vi.mocked(native.read).mockResolvedValue({kind:"issueTasks",project,page:{tasks:[task],after:cursor,upperBound:cursor,hasMore:false}});
  await user.click(screen.getByRole("button",{name:"Load saved issue tasks"})); await screen.findByText("Saved local task · Copy preparation recorded");
  vi.mocked(native.read).mockResolvedValue({kind:"issueTask",task});
  await user.click(screen.getByRole("button",{name:`Inspect task record ${action}`})); await screen.findByText("Retained original instructions");
  expect(native.prepare).toHaveBeenLastCalledWith({kind:"issueTask",project,original:action,revision:2});
  expect(screen.queryByRole("button",{name:"Create isolated copy"})).toBeNull(); expect(api.githubIssueTasks).toBeNull();
});
