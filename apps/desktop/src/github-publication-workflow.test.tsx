import { act, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import type { CoordinatorApi, GithubPublicationWorkflowView, GithubPublicationPreview } from "@codeswitchos/shared";
import { createGithubPublicationWorkflowApi, parsePublicationWorkflow } from "./github-publication-workflow-api";
import { publicationWorkflowOwner } from "./github-publication-workflow-owner";
import { GithubPublicationWorkflow } from "./GithubPublicationWorkflow";
import { createDemoApi } from "./demo";
const project = "11111111-1111-4111-8111-111111111111", original = "22222222-2222-4222-8222-222222222222", previewId = "33333333-3333-4333-8333-333333333333", grant = "44444444-4444-4444-8444-444444444444", action = "55555555-5555-4555-8555-555555555555", approval = "66666666-6666-4666-8666-666666666666";
const check = { format: 1 as const, projectId: project, batchId: action, commandId: `integration-check:${action}:003`, eventId: action, eventSequence: 42, revision: 3, sourceDigest: "a".repeat(64) };
const preview = { project, original: previewId, contentDigest: "b".repeat(64), gitData: { digest: "c".repeat(64) }, restPlan: { digest: "d".repeat(64), objectRequests: 3, draftBody: "Exact draft body" }, owner: "org", repository: "repo", headBranch: `codeswitch/${previewId}`, baseBranch: "main", snapshot: { commit: "e".repeat(40) } } as GithubPublicationPreview;
function row(): GithubPublicationWorkflowView { return { original, project, grant, previewOriginal: previewId, phase: "review", stopped: false, approval: { project, original: previewId, approval, previewDigest: preview.contentDigest, restDigest: preview.restPlan!.digest, gitDataDigest: preview.gitData!.digest, check: { ...check }, digest: "f".repeat(64) }, outcome: null, action: null }; }
const selected = () => ({ grant, preview: previewId, check: { ...check } });
function deferred<T>() { let resolve!: (v: T) => void; const promise = new Promise<T>(yes => { resolve = yes; }); return { promise, resolve }; }
describe("exact native publication workflow", () => {
  it("freezes selection and rejects changed content, source and unknown authority fields", async () => {
    const waiting = deferred<unknown>(), invoke = vi.fn().mockReturnValue(waiting.promise), api = createGithubPublicationWorkflowApi(invoke), request = selected();
    const pending = api.prepare(request); request.check.sourceDigest = "0".repeat(64); waiting.resolve(row()); await expect(pending).resolves.toEqual(row());
    expect(invoke.mock.calls[0]).toEqual(["prepare_github_publication_workflow", { request: selected() }]);
    for (const change of [
      (value: GithubPublicationWorkflowView) => { value.project = action; },
      (value: GithubPublicationWorkflowView) => { value.approval!.restDigest = "0".repeat(64); },
      (value: GithubPublicationWorkflowView) => { Object.assign(value, { qualified: true }); },
      (value: GithubPublicationWorkflowView) => { Object.assign(value.approval!, { token: "secret" }); },
    ]) { const bad = row(); change(bad); invoke.mockResolvedValueOnce(bad); await expect(api.status(original)).rejects.toThrow(); }
  });
  it("spends exact approval before a lost reply and never automatically retries", async () => {
    const invoke = vi.fn().mockResolvedValue(row()), api = createGithubPublicationWorkflowApi(invoke); await api.prepare(selected());
    invoke.mockRejectedValueOnce(new Error("lost acknowledgment")); await expect(api.approve(original, "f".repeat(64))).rejects.toThrow();
    await expect(api.approve(original, "f".repeat(64))).rejects.toThrow();
    expect(invoke.mock.calls.filter(([name]) => name === "approve_github_publication_content")).toHaveLength(1);
    await api.status(original); await expect(api.approve(original, "f".repeat(64))).rejects.toThrow();
  });
  it("retains the native action before submit and Stop remains independent of the lost reply", async () => {
    const value = row(); value.phase = "ready"; value.action = { original: action, started: false, joined: false, reconciliation: false, outcome: null };
    const blocked = deferred<unknown>(), invoke = vi.fn().mockImplementation((name: string) => name === "get_github_publication_workflows" ? Promise.resolve([value]) : name === "submit_github_publication_action" ? blocked.promise : name === "cancel_github_publication_workflow" ? Promise.resolve() : Promise.resolve(value));
    const api: CoordinatorApi = { ...createDemoApi(), transport: "native" }; api.githubPublicationWorkflow = createGithubPublicationWorkflowApi(invoke);
    const owner = publicationWorkflowOwner(api, project); await owner.refresh(); const pending = owner.submit(owner.rows.get(original)!);
    expect(owner.rows.get(original)!.action!.original).toBe(action); await owner.stop(original); expect(owner.rows.get(original)!.stopped).toBe(true);
    const late = structuredClone(value); late.action!.started = true; blocked.resolve(late); await pending;
    expect(owner.rows.get(original)!.stopped).toBe(true); expect(owner.rows.get(original)!.approval).toBeNull();
    await owner.submit(value); expect(invoke.mock.calls.filter(([name]) => name === "submit_github_publication_action")).toHaveLength(1);
  });
  it("source replacement and project switching discard pending positive replies while retaining recovery", async () => {
    const waiting = deferred<unknown>(), invoke = vi.fn().mockReturnValue(waiting.promise), api: CoordinatorApi = { ...createDemoApi(), transport: "native" }; api.githubPublicationWorkflow = createGithubPublicationWorkflowApi(invoke);
    const owner = publicationWorkflowOwner(api, project), pending = owner.prepare(selected());
    publicationWorkflowOwner(api, action); waiting.resolve(row()); await pending; expect(owner.rows.size).toBe(0);
    const replacement = vi.fn().mockResolvedValue([row()]); api.githubPublicationWorkflow = createGithubPublicationWorkflowApi(replacement); publicationWorkflowOwner(api, project); await owner.refresh();
    expect(owner.rows.get(original)!.original).toBe(original); expect(replacement).toHaveBeenCalledTimes(1);
  });
  it("a missing list row does not remove retained original uncertainty or allow new preparation", async () => {
    const invoke = vi.fn().mockResolvedValue(row()), api: CoordinatorApi = { ...createDemoApi(), transport: "native" }; api.githubPublicationWorkflow = createGithubPublicationWorkflowApi(invoke);
    const owner = publicationWorkflowOwner(api, project); await owner.prepare(selected()); invoke.mockResolvedValue([]); await owner.refresh(); await owner.prepare(selected());
    expect(owner.rows.get(original)).toBeDefined(); expect(invoke.mock.calls.filter(([name]) => name === "prepare_github_publication_workflow")).toHaveLength(1);
  });
  it("the interface keeps unverified checks blocked and displays a real qualification failure", async () => {
    const user = userEvent.setup(), value = row(); value.phase = "qualificationRequired";
    const invoke = vi.fn().mockResolvedValue([value]), api: CoordinatorApi = { ...createDemoApi(), transport: "native" }; api.githubPublicationWorkflow = createGithubPublicationWorkflowApi(invoke);
    const mounted = render(<GithubPublicationWorkflow api={api} browser={false} preview={preview} check={check} checksVerified={false} />);
    await waitFor(() => expect(screen.getByText("Publication is waiting for verified native runtime and release qualification.")).toBeVisible());
    expect(screen.getByRole("button", { name: "Prepare exact content approval" })).toBeDisabled();
    expect(screen.queryByRole("button", { name: "Submit prepared publication action" })).toBeNull();
    invoke.mockResolvedValue(undefined); await user.click(screen.getByRole("button", { name: "Stop original publication" }));
    await act(async () => {}); expect(screen.getByText("Stop requested; the original outcome remains available.")).toBeVisible(); mounted.unmount();
  });
  it("a forged completed action or remote result cannot parse as an original outcome", () => {
    const value = row(); value.action = { original: action, reconciliation: false, started: true, joined: false, outcome: { project, original: previewId, approval, revision: 4, phase: "observed", previewDigest: preview.contentDigest, restDigest: preview.restPlan!.digest, gitDataDigest: preview.gitData!.digest, request: { index: 0, kind: "draftPullRequest", digest: "a".repeat(64), expectedOid: "e".repeat(40) }, observation: { state: "pullRequest", number: 1, closed: false }, stopped: false } };
    expect(() => parsePublicationWorkflow(value)).toThrow(); value.action.joined = true; Object.assign(value.action.outcome!, { executionAvailable: true }); expect(() => parsePublicationWorkflow(value)).toThrow();
  });
});
