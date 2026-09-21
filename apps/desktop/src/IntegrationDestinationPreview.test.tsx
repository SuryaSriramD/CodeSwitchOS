import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { IntegrationDestinationPreview } from "./IntegrationDestinationPreview";
import { createDemoApi } from "./demo";
import { clean, conflict, id, project, destinationWires, type DestinationWire } from "./integration-candidates-test-fixtures";
import type { IntegrationDestinationIdentity, IntegrationDestinationSummary } from "@codeswitchos/shared";
import { destinationRequest } from "./integration-candidates-validation";

// These are controller error/retention tests. Successful producer evidence is
// covered below and in wire tests using unchanged raw Rust service fixtures.
function native() {
  return {
    ...createDemoApi(), transport: "native" as const,
    observeIntegrationDestination: vi.fn().mockRejectedValue(new Error("observation reply unavailable")),
    getIntegrationDestinationSummary: vi.fn().mockRejectedValue(new Error("cached sample unavailable")),
    getIntegrationDestinationPage: vi.fn().mockRejectedValue(new Error("no sample")),
    stopIntegrationDestination: vi.fn().mockImplementation(async request => ({ request, stopRequested: true as const })),
  };
}
const candidate = clean.summary.receipt;
const request = destinationRequest(candidate);
const select = () => screen.getByRole("combobox", { name: "Saved candidate for destination preview" });
const check = () => screen.getByRole("button", { name: "Check destination" });
async function choose() {
  await userEvent.selectOptions(select(), candidate.record.candidateId);
}

