import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { qualificationGates } from "@codeswitchos/shared";
import type { CoordinatorApi, WorkerQualificationPage, WorkerQualificationRequest, WorkerQualificationItem } from "@codeswitchos/shared";
import { WorkerQualification } from "./WorkerQualification";

const id = (n: number) => `00000000-0000-4000-8000-${n.toString().padStart(12, "0")}`;
const jobId = id(1);
const request = (): WorkerQualificationRequest => ({ jobId, expectedJobRevision: 2, after: null, limit: 8 });
function page(input = request()): WorkerQualificationPage {
  return { request: input, binding: { jobId: input.jobId, jobRevision: input.expectedJobRevision,
    projectId: id(2), teamId: id(3), teamRevision: 3, selectionRevision: 1, workspaceId: id(4), assignmentId: id(5),
    assignmentGeneration: 1, approvedPlanRevision: 1, approvedPlanHash: "a".repeat(64), provider: "codex" },
    capturedAt: "2026-09-16T12:00:00Z", requiredGates: [...qualificationGates], items: [], scannedRecords: 0,
    nextCursor: null, readOnly: true, executionAvailable: false };
}
function evidence(): WorkerQualificationItem {
  return { id: id(6), revision: 1, jobId, projectId: id(2), profileId: id(7), provider: "codex",
    accountBindingId: id(8), accountGeneration: 2, policyRevision: 3, measuredAtMs: 1000, expiresAtMs: 2000,
    provenance: "nativeFileMeasurement", observedGates: ["runtimeFileMeasured", "runnerHelperMeasured"],
    missingGates: qualificationGates.slice(2), issues: ["expired", "missingNativeEvidence"], bindingIssues: ["workspaceUnavailable"], revoked: false,
    sources: [{ commandId: "measured", eventId: id(9), eventSequence: 3, revision: 1, eventDigest: "b".repeat(64) }] };
}
function fixture() {
  const api = { transport: "native" as const, getWorkerQualification: vi.fn().mockImplementation(async (input: WorkerQualificationRequest) => page(input)),
    prepareWorkerTurn: vi.fn(), inspectCodexRuntime: vi.fn(), connectProvider: vi.fn() };
  return api;
}
const read = async () => { fireEvent.click(screen.getByRole("button", { name: "View qualification" })); await screen.findByRole("button", { name: "Refresh qualification" }); };

