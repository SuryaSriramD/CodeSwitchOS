import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import type { IntegrationCandidateRequest, IntegrationCandidateCreation, IntegrationCandidateLookup } from "@codeswitchos/shared";
import { IntegrationCandidates } from "./IntegrationCandidates";
import { createDemoApi } from "./demo";
import { artifacts, clean, conflict, creation, inputs, project, request, receipt, id } from "./integration-candidates-test-fixtures";

function native() {
  return {
    ...createDemoApi(), transport: "native" as const,
    getIntegrationCandidateInputs: vi.fn().mockImplementation(async () => inputs()),
    getIntegrationCandidateArtifacts: vi.fn().mockImplementation(async r => artifacts(r)),
    createIntegrationCandidate: vi.fn().mockImplementation(async (r: IntegrationCandidateRequest) => creation(r)),
    getIntegrationCandidateReceipt: vi.fn().mockImplementation(async (r: IntegrationCandidateRequest): Promise<IntegrationCandidateLookup> => ({ request: r, attempt: "terminal", receipt: await receipt(r), creation: creation(r, { revision: 2, phase: "saved", ownerRetained: false, inFlight: false, receipt: await receipt(r) }) })),
    retryIntegrationCandidate: vi.fn().mockImplementation(async (r: IntegrationCandidateRequest) => creation(r, { revision: 3 })),
    stopIntegrationCandidate: vi.fn().mockImplementation(async (r: IntegrationCandidateRequest) => creation(r, { revision: 4, stopRequested: true })),
    getIntegrationCandidateHistory: vi.fn().mockResolvedValue({ items: [clean.summary.receipt], indexRevision: 1, nextAfter: null }),
    inspectIntegrationCandidate: vi.fn().mockResolvedValue(clean.summary),
    getIntegrationInspectionPage: vi.fn().mockResolvedValue(clean.page),
    getIntegrationInspectionFile: vi.fn().mockResolvedValue(clean.textFile),
  };
}
async function choose() {
  await userEvent.click(screen.getByRole("button", { name: "Refresh candidate inputs" }));
  const names = [/Load saved versions for API/, /Load saved versions for Build client/];
  for (const name of names) await userEvent.click(await screen.findByRole("button", { name }));
  const selectors = screen.getAllByRole("combobox", { name: /^Saved version for/ });
  selectors.forEach(s => expect(s).toHaveValue(""));
  for (const [i, s] of selectors.entries()) await userEvent.selectOptions(s, request.artifacts[i].artifact.artifactId);
}
const createButton = () => screen.getByRole("button", { name: "Create candidate from selected versions" });

