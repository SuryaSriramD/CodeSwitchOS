import { readFileSync } from "node:fs";
import { act, cleanup, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { TeamInboxIngestionStatus } from "@codeswitchos/shared";
import { createDemoApi } from "./demo";
import { InboxSyncStatus } from "./InboxSyncStatus";

const watching: TeamInboxIngestionStatus = {
  phase: "waiting", error: null,
  lastBatch: { coreInstance: "fixture-core", coreGeneration: 1, pass: 1, scannedKeys: 1, eligibleTeams: 1,
    checkpoints: [], triggerScans: [], issues: [], discoveryHasMore: false, completedPass: true, executionAvailable: false },
  coverage: { pass: 1, scannedKeys: 1, eligibleTeams: 1, teamsWithBacklog: 0, triggerTeamsChecked: 0, teamsWithTriggerBacklog: 0, recordedTriggers: 0, failedTeams: 0, complete: true },
};
const native = () => ({ ...createDemoApi(), transport: "native" as const,
  getTeamInboxIngestionStatus: vi.fn().mockResolvedValue(watching),
  reconcileTeamInbox: vi.fn(), prepareWorkerTurn: vi.fn(),
});
function deferred<T>() { let resolve!: (value: T) => void; const promise = new Promise<T>(r => { resolve = r; }); return { promise, resolve }; }
beforeEach(() => vi.useFakeTimers());
afterEach(() => { cleanup(); vi.clearAllTimers(); vi.useRealTimers(); });
const settle = () => act(async () => {});

describe("background context status", () => {
  it("reads bounded scan coverage without starting ingestion or execution", async () => {
    const api = native(); render(<InboxSyncStatus api={api} />); await settle();
    expect(screen.getByText("Watching for new recorded activity.")).toBeInTheDocument();
    expect(screen.getByText(/1 approved team checked/)).toHaveTextContent("new activity may have arrived since each check");
    expect(api.reconcileTeamInbox).not.toHaveBeenCalled(); expect(api.prepareWorkerTurn).not.toHaveBeenCalled();
    await act(async () => vi.advanceTimersByTimeAsync(2_000));
    expect(api.getTeamInboxIngestionStatus).toHaveBeenCalledTimes(2);
  });
  it("never overlaps status reads and stops scheduling after unmount", async () => {
    const api = native(), pending = deferred<TeamInboxIngestionStatus>();
    api.getTeamInboxIngestionStatus.mockReturnValue(pending.promise);
    const view = render(<InboxSyncStatus api={api} />);
    await act(async () => vi.advanceTimersByTimeAsync(10_000));
    expect(api.getTeamInboxIngestionStatus).toHaveBeenCalledTimes(1);
    view.unmount(); await act(async () => pending.resolve(watching));
    await act(async () => vi.advanceTimersByTimeAsync(10_000));
    expect(api.getTeamInboxIngestionStatus).toHaveBeenCalledTimes(1);
  });
  it("discards a pending response from a replaced API", async () => {
    const oldApi = native(), pending = deferred<TeamInboxIngestionStatus>();
    oldApi.getTeamInboxIngestionStatus.mockReturnValue(pending.promise);
    const view = render(<InboxSyncStatus api={oldApi} />);
    const current = native(); view.rerender(<InboxSyncStatus api={current} />); await settle();
    await act(async () => pending.resolve({ ...watching, phase: "stopped", error: "ownerFenced" }));
    expect(screen.getByText("Watching for new recorded activity.")).toBeInTheDocument();
    expect(screen.queryByText(/sync stopped/)).not.toBeInTheDocument();
  });
  it("rejects impossible coverage and retries without displaying raw failures", async () => {
    const api = native(); api.getTeamInboxIngestionStatus.mockResolvedValueOnce({ ...watching, coverage: { ...watching.coverage!, eligibleTeams: 99 } })
      .mockRejectedValueOnce(new Error("private runtime path and secret diagnostic"));
    render(<InboxSyncStatus api={api} />); await settle();
    expect(screen.getByText(/status is unavailable/)).toBeInTheDocument();
    await act(async () => vi.advanceTimersByTimeAsync(2_000));
    expect(screen.queryByText(/private runtime path/)).not.toBeInTheDocument();
    await act(async () => vi.advanceTimersByTimeAsync(2_000));
    expect(screen.getByText("Watching for new recorded activity.")).toBeInTheDocument();
  });
  it("does not describe an incomplete scan as synchronized", async () => {
    const api = native(); api.getTeamInboxIngestionStatus.mockResolvedValue({ ...watching, phase: "partial",
      lastBatch: { ...watching.lastBatch!, discoveryHasMore: true, completedPass: false },
      coverage: { ...watching.coverage!, teamsWithBacklog: 1, complete: false } });
    render(<InboxSyncStatus api={api} />); await settle();
    expect(screen.getByText(/checking more teams and updates/)).toBeInTheDocument();
    expect(screen.getByText(/1 with pending updates/)).toHaveTextContent("More teams may await this scan");
    expect(screen.queryByText(/This scan finished/)).not.toBeInTheDocument();
  });
  it("never invents a native owner in browser preview", async () => {
    const api = createDemoApi(), read = vi.spyOn(api, "getTeamInboxIngestionStatus");
    render(<InboxSyncStatus api={api} />); await settle();
    expect(screen.queryByRole("region", { name: "Background context sync" })).not.toBeInTheDocument();
    expect(read).not.toHaveBeenCalled();
  });
});


function reviewedStatus(backlog = false): TeamInboxIngestionStatus {
  const status = structuredClone(watching);
  const teamId = "00000000-0000-0000-0000-00000000000a";
  const projectId = "00000000-0000-0000-0000-00000000006e";
  status.phase = backlog ? "partial" : "waiting";
  status.lastBatch!.checkpoints = [{ revision: 1, teamId, projectId, sourceCursor: 10,
    inspectedEvents: 10, routedUpdates: 4, rejectedEvents: 0, lastIssue: null, hasMore: false, executionAvailable: false }];
  status.lastBatch!.triggerScans = [{ teamId, teamRevision: 3,
    recipient: { teamId, projectId, conversationId: "00000000-0000-0000-0000-0000000000d2",
      agentId: "00000000-0000-0000-0000-000000000136", role: "supervisor", generation: 1,
      approvedPlanRevision: 1, approvedPlanHash: "a".repeat(64), assignmentId: null, parentAgentId: null, parentGeneration: null },
    progress: { revision: 3, scannedThrough: 48, observedQueueBound: backlog ? 49 : 48, triggerCount: 3, hasMore: backlog },
    createdTriggerId: null, executionAvailable: false }];
  status.coverage!.triggerTeamsChecked = 1;
  status.coverage!.recordedTriggers = 3;
  status.coverage!.teamsWithTriggerBacklog = backlog ? 1 : 0;
  return status;
}

describe("supervisor trigger scan status", () => {
  it("distinguishes historical triggers from ingestion and classification backlog", async () => {
    const api = native(); api.getTeamInboxIngestionStatus.mockResolvedValue(reviewedStatus(true));
    render(<InboxSyncStatus api={api} />); await settle();
    expect(screen.getByText(/0 with pending updates/)).toBeInTheDocument();
    const summary = screen.getByText(/3 historical triggers recorded across 1 checked team/);
    expect(summary).toHaveTextContent("1 team with evidence still to scan for triggers");
    expect(summary).toHaveTextContent("do not show unresolved reviews or whether a supervisor has received them");
    expect(summary).toHaveTextContent("does not start a supervisor turn");
    expect(api.reconcileTeamInbox).not.toHaveBeenCalled();
    expect(api.prepareWorkerTurn).not.toHaveBeenCalled();
  });
  it("keeps completed historical counts visible without showing pending reviews", async () => {
    const api = native(); api.getTeamInboxIngestionStatus.mockResolvedValue(reviewedStatus());
    render(<InboxSyncStatus api={api} />); await settle();
    expect(screen.getByText("Watching for new recorded activity.")).toBeInTheDocument();
    expect(screen.getByText(/3 historical triggers/)).toHaveTextContent("0 teams with evidence still to scan");
    expect(screen.queryByRole("button")).not.toBeInTheDocument();
  });
  it.each([true, false])("keeps backfill status visible when cursors match and hasMore is %s", async hasMore => {
    // Source-derived status fixture: backfill advances the scan revision while
    // preserving the forward cursor. This is not a native wire observation.
    const status = reviewedStatus(hasMore);
    const progress = status.lastBatch!.triggerScans[0].progress;
    progress.revision = progress.scannedThrough + 1;
    progress.observedQueueBound = progress.scannedThrough;
    const api = native(); api.getTeamInboxIngestionStatus.mockResolvedValue(status);
    render(<InboxSyncStatus api={api} />); await settle();
    expect(screen.queryByText(/status is unavailable/)).not.toBeInTheDocument();
    expect(screen.getByText(hasMore ? "Context sync is checking more teams and updates." : "Watching for new recorded activity.")).toBeInTheDocument();
    expect(screen.getByText(/3 historical triggers/)).toHaveTextContent(hasMore
      ? "1 team with evidence still to scan for triggers"
      : "0 teams with evidence still to scan for triggers");
    expect(api.reconcileTeamInbox).not.toHaveBeenCalled();
    expect(api.prepareWorkerTurn).not.toHaveBeenCalled();
  });
  it("shows trigger scan failure while preserving successful ingestion coverage", async () => {
    const status = reviewedStatus(); status.phase = "partial";
    status.lastBatch!.triggerScans = [];
    status.lastBatch!.issues = [{ teamId: status.lastBatch!.checkpoints[0].teamId, code: "triggerScanUnavailable" }];
    status.coverage!.triggerTeamsChecked = 0; status.coverage!.recordedTriggers = 0; status.coverage!.failedTeams = 1;
    const api = native(); api.getTeamInboxIngestionStatus.mockResolvedValue(status);
    render(<InboxSyncStatus api={api} />); await settle();
    expect(screen.getByText(/1 check needs attention/)).toBeInTheDocument();
    expect(screen.getByText(/0 historical triggers recorded across 0 checked teams/)).toBeInTheDocument();
  });
  it("rejects malformed recipients, progress, aggregate counts and positive execution claims", async () => {
    const mutations: ((s: TeamInboxIngestionStatus) => void)[] = [
      s => { s.lastBatch!.triggerScans[0].recipient.role = "worker"; },
      s => { s.lastBatch!.triggerScans[0].recipient.parentGeneration = 1; },
      s => { s.lastBatch!.triggerScans[0].recipient.projectId = "00000000-0000-0000-0000-000000000001"; },
      s => { Object.assign(s.lastBatch!.triggerScans[0].progress, { hasMore: "true" }); s.coverage!.teamsWithTriggerBacklog = 1; },
      s => { s.lastBatch!.triggerScans[0].progress.observedQueueBound += 1; },
      s => { const p = s.lastBatch!.triggerScans[0].progress; p.revision = p.scannedThrough + 1; p.triggerCount = p.revision; s.coverage!.recordedTriggers = p.triggerCount; },
      s => { s.lastBatch!.triggerScans[0].progress.triggerCount = 4; },
      s => { s.lastBatch!.triggerScans[0].createdTriggerId = "untrusted"; },
      s => { Object.assign(s.lastBatch!.triggerScans[0], { executionAvailable: true }); },
      s => { s.lastBatch!.triggerScans.push(s.lastBatch!.triggerScans[0]); },
      s => { s.coverage!.triggerTeamsChecked = 0; },
      s => { s.coverage!.teamsWithTriggerBacklog = 2; },
      s => { s.lastBatch!.triggerScans[0].progress.hasMore = true;
        s.lastBatch!.triggerScans[0].progress.observedQueueBound += 1;
        s.coverage!.teamsWithTriggerBacklog = 0; },
      s => { s.coverage!.recordedTriggers = 2; },
      s => { s.coverage!.recordedTriggers = Number.MAX_SAFE_INTEGER + 1; },
      s => { Object.assign(s.coverage!, { triggerTeamsChecked: undefined }); },
      s => { Object.assign(s.lastBatch!, { triggerScans: undefined }); },
      s => { s.lastBatch!.issues = [{ teamId: null, code: "untrusted" as "triggerScanUnavailable" }]; },
    ];
    for (const mutate of mutations) {
      const status = reviewedStatus(); mutate(status);
      const api = native(); api.getTeamInboxIngestionStatus.mockResolvedValue(status);
      const view = render(<InboxSyncStatus api={api} />); await settle();
      expect(screen.getByText(/status is unavailable/)).toBeInTheDocument();
      expect(screen.queryByText(/historical triggers/)).not.toBeInTheDocument();
      view.unmount();
    }
  });
  it.skipIf(!process.env.CODESWITCH_TRIGGER_PUMP_WIRE_FIXTURE)("accepts the unchanged status emitted by the compiled Rust owner fixture", async () => {
    const wire = JSON.parse(readFileSync(process.env.CODESWITCH_TRIGGER_PUMP_WIRE_FIXTURE!, "utf8")) as TeamInboxIngestionStatus;
    const api = native(); api.getTeamInboxIngestionStatus.mockResolvedValue(wire);
    render(<InboxSyncStatus api={api} />); await settle();
    expect(screen.getByText("Watching for new recorded activity.")).toBeInTheDocument();
    expect(screen.getByText(/3 historical triggers recorded across 1 checked team/)).toBeInTheDocument();
    expect(screen.queryByText(/status is unavailable/)).not.toBeInTheDocument();
    expect(api.prepareWorkerTurn).not.toHaveBeenCalled();
  });
});

describe("independent check-command discovery status", () => {
  it("labels omitted historical coverage as unavailable without changing original fixture bytes", async () => {
    const api = native(); render(<InboxSyncStatus api={api} />); await settle();
    expect(screen.getByText(/Check-command discovery coverage is unavailable/)).toBeInTheDocument();
    expect(screen.queryByText(/0 batch key inspected/)).not.toBeInTheDocument();
  });
  it("keeps one pending check separate from the completed team pass", async () => {
    const value = structuredClone(watching);
    value.phase = "partial";
    value.lastBatch!.checkDiscovery = { pass: 9, scannedKeys: 1, completedPass: true, hasMore: false, disposition: "pendingObservation", issue: null };
    const api = native(); api.getTeamInboxIngestionStatus.mockResolvedValue(value);
    render(<InboxSyncStatus api={api} />); await settle();
    expect(screen.getByText(/Check-command discovery: pass 9/)).toHaveTextContent("no command outcome yet");
    expect(screen.getByText(/1 approved team checked/)).toHaveTextContent("This scan finished");
    expect(screen.getByText(/Command observations do not prove complete required checks/)).toBeInTheDocument();
    expect(api.reconcileTeamInbox).not.toHaveBeenCalled(); expect(api.prepareWorkerTurn).not.toHaveBeenCalled();
  });
  it.each([
    { pass: 1, scannedKeys: 2, completedPass: true, hasMore: false, disposition: "routed", issue: null },
    { pass: 1, scannedKeys: 1, completedPass: true, hasMore: false, disposition: null, issue: null },
    { pass: 1, scannedKeys: 0, completedPass: true, hasMore: false, disposition: "routed", issue: null },
    { pass: 1, scannedKeys: 1, completedPass: false, hasMore: true, disposition: "routed", issue: "observationUnavailable" },
    { pass: 1, scannedKeys: 1, completedPass: true, hasMore: true, disposition: "routed", issue: null },
    { pass: 1, scannedKeys: 1, completedPass: true, hasMore: false, disposition: "validated", issue: null },
    null,
  ])("rejects present malformed check coverage %j", async malformed => {
    const value = structuredClone(watching); Object.assign(value.lastBatch!, { checkDiscovery: malformed });
    const api = native(); api.getTeamInboxIngestionStatus.mockResolvedValue(value);
    render(<InboxSyncStatus api={api} />); await settle();
    expect(screen.getByText(/Background context sync status is unavailable/)).toBeInTheDocument();
    expect(screen.queryByText(/Latest scan:/)).not.toBeInTheDocument();
  });
});