describe("saved worker qualification", () => {
  it("reads only on demand and reports all gaps when no saved evidence exists", async () => {
    const api = fixture(); render(<WorkerQualification api={api} jobId={jobId} jobRevision={2} />);
    expect(api.getWorkerQualification).not.toHaveBeenCalled(); await read();
    expect(api.getWorkerQualification).toHaveBeenCalledExactlyOnceWith(request());
    expect(screen.getByText(/All 17 gates remain unproven/)).toBeInTheDocument();
    expect(screen.getByText("Runtime file measurement")).toBeInTheDocument();
    expect(screen.getByText("Prior user tool scope")).toBeInTheDocument();
    expect(api.prepareWorkerTurn).not.toHaveBeenCalled(); expect(api.inspectCodexRuntime).not.toHaveBeenCalled(); expect(api.connectProvider).not.toHaveBeenCalled();
  });
  it("shows historical coverage, current issues, and authenticated source identity", async () => {
    const api = fixture(); const result = page(); result.items = [evidence()]; result.scannedRecords = 1;
    api.getWorkerQualification.mockResolvedValue(result);
    render(<WorkerQualification api={api} jobId={jobId} jobRevision={2} />); await read();
    expect(screen.getByText("Expired")).toBeInTheDocument(); expect(screen.getByText("No current workspace allocation")).toBeInTheDocument();
    expect(screen.getByText(/Historical coverage: 2 of 17/)).toBeInTheDocument();
    expect(screen.getByText("Required evidence gaps (15)")).toBeInTheDocument();
    expect(screen.getByText(/Provider execution remains unavailable/)).toBeInTheDocument();
    expect(screen.getByText(/sequence 3, revision 1/)).toBeInTheDocument();
  });
  it("reports unproven historical ownership without enabling execution", async () => {
    const api = fixture(); const result = page(); const item = evidence();
    item.sources[0]!.projectOwnershipAuthenticated = false;
    item.issues.push("unprovenLegacyOwnership"); result.items = [item]; result.scannedRecords = 1;
    api.getWorkerQualification.mockResolvedValue(result);
    render(<WorkerQualification api={api} jobId={jobId} jobRevision={2} />); await read();
    expect(screen.getByText("Historical project ownership is unproven")).toBeInTheDocument();
    expect(screen.getByText(/Provider execution remains unavailable/)).toBeInTheDocument();
    expect(api.prepareWorkerTurn).not.toHaveBeenCalled();
  });
  it("distinguishes saved qualification from completed current native inspection", async () => {
    const api = fixture(); const result = page(); const item = evidence();
    item.sources[0]!.projectOwnershipAuthenticated = true;
    item.issues.push("currentInspectionUnavailable"); result.items = [item]; result.scannedRecords = 1;
    api.getWorkerQualification.mockResolvedValue(result);
    render(<WorkerQualification api={api} jobId={jobId} jobRevision={2} />); await read();
    expect(screen.getByText("Current qualification needs native inspection")).toBeInTheDocument();
    expect(screen.getByText(/Provider execution remains unavailable/)).toBeInTheDocument();
    expect(api.prepareWorkerTurn).not.toHaveBeenCalled();
  });
  it("keeps original qualification visible while current account and spending sources are unavailable", async () => {
    const api = fixture(); const result = page(); const item = evidence();
    item.issues.push("providerInspectionUnavailable", "admissionInspectionUnavailable"); result.items = [item]; result.scannedRecords = 1;
    api.getWorkerQualification.mockResolvedValue(result);
    render(<WorkerQualification api={api} jobId={jobId} jobRevision={2} />); await read();
    expect(screen.getByText("Current provider connection needs native inspection")).toBeInTheDocument();
    expect(screen.getByText("Current spending admission needs native inspection")).toBeInTheDocument();
    expect(screen.getByText(/sequence 3, revision 1/)).toBeInTheDocument();
    expect(api.prepareWorkerTurn).not.toHaveBeenCalled();
  });
  it("keeps partial empty scans distinct from complete absence and paginates explicitly", async () => {
    const api = fixture(); const first = page(); first.scannedRecords = 64; first.nextCursor = "opaque-next";
    api.getWorkerQualification.mockResolvedValueOnce(first).mockImplementationOnce(async input => {
      const next = page(input); next.items = [evidence()]; next.scannedRecords = 1; return next;
    });
    render(<WorkerQualification api={api} jobId={jobId} jobRevision={2} />); await read();
    expect(screen.getByText(/No matching qualification records found in the scanned pages/)).toBeInTheDocument();
    expect(screen.queryByText(/All 17 gates remain unproven/)).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Read next history page" }));
    await screen.findByText("Saved native file measurement");
    expect(api.getWorkerQualification).toHaveBeenLastCalledWith({ ...request(), after: "opaque-next" });
  });
  it("retains one page across repeated pagination and remembers earlier matches after an empty page", async () => {
    const api = fixture(); let reads = 0;
    api.getWorkerQualification.mockImplementation(async input => {
      const result = page(input); const index = reads++; result.scannedRecords = 1;
      if (index < 10) {
        const item = evidence(); item.id = id(100 + index); result.items = [item]; result.nextCursor = `page-${index + 1}`;
      }
      return result;
    });
    render(<WorkerQualification api={api} jobId={jobId} jobRevision={2} />); await read();
    for (let index = 1; index < 10; index++) {
      fireEvent.click(screen.getByRole("button", { name: "Read next history page" }));
      await screen.findByText(id(100 + index));
      expect(screen.queryByText(id(99 + index))).not.toBeInTheDocument();
      expect(screen.getAllByRole("article")).toHaveLength(1);
    }
    fireEvent.click(screen.getByRole("button", { name: "Read next history page" }));
    await screen.findByText(/10 matching records were found in earlier pages/);
    expect(screen.queryAllByRole("article")).toHaveLength(0);
    expect(screen.queryByText(/All 17 gates remain unproven/)).not.toBeInTheDocument();
    expect(screen.getByText(/11 history records scanned; 10 matching records found/)).toBeInTheDocument();
    expect(api.getWorkerQualification).toHaveBeenCalledTimes(11);
  });
  it("complete synthetic claims leave every native gate unproven", async () => {
    const api = fixture(); const result = page(); const item = evidence();
    item.provenance = "synthetic"; item.observedGates = [...qualificationGates]; item.missingGates = []; item.issues = ["synthetic"];
    result.items = [item]; result.scannedRecords = 1; api.getWorkerQualification.mockResolvedValue(result);
    render(<WorkerQualification api={api} jobId={jobId} jobRevision={2} />); await read();
    expect(screen.getByText("Synthetic evidence — cannot qualify execution")).toBeInTheDocument();
    expect(screen.getByText("Required evidence gaps (17)")).toBeInTheDocument();
    expect(screen.queryByText("Required evidence gaps (0)")).not.toBeInTheDocument();
    expect(api.prepareWorkerTurn).not.toHaveBeenCalled();
  });
  it.each(["job", "revision", "api"] as const)("fences a late response when %s changes", async change => {
    const api = fixture(); let finish!: (value: WorkerQualificationPage) => void;
    api.getWorkerQualification.mockReturnValueOnce(new Promise(resolve => { finish = resolve; }));
    const view = render(<WorkerQualification api={api} jobId={jobId} jobRevision={2} />);
    fireEvent.click(screen.getByRole("button", { name: "View qualification" }));
    const nextApi = change === "api" ? fixture() : api;
    view.rerender(<WorkerQualification api={nextApi} jobId={change === "job" ? id(20) : jobId} jobRevision={change === "revision" ? 3 : 2} />);
    await act(async () => finish(page()));
    expect(screen.queryByText("Native qualification")).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "View qualification" })).toBeInTheDocument();
  });
  it.each(["wrong job", "wrong revision", "enabled execution", "incomplete requirements", "foreign record", "fake measured gates", "invalid source"])("rejects %s without showing raw response errors", async kind => {
    const api = fixture(); const result = page(); result.items = [evidence()]; result.scannedRecords = 1;
    switch (kind) {
      case "wrong job": result.binding.jobId = id(20); break;
      case "wrong revision": result.binding.jobRevision = 9; break;
      case "enabled execution": Object.assign(result, { executionAvailable: true }); break;
      case "incomplete requirements": result.requiredGates.pop(); break;
      case "foreign record": result.items[0].projectId = id(20); break;
      case "fake measured gates": result.items[0].observedGates.push("effectiveConfiguration"); break;
      default: result.items[0].sources[0].eventId = "secret-source-payload";
    }
    api.getWorkerQualification.mockResolvedValue(result);
    render(<WorkerQualification api={api} jobId={jobId} jobRevision={2} />); await read();
    expect(screen.getByRole("alert")).toHaveTextContent("Qualification history could not be verified");
    expect(screen.queryByText("Saved native file measurement")).not.toBeInTheDocument();
    expect(screen.queryByText(/secret-source-payload/)).not.toBeInTheDocument();
  });
  it("rejects changed binding across pages and clears prior coverage", async () => {
    const api = fixture(); const first = page(); first.items = [evidence()]; first.scannedRecords = 1; first.nextCursor = "next";
    api.getWorkerQualification.mockResolvedValueOnce(first).mockImplementationOnce(async input => { const next = page(input); next.binding.teamRevision++; return next; });
    render(<WorkerQualification api={api} jobId={jobId} jobRevision={2} />); await read();
    fireEvent.click(screen.getByRole("button", { name: "Read next history page" }));
    await screen.findByRole("alert"); expect(screen.queryByText("Saved native file measurement")).not.toBeInTheDocument();
  });
  it("masks native failures and does not read browser fixtures", async () => {
    const api = fixture(); api.getWorkerQualification.mockRejectedValue(new Error("credential-cache-secret"));
    const view = render(<WorkerQualification api={api} jobId={jobId} jobRevision={2} />); await read();
    expect(screen.getByRole("alert")).not.toHaveTextContent("credential-cache-secret");
    const browser: Pick<CoordinatorApi, "transport" | "getWorkerQualification"> = { ...api, transport: "browser-preview" };
    view.rerender(<WorkerQualification api={browser} jobId={jobId} jobRevision={2} />);
    expect(screen.queryByRole("button")).not.toBeInTheDocument();
    await waitFor(() => expect(api.getWorkerQualification).toHaveBeenCalledOnce());
  });
});
