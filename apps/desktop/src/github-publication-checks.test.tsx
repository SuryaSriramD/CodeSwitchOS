import { act, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import type { GithubPublicationPreview, PublicationCheckEvidence, ExternalHistoryRequest, ExternalHistoryValue } from "@codeswitchos/shared";
import { createExternalHistoryApi } from "./external-history-api";
import { GithubPublicationChecks } from "./GithubPublicationChecks";
import { historyOwner } from "./external-history-owner";
import { createDemoApi } from "./demo";
const project = "11111111-1111-4111-8111-111111111111", original = "22222222-2222-4222-8222-222222222222", batch = "33333333-3333-4333-8333-333333333333", read = "44444444-4444-4444-8444-444444444444";
const reference = { format: 1 as const, projectId: project, batchId: batch, commandId: `integration-check:${batch}:003`, eventId: batch, eventSequence: 42, revision: 3, sourceDigest: "a".repeat(64) };
const request = (): ExternalHistoryRequest => ({ kind: "publicationChecks", project, original, check: { ...reference } });
const view = { original: read, project, started: false, stopped: false, returned: false, joined: false };
function evidence(): PublicationCheckEvidence { return {
  project, original, previewDigest: "b".repeat(64), commit: "c".repeat(40), tree: "d".repeat(40), candidate: batch, mergeDigest: "e".repeat(64), treeMatches: true, requiredCheckCount: 1, observedCheckCount: 1, requiredCheckStatus: "unverified",
  nativeCheck: { projectId: project, lifecycleGeneration: 0, reference: { ...reference }, recordedAt: "2026-10-12T10:00:00Z", title: "Recorded tests", purpose: "Check implementation", program: "/fixture/check", arguments: [], relativeCwd: ".", checkId: batch, definitionRevision: 1, definitionDigest: "a".repeat(64), runtimeId: batch, runtimeDigest: "a".repeat(64), syntheticRuntime: false,
    result: { index: 0, actionId: batch, dispatchId: batch, runnerInstance: batch, launchDigest: "a".repeat(64), outcome: "exitZero", reason: "processExited", exitCode: 0, signal: null, output: null, rawOutputDigest: null, outputComplete: true, discardedBytes: 0, treeUnchanged: true, currentInputs: true, descendantQuiescenceVerified: false, workspaceReconciled: false, candidateValidated: false }, omissions: ["Output bodies omitted."], executionAvailable: false },
  blockers: ["descendantsUnverified", "workspaceUnreconciled", "candidateUnvalidated", "requiredSelectionMissing", "requiredChecksUnverified", "publicationReviewRequired", "publicationApprovalRequired", "qualifiedPublicationRuntimeRequired"],
}; }
const preview = { original, project, contentDigest: "b".repeat(64) } as GithubPublicationPreview;
describe("publication check evidence", () => {
  it("freezes exact native check provenance before the original read", async () => {
    const invoke = vi.fn().mockResolvedValue(view), api = createExternalHistoryApi(invoke), selected = request();
    await api.prepare(selected); if (selected.kind === "publicationChecks") selected.check.sourceDigest = "f".repeat(64);
    invoke.mockResolvedValue({ kind: "publicationChecks", evidence: evidence() });
    await expect(api.read(read)).resolves.toEqual({ kind: "publicationChecks", evidence: evidence() });
    await expect(api.read(read)).rejects.toThrow();
    expect(invoke.mock.calls[0]).toEqual(["prepare_github_history_read", { request: request() }]);
  });
  it("rejects source drift, unknown fields and omitted qualification blockers", async () => {
    for (const change of [
      (e: PublicationCheckEvidence) => { e.nativeCheck.reference.sourceDigest = "f".repeat(64); },
      (e: PublicationCheckEvidence) => { e.original = batch; },
      (e: PublicationCheckEvidence) => { e.treeMatches = false; },
      (e: PublicationCheckEvidence) => { e.blockers = []; },
      (e: PublicationCheckEvidence) => { Object.assign(e.nativeCheck, { token: "not allowed" }); },
      (e: PublicationCheckEvidence) => { Object.assign(e.nativeCheck, { executionAvailable: true }); },
    ]) {
      const invoke = vi.fn().mockResolvedValue(view), api = createExternalHistoryApi(invoke); await api.prepare(request());
      const bad = evidence(); change(bad); invoke.mockResolvedValue({ kind: "publicationChecks", evidence: bad }); await expect(api.read(read)).rejects.toThrow();
    }
  });
  it("retains a failed required-check set despite a successful selected check", async () => {
    const selected = evidence(); selected.requiredCheckCount = 2; selected.observedCheckCount = 2; selected.requiredCheckStatus = "failed";
    selected.blockers = selected.blockers.filter(reason => reason !== "requiredChecksUnverified"); selected.blockers.push("requiredCheckFailed");
    const invoke = vi.fn().mockResolvedValue(view), api = createExternalHistoryApi(invoke); await api.prepare(request());
    invoke.mockResolvedValue({ kind: "publicationChecks", evidence: selected });
    await expect(api.read(read)).resolves.toEqual({ kind: "publicationChecks", evidence: selected });
    expect(selected.nativeCheck.result.outcome).toBe("exitZero");
    for (const invalid of ["omitted", "verified"]) {
      const bad = structuredClone(selected), otherInvoke = vi.fn().mockResolvedValue(view), other = createExternalHistoryApi(otherInvoke); await other.prepare(request());
      if (invalid === "omitted") bad.blockers = bad.blockers.filter(reason => reason !== "requiredCheckFailed");
      else bad.requiredCheckStatus = "verified";
      otherInvoke.mockResolvedValue({ kind: "publicationChecks", evidence: bad }); await expect(other.read(read)).rejects.toThrow();
    }
  });
  it("selects native search results and renders honest remaining requirements", async () => {
    const api = createDemoApi(); Object.defineProperty(api, "transport", { value: "native" });
    api.externalHistory = { prepare: vi.fn().mockResolvedValue(view), read: vi.fn().mockResolvedValue({ kind: "publicationChecks", evidence: evidence() }), status: vi.fn().mockResolvedValue({ ...view, started: true, returned: true, joined: true }), list: vi.fn(), stop: vi.fn() };
    api.searchNativeCheckEvidence = vi.fn().mockResolvedValue({ projectId: project, lifecycleGeneration: 0, matches: [{ reference, title: "Recorded tests", outcome: "exitZero", executionAvailable: false }], hasMore: false, omissions: [], executionAvailable: false });
    const owner = historyOwner(api); owner.project = { id: project, name: "Project", revision: 1 }; owner.publicationPreview = preview;
    const user = userEvent.setup(); render(<GithubPublicationChecks api={api} browser={false} preview={preview} />);
    await user.click(screen.getByRole("button", { name: "Find checks" })); await user.click(await screen.findByRole("button", { name: "Compare Recorded tests" }));
    await screen.findByText("Every committed file matches the recorded integration candidate.");
    expect(screen.getByText("Check process descendants have not been verified as stopped.")).toBeInTheDocument();
    expect(screen.getByText("A qualified publication runtime is still required.")).toBeInTheDocument();
    expect(api.externalHistory.prepare).toHaveBeenCalledExactlyOnceWith(request());
    expect(owner.publicationPreview).toBe(preview);
    expect(api.githubPublication).toBeNull();
  });
  it("retains the original read for independent Stop and discards its late check result", async () => {
    let resolve!: (value: ExternalHistoryValue) => void;
    const pending = new Promise<ExternalHistoryValue>(r => { resolve = r; });
    const api = createDemoApi(); Object.defineProperty(api, "transport", { value: "native" });
    api.externalHistory = { prepare: vi.fn().mockResolvedValue(view), read: vi.fn().mockReturnValue(pending), status: vi.fn(), list: vi.fn(), stop: vi.fn().mockResolvedValue(undefined) };
    const owner = historyOwner(api); owner.project = { id: project, name: "Project", revision: 1 };
    const selected = owner.select(request()); await waitFor(() => expect(api.externalHistory!.read).toHaveBeenCalledWith(read));
    expect(owner.rows.get(read)?.original).toBe(read); await owner.stop(read);
    await act(async () => { resolve({ kind: "publicationChecks", evidence: evidence() }); await selected; });
    expect(owner.publicationChecks).toBeNull(); expect(api.externalHistory.read).toHaveBeenCalledTimes(1);
  });
});