describe("explicit immutable candidate journey", () => {
  it("does no automatic read, creation or native fallback in browser preview", () => {
    const api = { ...native(), transport: "browser-preview" as const };
    render(<IntegrationCandidates api={api} projectId={project} projectRevision={1} />);
    expect(api.getIntegrationCandidateInputs).not.toHaveBeenCalled();
    expect(screen.getByRole("button", { name: "Refresh candidate inputs" })).toBeDisabled();
    expect(api.createIntegrationCandidate).not.toHaveBeenCalled();
  });
  it("embeds required checks with no default candidate or automatic selection request", () => {
    const api = { ...native(), readIntegrationCheckSelectionContext: vi.fn(), selectRequiredIntegrationChecks: vi.fn() };
    render(<IntegrationCandidates api={api} projectId={project} projectRevision={1} />);
    expect(screen.getByRole("region", { name: "Required integration checks" })).toBeInTheDocument();
    expect(screen.getByRole("combobox", { name: "Candidate for required checks" })).toHaveValue("");
    expect(api.readIntegrationCheckSelectionContext).not.toHaveBeenCalled();
    expect(api.selectRequiredIntegrationChecks).not.toHaveBeenCalled();
  });
  it("requires two explicit saved versions and submits the older exact pins", async () => {
    const api = native(); render(<IntegrationCandidates api={api} projectId={project} projectRevision={1} />);
    await choose();
    expect(api.createIntegrationCandidate).not.toHaveBeenCalled();
    await userEvent.click(createButton());
    await waitFor(() => expect(api.createIntegrationCandidate).toHaveBeenCalledOnce());
    const actual = api.createIntegrationCandidate.mock.calls[0][0];
    expect(actual.artifacts).toEqual(request.artifacts);
    expect(actual.selection.expectedProjectId).toBe(project);
    expect(actual.commandId).not.toBe(request.commandId);
    expect(screen.queryByRole("button", { name: /run checks|apply|approve/i })).not.toBeInTheDocument();
  });
  it("retains uncertain creation across navigation and recovers only the originating command", async () => {
    const api = native(); api.createIntegrationCandidate.mockRejectedValueOnce(new Error("lost reply"));
    const ui = render(<IntegrationCandidates api={api} projectId={project} projectRevision={1} />);
    await choose(); await userEvent.click(createButton()); await screen.findByText("lost reply");
    const original = api.createIntegrationCandidate.mock.calls[0][0];
    ui.rerender(<IntegrationCandidates api={api} projectId={id(90)} projectRevision={3} />);
    await userEvent.click(screen.getByRole("button", { name: "Recover original candidate receipt" }));
    await screen.findByRole("button", { name: "Finish reviewing original request" });
    expect(api.getIntegrationCandidateReceipt).toHaveBeenCalledWith(original);
    expect(api.createIntegrationCandidate).toHaveBeenCalledOnce();
    expect(screen.getByText(/another project/)).toBeInTheDocument();
  });
  it("cannot retire an absent receipt while the original operation remains retained", async () => {
    const api = native(); api.getIntegrationCandidateReceipt.mockImplementation(async r => ({ request: r, attempt: "inFlight", receipt: null, creation: creation(r) }));
    render(<IntegrationCandidates api={api} projectId={project} projectRevision={1} />);
    await choose(); await userEvent.click(createButton());
    await userEvent.click(screen.getByRole("button", { name: "Recover original candidate receipt" }));
    expect(screen.queryByRole("button", { name: "Finish reviewing original request" })).not.toBeInTheDocument();
    expect(createButton()).toBeDisabled();
  });
  it("same-command pending save retries preserve both selected versions", async () => {
    const api = native(); api.createIntegrationCandidate.mockImplementation(async r => creation(r, { phase: "persistencePending", inFlight: false, error: "saving" }));
    render(<IntegrationCandidates api={api} projectId={project} projectRevision={1} />);
    await choose(); await userEvent.click(createButton());
    await userEvent.click(await screen.findByRole("button", { name: "Retry same candidate save" }));
    expect(api.retryIntegrationCandidate).toHaveBeenCalledWith(api.createIntegrationCandidate.mock.calls[0][0]);
    expect(api.createIntegrationCandidate).toHaveBeenCalledOnce();
  });
  it("Stop remains available while receipt lookup is in flight", async () => {
    const api = native(); let release!: (v: IntegrationCandidateLookup) => void;
    api.getIntegrationCandidateReceipt.mockImplementation(() => new Promise(resolve => { release = resolve; }));
    render(<IntegrationCandidates api={api} projectId={project} projectRevision={1} />);
    await choose(); await userEvent.click(createButton());
    await userEvent.click(screen.getByRole("button", { name: "Recover original candidate receipt" }));
    await userEvent.click(screen.getByRole("button", { name: "Stop candidate creation" }));
    expect(api.stopIntegrationCandidate).toHaveBeenCalledWith(api.createIntegrationCandidate.mock.calls[0][0]);
    const r = api.createIntegrationCandidate.mock.calls[0][0];
    await act(async () => release({ request: r, attempt: "inFlight", receipt: null, creation: creation(r) }));
    expect(screen.getByRole("button", { name: "Stop candidate creation" })).toBeDisabled();
  });
  it("returns keyboard focus only when the user retires a completed request", async () => {
    const api = native(); render(<IntegrationCandidates api={api} projectId={project} projectRevision={1} />);
    await choose(); await userEvent.click(createButton());
    await userEvent.click(screen.getByRole("button", { name: "Recover original candidate receipt" }));
    await userEvent.click(await screen.findByRole("button", { name: "Finish reviewing original request" }));
    expect(screen.getByRole("button", { name: "Refresh candidate inputs" })).toHaveFocus();
    expect(screen.queryByRole("article", { name: "Original candidate request" })).not.toBeInTheDocument();
  });
  it("discards a read completed after project navigation", async () => {
    const api = native(); let release!: (v: ReturnType<typeof inputs>) => void;
    api.getIntegrationCandidateInputs.mockImplementation(() => new Promise(resolve => { release = resolve; }));
    const ui = render(<IntegrationCandidates api={api} projectId={project} projectRevision={1} />);
    await userEvent.click(screen.getByRole("button", { name: "Refresh candidate inputs" }));
    ui.rerender(<IntegrationCandidates api={api} projectId={id(90)} projectRevision={2} />);
    await act(async () => release(inputs()));
    expect(screen.queryByRole("combobox", { name: /^Saved version for/ })).not.toBeInTheDocument();
    expect(api.createIntegrationCandidate).not.toHaveBeenCalled();
  });
  it("reads saved history and exact clean file sides without creating a new candidate", async () => {
    const api = native(); render(<IntegrationCandidates api={api} projectId={project} projectRevision={1} />);
    await userEvent.click(screen.getByRole("button", { name: "Refresh saved candidates" }));
    await userEvent.click(await screen.findByRole("button", { name: `Inspect candidate ${clean.summary.receipt.record.candidateId}` }));
    await userEvent.click(await screen.findByRole("button", { name: `${clean.textFile.entry.path} — ${clean.textFile.entry.change}` }));
    const side = await screen.findByRole("article", { name: "Combined result" });
    expect(within(side).getByLabelText("Combined result exact text").textContent).toBe(clean.textFile.sides.merged.text);
    expect(api.createIntegrationCandidate).not.toHaveBeenCalled();
  });
  it("shows conflicts without a partial merged tree or automatic approval", async () => {
    const api = native();
    api.getIntegrationCandidateHistory.mockResolvedValue({ items: [conflict.summary.receipt], indexRevision: 1, nextAfter: null });
    api.inspectIntegrationCandidate.mockResolvedValue(conflict.summary);
    api.getIntegrationInspectionPage.mockResolvedValue(conflict.page);
    api.getIntegrationInspectionFile.mockResolvedValue(conflict.conflictFile);
    const origin = conflict.summary.receipt.record.request.selection.expectedProjectId;
    render(<IntegrationCandidates api={api} projectId={origin} projectRevision={1} />);
    await userEvent.click(screen.getByRole("button", { name: "Refresh saved candidates" }));
    await userEvent.click(await screen.findByRole("button", { name: `Inspect candidate ${conflict.summary.receipt.record.candidateId}` }));
    await userEvent.click(await screen.findByRole("button", { name: `${conflict.conflictFile.entry.path} — conflict` }));
    await screen.findByText("No combined tree exists.");
    expect(screen.queryByRole("button", { name: /apply|approve/i })).not.toBeInTheDocument();
  });
  it("announces a background completion without moving keyboard focus", async () => {
    const api = native(); let resolve!: (v: IntegrationCandidateCreation) => void;
    api.createIntegrationCandidate.mockImplementation(() => new Promise(r => { resolve = r; }));
    render(<IntegrationCandidates api={api} projectId={project} projectRevision={1} />);
    await choose(); await userEvent.click(createButton());
    const refresh = screen.getByRole("button", { name: "Refresh saved candidates" }); refresh.focus();
    const r = api.createIntegrationCandidate.mock.calls[0][0];
    await act(async () => resolve(creation(r)));
    await userEvent.click(screen.getByRole("button", { name: "Recover original candidate receipt" }));
    // Recovery authenticates the receipt asynchronously after the click.
    expect(await screen.findByText("Candidate saved. It has not been checked, approved or applied.", { selector: '[role="status"]' })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Recover original candidate receipt" })).toHaveFocus();
  });
});