describe("explicit destination observation ownership", () => {
  it("has no automatic selection or checkout read", async () => {
    const api = native();
    render(<IntegrationDestinationPreview api={api} projectId={project} projectRevision={1} candidates={[candidate]} />);
    expect(select()).toHaveValue("");
    expect(check()).toBeDisabled();
    await choose();
    expect(api.observeIntegrationDestination).not.toHaveBeenCalled();
    await userEvent.click(check());
    await screen.findByRole("alert");
    expect(api.observeIntegrationDestination).toHaveBeenCalledExactlyOnceWith(request);
    expect(Object.keys(api.observeIntegrationDestination.mock.calls[0][0]).sort()).toEqual([
      "candidateId", "expectedMergeDigest", "expectedRevision", "projectId",
    ]);
    expect(screen.queryByRole("button", { name: /approve|apply|run checks/i })).not.toBeInTheDocument();
  });
  it("browser preview never invents a native observation", () => {
    const api = { ...native(), transport: "browser-preview" as const };
    render(<IntegrationDestinationPreview api={api} projectId={project} projectRevision={1} candidates={[candidate]} />);
    expect(select()).toBeDisabled();
    expect(check()).toBeDisabled();
    expect(api.observeIntegrationDestination).not.toHaveBeenCalled();
  });
  it("merge-conflicted candidates cannot be checked", () => {
    const api = native();
    const conflicted = conflict.summary.receipt;
    render(<IntegrationDestinationPreview api={api} projectId={conflicted.record.request.selection.expectedProjectId} projectRevision={1} candidates={[conflicted]} />);
    expect(screen.getByRole("option", { name: /resolve merge conflicts first/ })).toBeDisabled();
    expect(check()).toBeDisabled();
  });
  it("retains a late reply under its original candidate after project navigation", async () => {
    const api = native();
    let reject!: (error: Error) => void;
    api.observeIntegrationDestination.mockImplementation(() => new Promise((_, no) => { reject = no; }));
    const view = render(<IntegrationDestinationPreview api={api} projectId={project} projectRevision={1} candidates={[candidate]} />);
    await choose();
    await userEvent.click(check());
    view.rerender(<IntegrationDestinationPreview api={api} projectId={id(95)} projectRevision={2} candidates={[]} />);
    expect(select()).toHaveValue("");
    await act(async () => reject(new Error("late original error")));
    expect(await screen.findByText("late original error")).toBeInTheDocument();
    expect(screen.getByText(/another project/)).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Recover frozen destination preview" }));
    await screen.findByText("cached sample unavailable");
    expect(api.getIntegrationDestinationSummary).toHaveBeenCalledExactlyOnceWith(request);
    expect(api.observeIntegrationDestination).toHaveBeenCalledOnce();
  });
  it("an in-flight read survives unmount and notifies the remounted original API", async () => {
    const api = native();
    let reject!: (error: Error) => void;
    api.observeIntegrationDestination.mockImplementation(() => new Promise((_, no) => { reject = no; }));
    const first = render(<IntegrationDestinationPreview api={api} projectId={project} projectRevision={1} candidates={[candidate]} />);
    await choose();
    await userEvent.click(check());
    first.unmount();
    render(<IntegrationDestinationPreview api={api} projectId={project} projectRevision={1} candidates={[candidate]} />);
    expect(check()).toBeDisabled();
    await act(async () => reject(new Error("original read finished after remount")));
    expect(await screen.findByText("original read finished after remount")).toBeInTheDocument();
    expect(api.observeIntegrationDestination).toHaveBeenCalledOnce();
  });
  it("Stop remains available during observation and uses original pins", async () => {
    const api = native();
    let reject!: (error: Error) => void;
    api.observeIntegrationDestination.mockImplementation(() => new Promise((_, no) => { reject = no; }));
    render(<IntegrationDestinationPreview api={api} projectId={project} projectRevision={1} candidates={[candidate]} />);
    await choose();
    await userEvent.click(check());
    await userEvent.click(screen.getByRole("button", { name: "Stop destination observation" }));
    expect(api.stopIntegrationDestination).toHaveBeenCalledExactlyOnceWith(request);
    expect(check()).toBeDisabled();
    expect(screen.getByRole("button", { name: "Recover frozen destination preview" })).toBeDisabled();
    await act(async () => reject(new Error("cancelled original observation")));
    await screen.findByText("cancelled original observation");
    expect(api.getIntegrationDestinationPage).not.toHaveBeenCalled();
    expect(api.observeIntegrationDestination).toHaveBeenCalledOnce();
  });
  it("blocks a fresh observation until an outstanding Stop reply settles", async () => {
    const api = native();
    let finish!: (value: { request: typeof request; stopRequested: true }) => void;
    api.stopIntegrationDestination.mockImplementation(() => new Promise(resolve => { finish = resolve; }));
    render(<IntegrationDestinationPreview api={api} projectId={project} projectRevision={1} candidates={[candidate]} />);
    await choose();
    await userEvent.click(check());
    await screen.findByRole("alert");
    await userEvent.click(screen.getByRole("button", { name: "Stop destination observation" }));
    expect(check()).toBeDisabled();
    await act(async () => finish({ request, stopRequested: true }));
    await waitFor(() => expect(check()).not.toBeDisabled());
  });
  it("original creation excludes a fresh destination observation", async () => {
    const api = native();
    const view = render(<IntegrationDestinationPreview api={api} projectId={project} projectRevision={1} candidates={[candidate]} />);
    await choose();
    view.rerender(<IntegrationDestinationPreview api={api} projectId={project} projectRevision={1} candidates={[candidate]} creationRetained />);
    expect(select()).toBeDisabled();
    expect(check()).toBeDisabled();
    expect(api.observeIntegrationDestination).not.toHaveBeenCalled();
  });
  it("scope revision resets selection without retargeting the retained request", async () => {
    const api = native();
    const view = render(<IntegrationDestinationPreview api={api} projectId={project} projectRevision={1} candidates={[candidate]} />);
    await choose();
    await userEvent.click(check());
    await screen.findByRole("alert");
    view.rerender(<IntegrationDestinationPreview api={api} projectId={project} projectRevision={2} candidates={[candidate]} />);
    expect(select()).toHaveValue("");
    expect(screen.getByText(/project selection changed/)).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Recover frozen destination preview" }));
    await screen.findByText("cached sample unavailable");
    expect(api.getIntegrationDestinationSummary).toHaveBeenCalledWith(request);
  });
  it("explicit dismissal returns focus without a new observation", async () => {
    const api = native();
    render(<IntegrationDestinationPreview api={api} projectId={project} projectRevision={1} candidates={[candidate]} />);
    await choose();
    await userEvent.click(check());
    await screen.findByRole("alert");
    await userEvent.click(screen.getByRole("button", { name: "Dismiss destination preview" }));
    expect(select()).toHaveFocus();
    expect(screen.queryByRole("article", { name: "Original destination observation" })).not.toBeInTheDocument();
    expect(api.observeIntegrationDestination).toHaveBeenCalledOnce();
  });
});

