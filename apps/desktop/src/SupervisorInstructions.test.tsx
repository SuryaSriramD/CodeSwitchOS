import { act, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import type { ProductionSelection, ProductionTeamPlan, SupervisorDecisionSummary, SupervisorInstructionItem, SupervisorInstructionsPage, SupervisorInstructionsRequest } from "@codeswitchos/shared";
import { SupervisorInstructions, supervisorInstructionsBinding } from "./SupervisorInstructions";

const id = (n: number) => `00000000-0000-4000-8000-${String(n).padStart(12, "0")}`;
const at = "2026-09-16T10:00:00Z";
const provenance = { actor: { type: "user" as const }, coreInstance: id(99), coreGeneration: 1, redacted: false };
const selection: ProductionSelection = { revision: 1, projectId: id(1), teamId: id(2), conversationId: id(3), supervisorId: id(4), supervisorProvider: "codex", objective: "Build", redacted: false, registrationDigest: "a".repeat(64), slots: [{ assignmentId: id(6), workerId: id(5) }] };
const team: ProductionTeamPlan = { revision: 3, projectId: id(1), teamId: id(2), conversationId: id(3), supervisorId: id(4), supervisorProvider: "codex", supervisorGeneration: 1, objective: "Build", objectiveRevision: 1, draftRevision: 1, status: "approved", draft: null, assignmentHistory: {}, lastChange: provenance,
  approved: { revision: 1, contentHash: "b".repeat(64), approvedBy: provenance, assignments: [{ id: id(6), workerId: id(5), generation: 1, provider: "codex", title: "Server", scope: ["src/server"], deliverables: ["Code"], acceptanceChecks: ["Test"], dependsOn: [] }] } };
const binding = supervisorInstructionsBinding(selection, team);
const source = { runId: id(7), actionId: id(8), runGeneration: 1, contextReceiptCommandId: "original-context", admissionCommandId: "original-admission", resultCommandId: "original-result" };
const decision = (n = 1): SupervisorDecisionSummary => ({ decisionId: id(100 + n), commandId: `decision-${n}`, source,
  kind: "proposeInstructions", note: `Saved decision ${n}`, recordedAt: at, proposedInstructionIds: [id(200 + n)],
  evidence: [{ sequence: n, updateId: `update-${n}`, source: { projectionKey: "native.dispatch.v1", commandId: "original-evidence", revision: 1, eventId: id(20 + n), eventSequence: n, eventKind: "nativeDispatchObserved", recordedAt: at, eventDigest: "c".repeat(64), projectionDigest: "d".repeat(64) } }] });
const instruction = (n = 1): SupervisorInstructionItem => ({ source, decisionRecordedAt: at,
  record: { instructionId: id(200 + n), decisionId: id(100 + n), sequence: n, target: binding.workers[0], approvedScope: ["src/server"], guidance: `Untrusted guidance ${n}`, state: "proposedPendingAdmission", deliveryStatus: "notQueued", executionAvailable: false } });
function page(request: SupervisorInstructionsRequest, changes: Partial<SupervisorInstructionsPage> = {}): SupervisorInstructionsPage {
  return { request, binding, capturedAt: at, progress: { revision: 2, decidedThrough: 1, observedQueueBound: 3, hasMore: true },
    decisions: request.targetAssignmentId ? [] : [decision()], instructions: request.targetAssignmentId ? [instruction()] : [],
    proposedThrough: request.targetAssignmentId ? 1 : null, scannedRecords: 1, nextCursor: null, readOnly: true, executionAvailable: false, ...changes };
}
const api = () => ({ transport: "native" as const, getSupervisorInstructions: vi.fn<(r: SupervisorInstructionsRequest) => Promise<SupervisorInstructionsPage>>().mockImplementation(async request => page(request)) });
const refresh = () => userEvent.click(screen.getByRole("button", { name: "Refresh supervisor history" }));
const selectWorker = () => userEvent.selectOptions(screen.getByRole("combobox"), id(6));
function pending<T>() { let resolve!: (value: T) => void; const promise = new Promise<T>(yes => { resolve = yes; }); return { promise, resolve }; }

describe("read-only supervisor decision and proposal status", () => {
  it("reads only on explicit action and disables browser preview without sample evidence", async () => {
    const native = api(); const view = render(<SupervisorInstructions api={native} selection={selection} team={team} />);
    expect(native.getSupervisorInstructions).not.toHaveBeenCalled(); view.rerender(<SupervisorInstructions api={{ ...native, transport: "browser-preview" }} selection={selection} team={team} />);
    expect(screen.getByRole("button", { name: "Refresh supervisor history" })).toBeDisabled(); expect(screen.getByRole("status")).toHaveTextContent(/unavailable in browser preview/);
  });
  it("binds selected team reads and distinguishes decision progress from proposed work", async () => {
    const native = api(); render(<SupervisorInstructions api={native} selection={selection} team={team} />); await refresh();
    expect(await screen.findByText("Saved decision 1")).toBeVisible(); expect(native.getSupervisorInstructions).toHaveBeenCalledExactlyOnceWith({ selection: { expectedProjectId: id(1), expectedTeamId: id(2), expectedSelectionRevision: 1 }, expectedTeamRevision: 3, targetAssignmentId: null, after: null, limit: 8 });
    expect(screen.getByText(/Decided through 1/)).toHaveTextContent("Queue bound at that recorded progress: 3");
    expect(screen.getByText(/separate from delivery receipts/)).toBeVisible(); expect(screen.getByText("original-result")).toBeInTheDocument();
    await selectWorker(); expect(screen.queryByText("Saved decision 1")).not.toBeInTheDocument(); expect(native.getSupervisorInstructions).toHaveBeenCalledOnce(); await refresh();
    expect(await screen.findByText("Untrusted guidance 1")).toBeVisible(); expect(screen.getByText("Proposed · pending admission · not queued · not executed")).toBeVisible();
    expect(native.getSupervisorInstructions).toHaveBeenLastCalledWith(expect.objectContaining({ targetAssignmentId: id(6), after: null }));
    expect(screen.queryByRole("button", { name: /approve|queue|execute|send|start/i })).not.toBeInTheDocument();
  });
  it("renders source guidance as escaped text", async () => {
    const native = api(); const value = instruction(); value.record.guidance = '<img src=x onerror="evil()">';
    native.getSupervisorInstructions.mockImplementation(async request => page(request, { instructions: [value], decisions: [], proposedThrough: 1 }));
    render(<SupervisorInstructions api={native} selection={selection} team={team} />); await selectWorker(); await refresh();
    expect(await screen.findByText(value.record.guidance)).toBeVisible(); expect(screen.queryByRole("img")).not.toBeInTheDocument();
  });
  it("shows empty and partial history without claiming universal absence or simulating decisions", async () => {
    const native = api(); native.getSupervisorInstructions.mockImplementation(async request => page(request, { decisions: [], scannedRecords: 64, nextCursor: "bounded-cursor" }));
    render(<SupervisorInstructions api={native} selection={selection} team={team} />); await refresh();
    expect(await screen.findByText("No matching decisions in this page. More history remains.")).toBeVisible(); expect(screen.queryByText("Saved decision 1")).not.toBeInTheDocument();
  });
  it("retains exactly one page after repeated pagination and passes each exact cursor", async () => {
    const native = api(); let number = 0;
    native.getSupervisorInstructions.mockImplementation(async request => { number++; return page(request, { decisions: [decision(number)], nextCursor: `cursor-${number}` }); });
    render(<SupervisorInstructions api={native} selection={selection} team={team} />); await refresh();
    for (let n = 2; n <= 20; n++) {
      await userEvent.click(await screen.findByRole("button", { name: "Next supervisor history page" }));
      expect(await screen.findByText(`Saved decision ${n}`)).toBeVisible(); expect(screen.queryByText(`Saved decision ${n - 1}`)).not.toBeInTheDocument();
      expect(screen.getAllByText(/^Saved decision /)).toHaveLength(1);
      expect(native.getSupervisorInstructions).toHaveBeenLastCalledWith(expect.objectContaining({ after: `cursor-${n - 1}` }));
    }
  });
  it("rejects mismatched binding, parent generation, authority flags, source and nested bounds", async () => {
    const variants: ((p: SupervisorInstructionsPage) => void)[] = [
      p => { p.binding = { ...p.binding, teamRevision: 4 }; },
      p => { p.binding = { ...p.binding, workers: [{ ...p.binding.workers[0], parentGeneration: 2 }] }; },
      p => { p.executionAvailable = true as false; },
      p => { p.decisions[0].source = { ...source, resultCommandId: "x".repeat(257) }; },
      p => { p.decisions[0].note = "界".repeat(700); },
      p => { p.decisions[0].evidence = Array.from({ length: 17 }, () => p.decisions[0].evidence[0]); },
      p => { p.request = { ...p.request, after: "unrequested" }; },
      p => { p.decisions = Array.from({ length: 9 }, (_, n) => decision(n + 1)); },
    ];
    for (const change of variants) {
      const native = api(); native.getSupervisorInstructions.mockImplementation(async request => { const result = page(request); change(result); return result; });
      const mounted = render(<SupervisorInstructions api={native} selection={selection} team={team} />); await refresh();
      expect(await screen.findByRole("alert")).toHaveTextContent(/could not be verified/); expect(screen.queryByText("Saved decision 1")).not.toBeInTheDocument(); mounted.unmount();
    }
  });
  it("rejects another worker's guidance and noncontiguous proposal pages", async () => {
    for (const mutate of [(item: SupervisorInstructionItem) => { item.record.target = { ...item.record.target, generation: 2 }; }, (item: SupervisorInstructionItem) => { item.record.sequence = 2; }, (item: SupervisorInstructionItem) => { item.record.guidance = "x".repeat(8193); }]) {
      const native = api(); native.getSupervisorInstructions.mockImplementation(async request => { const item = instruction(); mutate(item); return page(request, { instructions: [item] }); });
      const mounted = render(<SupervisorInstructions api={native} selection={selection} team={team} />); await selectWorker(); await refresh();
      expect(await screen.findByRole("alert")).toBeVisible(); expect(screen.queryByText("Untrusted guidance 1")).not.toBeInTheDocument(); mounted.unmount();
    }
  });
  it("fences delayed responses across mode and selection replacement", async () => {
    const native = api(), delayed = pending<SupervisorInstructionsPage>(); native.getSupervisorInstructions.mockReturnValue(delayed.promise);
    const mounted = render(<SupervisorInstructions api={native} selection={selection} team={team} />); await refresh();
    const request = native.getSupervisorInstructions.mock.calls[0][0]; await selectWorker(); await act(async () => delayed.resolve(page(request)));
    expect(screen.queryByText("Saved decision 1")).not.toBeInTheDocument();
    const later = pending<SupervisorInstructionsPage>(); native.getSupervisorInstructions.mockReturnValue(later.promise); await refresh();
    const workerRequest = native.getSupervisorInstructions.mock.calls[1][0]; mounted.rerender(<SupervisorInstructions api={api()} selection={selection} team={{ ...team, revision: 4 }} />);
    await act(async () => later.resolve(page(workerRequest))); expect(screen.queryByText("Untrusted guidance 1")).not.toBeInTheDocument(); mounted.unmount();
  });
  it("independently fences API, team, parent generation, selection revision and unmount", async () => {
    for (const change of ["api", "team", "parent", "selection", "unmount"]) {
      const native = api(), delayed = pending<SupervisorInstructionsPage>(); native.getSupervisorInstructions.mockReturnValue(delayed.promise);
      const mounted = render(<SupervisorInstructions api={native} selection={selection} team={team} />); await refresh();
      const request = native.getSupervisorInstructions.mock.calls[0][0];
      if (change === "unmount") mounted.unmount();
      else mounted.rerender(<SupervisorInstructions api={change === "api" ? api() : native}
        selection={change === "selection" ? { ...selection, revision: 2 } : selection}
        team={change === "team" ? { ...team, revision: 4 } : change === "parent" ? { ...team, supervisorGeneration: 2 } : team} />);
      await act(async () => delayed.resolve(page(request))); expect(screen.queryByText("Saved decision 1")).not.toBeInTheDocument(); mounted.unmount();
    }
  });
  it("clears pages and never renders raw backend error details", async () => {
    const native = api(); render(<SupervisorInstructions api={native} selection={selection} team={team} />); await refresh(); await screen.findByText("Saved decision 1");
    native.getSupervisorInstructions.mockRejectedValue("credential /private/provider/config secret"); await refresh(); expect(await screen.findByRole("alert")).toHaveTextContent(/could not be verified/);
    expect(screen.queryByText(/credential|\/private/)).not.toBeInTheDocument(); expect(screen.queryByText("Saved decision 1")).not.toBeInTheDocument();
  });
});