function observed(wire: DestinationWire) {
  return {
    ...native(),
    observeIntegrationDestination: vi.fn().mockResolvedValue(wire.summary),
    getIntegrationDestinationSummary: vi.fn().mockResolvedValue(wire.summary),
    getIntegrationDestinationPage: vi.fn().mockImplementation(async (request: IntegrationDestinationIdentity & { after: number; limit: number }) => {
      const page = wire.pages.find(page => page.after === request.after);
      if (!page) throw new Error("The original page is unavailable");
      return page;
    }),
  };
}
async function observeWire(wire: DestinationWire, api = observed(wire)) {
  const view = render(<IntegrationDestinationPreview api={api} projectId={wire.summary.request.projectId} projectRevision={1} candidates={[wire.receipt]} />);
  await userEvent.selectOptions(select(), wire.receipt.record.candidateId);
  await userEvent.click(check());
  return { api, view };
}

describe("destination preview from actual encrypted-service observations", () => {
  it("shows a clean no-change sample with required check evidence still unavailable", async () => {
    const { api } = await observeWire(destinationWires.clean);
    expect(await screen.findByText("No affected paths.")).toBeInTheDocument();
    expect(screen.getByText("Complete required check evidence is unavailable")).toBeInTheDocument();
    expect(screen.getByText(/Files may have changed since this sample/)).toBeInTheDocument();
    expect(screen.getByText(/historical index comparison is available/)).toBeInTheDocument();
    expect(api.observeIntegrationDestination).toHaveBeenCalledExactlyOnceWith(destinationWires.clean.summary.request);
    expect(screen.queryByRole("button", { name: /apply|approve|run checks/i })).not.toBeInTheDocument();
  });
  it("shows actual dirty paths, collision, HEAD, index and mode/hash observations", async () => {
    const wire = destinationWires.dirty;
    await observeWire(wire);
    const paths = await screen.findByRole("region", { name: "Observed affected paths" });
    await userEvent.click(within(paths).getByText(/app.txt — modified/, { selector: "summary" }));
    await userEvent.click(within(paths).getByText(/right.bin — added/, { selector: "summary" }));
    expect(within(paths).getByText("Changed since the original capture")).toBeInTheDocument();
    expect(within(paths).getByText("A destination path collides with this change")).toBeInTheDocument();
    expect(screen.getByText(wire.summary.observedHead!)).toBeInTheDocument();
    expect(screen.getByText(wire.summary.indexHash!)).toBeInTheDocument();
    expect(within(paths).getByText(wire.pages[0].entries[0].destination!.contentHash)).toBeInTheDocument();
    expect(within(paths).getByText(/Stage 0 · mode 100644/)).toBeInTheDocument();
    expect(screen.getByText("Affected destination paths need review")).toBeInTheDocument();
  });
  it("keeps actual stopped-plan input ineligibility visible without authorizing a historical candidate", async () => {
    await observeWire(destinationWires.stoppedPlan);
    expect(await screen.findByText("The original candidate inputs are no longer eligible")).toBeInTheDocument();
    expect(screen.getByText("Application remains unavailable")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /approve|apply/i })).not.toBeInTheDocument();
  });
  it("pages the frozen 70-path observation without rereading the checkout", async () => {
    const wire = destinationWires.pages;
    const { api } = await observeWire(wire);
    expect(await screen.findByText("Paths 1–64 of 70")).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Next observed paths" }));
    expect(await screen.findByText("Paths 65–70 of 70")).toBeInTheDocument();
    expect(screen.queryByText(/entry-000.txt — added/)).not.toBeInTheDocument();
    expect(screen.getByText(/entry-069.txt — added/)).toBeInTheDocument();
    expect(api.getIntegrationDestinationPage.mock.calls[1][0]).toEqual({
      projectId: wire.summary.request.projectId, candidateId: wire.summary.request.candidateId,
      mergeDigest: wire.summary.request.expectedMergeDigest, observationDigest: wire.summary.observationDigest,
      after: 64, limit: 64,
    });
    await userEvent.click(screen.getByRole("button", { name: "First observed paths" }));
    await screen.findByText("Paths 1–64 of 70");
    expect(api.observeIntegrationDestination).toHaveBeenCalledOnce();
  });
  it("recovers the exact cached sample and reports a page failure without a new observation", async () => {
    const wire = destinationWires.candidate, api = observed(wire);
    api.getIntegrationDestinationPage.mockRejectedValueOnce(new Error("page reply unavailable"));
    await observeWire(wire, api);
    expect(await screen.findByText("page reply unavailable")).toBeInTheDocument();
    expect(screen.getByText("Frozen destination preview")).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Recover frozen destination preview" }));
    expect(await screen.findByText("Paths 1–2 of 2")).toBeInTheDocument();
    expect(api.getIntegrationDestinationSummary).toHaveBeenCalledExactlyOnceWith(wire.summary.request);
    expect(api.observeIntegrationDestination).toHaveBeenCalledOnce();
  });
  it("keeps a late successful sample tied to its original candidate after navigation", async () => {
    const wire = destinationWires.dirty, api = observed(wire);
    let finish!: (value: IntegrationDestinationSummary) => void;
    api.observeIntegrationDestination.mockImplementation(() => new Promise(resolve => { finish = resolve; }));
    const { view } = await observeWire(wire, api);
    view.rerender(<IntegrationDestinationPreview api={api} projectId={id(96)} projectRevision={2} candidates={[]} />);
    await act(async () => finish(wire.summary));
    expect(await screen.findByText("Paths 1–2 of 2")).toBeInTheDocument();
    expect(screen.getByText(wire.summary.request.candidateId)).toBeInTheDocument();
    expect(screen.getByText(/another project/)).toBeInTheDocument();
    expect(api.getIntegrationDestinationPage.mock.calls[0][0].projectId).toBe(wire.summary.request.projectId);
    expect(api.observeIntegrationDestination).toHaveBeenCalledOnce();
  });
  it("retains a completed sample arriving after Stop without issuing another page read", async () => {
    const wire = destinationWires.candidate, api = observed(wire);
    let finish!: (value: IntegrationDestinationSummary) => void;
    api.observeIntegrationDestination.mockImplementation(() => new Promise(resolve => { finish = resolve; }));
    await observeWire(wire, api);
    await userEvent.click(screen.getByRole("button", { name: "Stop destination observation" }));
    await act(async () => finish(wire.summary));
    expect(await screen.findByText("Observed repository metadata")).toBeInTheDocument();
    expect(screen.getByRole("status")).toHaveTextContent("Stop requested. Any displayed sample remains frozen.");
    expect(api.getIntegrationDestinationPage).not.toHaveBeenCalled();
    expect(screen.getByRole("button", { name: "Recover frozen destination preview" })).toBeDisabled();
  });
  it("rejects a cached observation identity change instead of replacing the original sample", async () => {
    const wire = destinationWires.candidate, api = observed(wire);
    await observeWire(wire, api);
    await screen.findByText("Paths 1–2 of 2");
    api.getIntegrationDestinationSummary.mockResolvedValue({ ...wire.summary, observationDigest: "a".repeat(64) });
    await userEvent.click(screen.getByRole("button", { name: "Recover frozen destination preview" }));
    expect(await screen.findByText(/retained destination sample changed/)).toBeInTheDocument();
    expect(api.getIntegrationDestinationPage).toHaveBeenCalledOnce();
    expect(api.observeIntegrationDestination).toHaveBeenCalledOnce();
  });
});
