import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { act, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import type { InboxRecipient, RecipientInboxPage, TeamInboxIngestionView } from "@codeswitchos/shared";
import { createDemoApi } from "./demo";
import { TeamInbox } from "./TeamInbox";

const recipient: InboxRecipient = { projectId: "project", conversationId: "conversation", teamId: "team", approvedPlanRevision: 2, approvedPlanHash: "hash", role: "supervisor", agentId: "supervisor", generation: 1, assignmentId: null, parentAgentId: null, parentGeneration: null };
const ingestion: TeamInboxIngestionView = { revision: 1, teamId: "team", projectId: "project", sourceCursor: 5, inspectedEvents: 4, routedUpdates: 1, rejectedEvents: 0, lastIssue: null, hasMore: false, executionAvailable: false };
const page = (fields: Partial<RecipientInboxPage> = {}): RecipientInboxPage => ({
  recipient, revision: 1, queuedThrough: 1, includedThrough: 0, providerAcceptedThrough: 0, acknowledgedThrough: 0, pendingCount: 1, currentAuthority: true,
  entries: [{ sequence: 1, recipient, update: { updateId: "update", projectId: "project", conversationId: "conversation", teamId: "team", approvedPlanRevision: 2, approvedPlanHash: "hash", author: { type: "user" }, source: { projectionKey: "plan", commandId: "approval", revision: 2, eventId: "event", eventSequence: 5, eventKind: "teamPlanChanged", recordedAt: "2026-09-16T10:00:00Z", eventDigest: "event-hash", projectionDigest: "projection-hash" }, sourceDetailScope: "userApprovedPlan", evidenceKind: "observed", title: "Approved assignment evidence", detail: "The approved plan was recorded.", detailTruncated: false, simulation: false, instruction: false } }], nextCursor: null, executionAvailable: false, ...fields,
});
const native = () => ({ ...createDemoApi(), transport: "native" as const,
  reconcileTeamInbox: vi.fn().mockResolvedValue(ingestion),
  getTeamInboxRecipients: vi.fn().mockResolvedValue({ teamId: "team", teamRevision: 3, recipients: [recipient] }),
  getTeamInbox: vi.fn().mockResolvedValue(page()),
});
function deferred<T>() { let resolve!: (value: T) => void; const promise = new Promise<T>((r) => { resolve = r; }); return { promise, resolve }; }

describe("shared work inboxes", () => {
  it("keeps saved worker names when recipient UUID order is reversed", async () => {
    const api = native();
    const worker = (agentId: string, assignmentId: string): InboxRecipient => ({ ...recipient, role: "worker", agentId, assignmentId, parentAgentId: recipient.agentId, parentGeneration: 1 });
    const service = worker("zzz-service", "service-assignment");
    const interfaceWorker = worker("aaa-interface", "interface-assignment");
    api.getTeamInboxRecipients.mockResolvedValue({ teamId: "team", teamRevision: 3, recipients: [interfaceWorker, service, recipient] });
    api.getTeamInbox.mockImplementation(async (query: { recipient: InboxRecipient }) => page({ recipient: query.recipient, entries: [] }));
    render(<TeamInbox api={api} teamId="team" projectId="project" teamRevision={3} workerAssignments={[
      { id: service.assignmentId!, workerId: service.agentId, title: "Service evidence" },
      { id: interfaceWorker.assignmentId!, workerId: interfaceWorker.agentId, title: "Interface evidence" },
    ]} />);
    await userEvent.click(screen.getByRole("button", { name: "Refresh shared evidence" }));
    const inbox = await screen.findByRole("combobox", { name: "Agent inbox" });
    expect(screen.getByRole("option", { name: "Worker 1: Service evidence · zzz-serv" })).toHaveValue(service.agentId);
    expect(screen.getByRole("option", { name: "Worker 2: Interface evidence · aaa-inte" })).toHaveValue(interfaceWorker.agentId);
    await userEvent.selectOptions(inbox, service.agentId);
    expect(api.getTeamInbox).toHaveBeenLastCalledWith({ recipient: service, after: null, limit: 16 });
  });
  it("routes only on explicit refresh and labels queued facts separately from inclusion", async () => {
    const api = native(); render(<TeamInbox api={api} teamId="team" projectId="project" teamRevision={3} />);
    expect(api.reconcileTeamInbox).not.toHaveBeenCalled(); expect(api.getTeamInbox).not.toHaveBeenCalled();
    await userEvent.click(screen.getByRole("button", { name: "Refresh shared evidence" }));
    expect(await screen.findByText("Approved assignment evidence")).toBeInTheDocument();
    expect(api.reconcileTeamInbox).toHaveBeenCalledExactlyOnceWith({ teamId: "team", maxEvents: 16 });
    expect(api.getTeamInbox).toHaveBeenCalledExactlyOnceWith({ recipient, after: null, limit: 16 });
    expect(screen.getByText(/Included through 0/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Compile shared context preview" })).toBeEnabled();
    expect(screen.queryByRole("button", { name: /Run|Send|Approve|Instruct/ })).not.toBeInTheDocument();
  });
  it("pagination reads the exact recipient cursor without rerouting or accumulating entries", async () => {
    const api = native(); api.getTeamInbox.mockResolvedValueOnce(page({ nextCursor: "bounded-cursor" })).mockResolvedValueOnce(page({ entries: [] }));
    render(<TeamInbox api={api} teamId="team" projectId="project" teamRevision={3} />);
    await userEvent.click(screen.getByRole("button", { name: "Refresh shared evidence" }));
    await screen.findByText("Approved assignment evidence");
    await userEvent.click(screen.getByRole("button", { name: "Next inbox page" }));
    expect(await screen.findByText("No updates in this page.")).toBeInTheDocument();
    expect(screen.queryByText("Approved assignment evidence")).not.toBeInTheDocument();
    expect(api.getTeamInbox).toHaveBeenLastCalledWith({ recipient, after: "bounded-cursor", limit: 16 });
    expect(api.reconcileTeamInbox).toHaveBeenCalledTimes(1);
  });
  it("discards a previous team response and performs no further calls for it", async () => {
    const api = native(); const pending = deferred<TeamInboxIngestionView>(); api.reconcileTeamInbox.mockReturnValue(pending.promise);
    const view = render(<TeamInbox api={api} teamId="team" projectId="project" teamRevision={3} />);
    await userEvent.click(screen.getByRole("button", { name: "Refresh shared evidence" }));
    view.rerender(<TeamInbox api={api} teamId="new-team" projectId="new-project" teamRevision={1} />);
    await act(async () => pending.resolve(ingestion));
    expect(api.getTeamInboxRecipients).not.toHaveBeenCalled(); expect(screen.queryByText(/Source events inspected:/)).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Refresh shared evidence" })).toBeEnabled();
  });
  it("rejects foreign recipient bindings without displaying their content", async () => {
    const api = native(); api.getTeamInbox.mockResolvedValue(page({ recipient: { ...recipient, parentGeneration: 999 } }));
    render(<TeamInbox api={api} teamId="team" projectId="project" teamRevision={3} />);
    await userEvent.click(screen.getByRole("button", { name: "Refresh shared evidence" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("could not be verified");
    expect(screen.queryByText("Approved assignment evidence")).not.toBeInTheDocument();
  });
  it("continues bounded ingestion only after another explicit refresh", async () => {
    const api = native(); api.reconcileTeamInbox.mockResolvedValueOnce({ ...ingestion, hasMore: true }).mockResolvedValueOnce(ingestion);
    render(<TeamInbox api={api} teamId="team" projectId="project" teamRevision={3} />);
    await userEvent.click(screen.getByRole("button", { name: "Refresh shared evidence" }));
    await waitFor(() => expect(screen.getByRole("button", { name: "Continue refreshing shared evidence" })).toBeEnabled());
    expect(api.reconcileTeamInbox).toHaveBeenCalledTimes(1);
    await userEvent.click(screen.getByRole("button", { name: "Continue refreshing shared evidence" }));
    await waitFor(() => expect(api.reconcileTeamInbox).toHaveBeenCalledTimes(2));
    expect(await screen.findByRole("button", { name: "Refresh shared evidence" })).toBeInTheDocument();
  });
});

const entry = (sequence: number, fields: Partial<RecipientInboxPage["entries"][number]["update"]> = {}) => ({
  ...page().entries[0], sequence,
  update: { ...page().entries[0].update, updateId: `update-${sequence}`, title: `Evidence ${sequence}`, ...fields },
});
const progress = (fields: Partial<RecipientInboxPage> = {}): RecipientInboxPage => page({
  revision: 5, queuedThrough: 5, includedThrough: 3, providerAcceptedThrough: 1, acknowledgedThrough: 2,
  pendingCount: 2, entries: [entry(1), entry(2), entry(3), entry(4), entry(5)], ...fields,
});
async function refreshInbox(api: ReturnType<typeof native>) {
  render(<TeamInbox api={api} teamId="team" projectId="project" teamRevision={3} />);
  await userEvent.click(screen.getByRole("button", { name: "Refresh shared evidence" }));
}

describe("inbox receipt ranges and exact evidence", () => {
  it("shows nonzero receipt ranges without treating the backlog as exact undelivered count", async () => {
    const api = native(); api.getTeamInbox.mockResolvedValue(progress());
    await refreshInbox(api);
    await screen.findByText("Evidence 5");
    expect(screen.getByText(/2 queued updates beyond the contiguous included prefix/)).toBeInTheDocument();
    expect(screen.getByText(/Queued through 5 · Included through 3 · Provider accepted through 1 · Acknowledged through 2/)).toBeInTheDocument();
    expect(screen.getByText(/backlog can include later updates already delivered out of order/)).toBeInTheDocument();
    expect(screen.getByText(/does not identify which individual updates remain undelivered/)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /Deliver|Acknowledge|Run|Resume|Approve/ })).not.toBeInTheDocument();
    expect(api.getTeamInbox.mock.calls[0][0]).toEqual({ recipient, after: null, limit: 16 });
  });

  it.each([
    { providerAcceptedThrough: 3, acknowledgedThrough: 0 },
    { providerAcceptedThrough: 0, acknowledgedThrough: 3 },
  ])("keeps provider acceptance and acknowledgment independent: %j", async fields => {
    const api = native(); api.getTeamInbox.mockResolvedValue(progress(fields));
    await refreshInbox(api);
    await screen.findByText("Evidence 3");
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    expect(screen.getByText(new RegExp(`Provider accepted through ${fields.providerAcceptedThrough} · Acknowledged through ${fields.acknowledgedThrough}`))).toBeInTheDocument();
  });

  it("does not infer absent individual receipts from a gap or unsupported acknowledgment", async () => {
    const api = native(); api.getTeamInbox.mockResolvedValue(progress({
      includedThrough: 1, providerAcceptedThrough: 1, acknowledgedThrough: 0, pendingCount: 4,
    }));
    await refreshInbox(api);
    await screen.findByText("Evidence 5");
    expect(screen.getByText(/A gap can leave a later update’s receipt outside the range/)).toBeInTheDocument();
    expect(screen.getByText(/No contiguous explicit acknowledgment is recorded/)).toBeInTheDocument();
    expect(screen.getByText(/Unsupported acknowledgment remains unknown/)).toBeInTheDocument();
    expect(screen.queryByText(/Evidence 5.*(not delivered|not acknowledged)/)).not.toBeInTheDocument();
  });

  it("accepts receipt progress when the routing revision stays unchanged", async () => {
    const api = native(); api.getTeamInbox.mockResolvedValueOnce(progress({
      includedThrough: 1, providerAcceptedThrough: 0, acknowledgedThrough: 0, pendingCount: 4,
    })).mockResolvedValueOnce(progress());
    await refreshInbox(api); await screen.findByText(/Included through 1/);
    await userEvent.click(screen.getByRole("button", { name: "Refresh shared evidence" }));
    await screen.findByText(/Included through 3/);
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    expect(api.getTeamInbox).toHaveBeenCalledTimes(2);
  });

  it("rejects regressing receipt ranges while preserving the last verified page", async () => {
    const api = native(); api.getTeamInbox.mockResolvedValueOnce(progress()).mockResolvedValueOnce(progress({
      revision: 6, includedThrough: 2, providerAcceptedThrough: 1, acknowledgedThrough: 1, pendingCount: 3,
      entries: [entry(1, { title: "Regressed evidence" })],
    }));
    await refreshInbox(api); await screen.findByText("Evidence 5");
    await userEvent.click(screen.getByRole("button", { name: "Refresh shared evidence" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("saved receipt range");
    expect(screen.getByText(/Included through 3/)).toBeInTheDocument();
    expect(screen.queryByText("Regressed evidence")).not.toBeInTheDocument();
  });

  it("labels historical receipts without restoring agents or execution", async () => {
    const api = native(); api.getTeamInbox.mockResolvedValue(progress({ currentAuthority: false }));
    await refreshInbox(api);
    await screen.findByText("Historical assignment evidence");
    expect(screen.getByText(/They do not restore an agent or authorize another turn/)).toBeInTheDocument();
    expect(screen.queryByText("Current assignment evidence")).not.toBeInTheDocument();
    expect(screen.queryByRole("region", { name: "Production context preview" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /Run|Resume|Send|Approve/ })).not.toBeInTheDocument();
  });

  it.each([
    { includedThrough: 6, pendingCount: 0 },
    { providerAcceptedThrough: 4 },
    { acknowledgedThrough: 4 },
    { pendingCount: 1 },
    { includedThrough: -1 },
    { queuedThrough: Number.NaN },
  ])("rejects inconsistent receipt summaries %j", async fields => {
    const api = native(); api.getTeamInbox.mockResolvedValue(progress(fields));
    await refreshInbox(api);
    expect(await screen.findByRole("alert")).toHaveTextContent("selected recipient, plan or saved receipt range");
    expect(screen.queryByText("Evidence 1")).not.toBeInTheDocument();
  });

  it.each([
    { conversationId: "other-conversation" }, { approvedPlanRevision: 99 }, { approvedPlanHash: "other-hash" },
    { teamId: "other-team" }, { projectId: "other-project" }, { simulation: true },
  ])("rejects update scope mismatches %j", async fields => {
    const api = native(); api.getTeamInbox.mockResolvedValue(page({ entries: [entry(1, fields)] }));
    await refreshInbox(api);
    await screen.findByRole("alert");
    expect(screen.queryByText("Evidence 1")).not.toBeInTheDocument();
  });

  it("rejects private worker evidence addressed to a different parent", async () => {
    const api = native(); api.getTeamInbox.mockResolvedValue(page({ entries: [entry(1, {
      sourceDetailScope: "authorAndParent", author: { type: "worker", agentId: "worker-a", assignmentId: "assignment-a",
        generation: 2, parentAgentId: "other-supervisor", parentGeneration: 1 },
    })] }));
    await refreshInbox(api);
    await screen.findByRole("alert");
    expect(screen.queryByText("Evidence 1")).not.toBeInTheDocument();
  });

  it("shows sibling activity from the exact roster without exposing author-only source details", async () => {
    const first: InboxRecipient = { ...recipient, role: "worker", agentId: "worker-a", assignmentId: "assignment-a",
      generation: 2, parentAgentId: "supervisor", parentGeneration: 1 };
    const second: InboxRecipient = { ...first, agentId: "worker-b", assignmentId: "assignment-b", generation: 3 };
    const activity = entry(1, { title: "Recorded worker activity", detail: "author-only transcript fragment",
      sourceDetailScope: "authorAndParent", author: { type: "worker", agentId: first.agentId,
        assignmentId: first.assignmentId!, generation: first.generation, parentAgentId: first.parentAgentId!, parentGeneration: 1 } });
    const api = native();
    api.getTeamInboxRecipients.mockResolvedValue({ teamId: "team", teamRevision: 3, recipients: [recipient, first, second] });
    api.getTeamInbox.mockImplementation(async ({ recipient: selected }: { recipient: InboxRecipient }) =>
      page({ recipient: selected, entries: [{ ...activity, recipient: selected }] }));
    await refreshInbox(api);
    await screen.findByText("author-only transcript fragment");
    await userEvent.selectOptions(screen.getByRole("combobox", { name: "Agent inbox" }), second.agentId);
    await screen.findByText(/Shared worker activity was recorded/);
    expect(screen.getByText("Recorded worker activity")).toBeInTheDocument();
    expect(screen.queryByText("author-only transcript fragment")).not.toBeInTheDocument();
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    await userEvent.selectOptions(screen.getByRole("combobox", { name: "Agent inbox" }), first.agentId);
    await screen.findByText("author-only transcript fragment");
    expect(api.reconcileTeamInbox).toHaveBeenCalledOnce();
  });

  it("rejects malformed worker parent bindings before reading their inbox", async () => {
    const api = native(); api.getTeamInboxRecipients.mockResolvedValue({ teamId: "team", teamRevision: 3,
      recipients: [recipient, { ...recipient, role: "worker", agentId: "worker-a", assignmentId: "assignment-a", parentAgentId: "other-supervisor", parentGeneration: 1 }],
    });
    await refreshInbox(api);
    await screen.findByRole("alert");
    expect(api.getTeamInbox).not.toHaveBeenCalled();
  });

  it("keeps queue order independent from reordered source event sequences", async () => {
    const api = native(); api.getTeamInbox.mockResolvedValue(page({ revision: 2, queuedThrough: 2, pendingCount: 2, entries: [
      entry(1, { source: { ...page().entries[0].update.source, eventSequence: 20 } }),
      entry(2, { source: { ...page().entries[0].update.source, eventSequence: 10 } }),
    ] }));
    await refreshInbox(api);
    await screen.findByText("Evidence 2");
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    expect(screen.getByText(/Queue 1 · Source event 20/)).toBeInTheDocument();
    expect(screen.getByText(/Queue 2 · Source event 10/)).toBeInTheDocument();
  });

  it("rejects oversized, duplicate or unordered pages", async () => {
    const api = native(); api.getTeamInbox.mockResolvedValueOnce(page({ queuedThrough: 17, pendingCount: 17,
      entries: Array.from({ length: 17 }, (_, i) => entry(i + 1)),
    })).mockResolvedValueOnce(page({ queuedThrough: 2, pendingCount: 2, entries: [entry(1), entry(1)] }))
      .mockResolvedValueOnce(page({ queuedThrough: 2, pendingCount: 2, entries: [entry(2), entry(1)] }));
    await refreshInbox(api);
    await screen.findByRole("alert");
    await userEvent.click(screen.getByRole("button", { name: "Refresh shared evidence" }));
    await screen.findByRole("alert");
    await userEvent.click(screen.getByRole("button", { name: "Refresh shared evidence" }));
    await screen.findByRole("alert");
    expect(screen.queryByText("Evidence 1")).not.toBeInTheDocument();
  });

  it("rejects a nonadvancing cursor without changing the saved receipt range", async () => {
    const api = native(); api.getTeamInbox.mockResolvedValueOnce(page({ queuedThrough: 2, pendingCount: 2, nextCursor: "same-cursor" }))
      .mockResolvedValueOnce(page({ queuedThrough: 2, pendingCount: 2, entries: [entry(2)], nextCursor: "same-cursor" }));
    await refreshInbox(api); await screen.findByText("Approved assignment evidence");
    await userEvent.click(screen.getByRole("button", { name: "Next inbox page" }));
    await screen.findByRole("alert");
    expect(screen.queryByText("Evidence 2")).not.toBeInTheDocument();
    expect(screen.getByText("Approved assignment evidence")).toBeInTheDocument();
    expect(api.reconcileTeamInbox).toHaveBeenCalledOnce();
  });

  it("discards a stale inbox result after changing API even when its identity matches", async () => {
    const api = native(); const response = deferred<RecipientInboxPage>(); api.getTeamInbox.mockReturnValueOnce(response.promise);
    const view = render(<TeamInbox api={api} teamId="team" projectId="project" teamRevision={3} />);
    await userEvent.click(screen.getByRole("button", { name: "Refresh shared evidence" }));
    await waitFor(() => expect(api.getTeamInbox).toHaveBeenCalledOnce());
    const nextApi = native(); view.rerender(<TeamInbox api={nextApi} teamId="team" projectId="project" teamRevision={3} />);
    await act(async () => response.resolve(progress()));
    expect(screen.queryByText("Evidence 5")).not.toBeInTheDocument();
    expect(nextApi.getTeamInbox).not.toHaveBeenCalled();
    expect(screen.getByRole("button", { name: "Refresh shared evidence" })).toBeEnabled();
  });

  it("ignores late receipt changes after a plan revision or unmount", async () => {
    const api = native(); const response = deferred<RecipientInboxPage>(); api.getTeamInbox.mockReturnValueOnce(response.promise);
    const view = render(<TeamInbox api={api} teamId="team" projectId="project" teamRevision={3} />);
    await userEvent.click(screen.getByRole("button", { name: "Refresh shared evidence" }));
    await waitFor(() => expect(api.getTeamInbox).toHaveBeenCalledOnce());
    view.rerender(<TeamInbox api={api} teamId="team" projectId="project" teamRevision={4} />);
    await act(async () => response.resolve(progress()));
    expect(screen.queryByText("Evidence 5")).not.toBeInTheDocument();
    expect(api.getTeamInbox).toHaveBeenCalledOnce();
    view.unmount();
  });

  it.each(["private-path-secret", "__proto__", "constructor"])("never renders raw or inherited source issue details (%s)", async (code) => {
    const api = native(); api.reconcileTeamInbox.mockResolvedValue({ ...ingestion,
      lastIssue: { eventId: "source", eventSequence: 7, code },
    });
    await refreshInbox(api);
    await screen.findByText("Approved assignment evidence");
    expect(screen.getByText(/Its evidence could not be verified/)).toBeInTheDocument();
    expect(screen.queryByText(new RegExp(code))).not.toBeInTheDocument();
  });
});

describe("required dependency inbox evidence", () => {
  it("accepts the user-recorded dependency scope and keeps refresh separate", async () => {
    const api = native(), value = page();
    value.entries[0].update = { ...value.entries[0].update, sourceDetailScope: "requiredDependency",
      title: "Required dependency invalidated", detail: '{"kind":"requiredInputInvalidated","refreshCompleted":false}',
      source: { ...value.entries[0].update.source, eventKind: "artifactDependencyChanged", projectionKey: "artifact.dependency.v1.edge", commandId: "artifact-dependency-command:change" } };
    api.getTeamInbox.mockResolvedValue(value);
    render(<TeamInbox api={api} teamId="team" projectId="project" teamRevision={3} />);
    await userEvent.click(screen.getByRole("button", { name: "Refresh shared evidence" }));
    expect(await screen.findByText("Required dependency invalidated")).toBeInTheDocument();
    expect(screen.getByText(/Refreshing an existing workspace to the selected version is not yet available/)).toBeInTheDocument();
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /Resume|Apply dependency/ })).not.toBeInTheDocument();
  });
  it.each(["worker", "wrongEvent"])("rejects dependency scope with %s provenance", async mismatch => {
    const api = native(), value = page();
    value.entries[0].update = { ...value.entries[0].update, sourceDetailScope: "requiredDependency", title: "Unverified required dependency",
      source: { ...value.entries[0].update.source, eventKind: mismatch === "wrongEvent" ? "teamPlanChanged" : "artifactDependencyChanged" },
      author: mismatch === "worker" ? { type: "worker", agentId: "worker", assignmentId: "assignment", generation: 1, parentAgentId: "supervisor", parentGeneration: 1 } : { type: "user" } };
    api.getTeamInbox.mockResolvedValue(value);
    render(<TeamInbox api={api} teamId="team" projectId="project" teamRevision={3} />);
    await userEvent.click(screen.getByRole("button", { name: "Refresh shared evidence" }));
    await screen.findByRole("alert");
    expect(screen.queryByText("Unverified required dependency")).not.toBeInTheDocument();
  });
});

describe("actual check observation inbox display", () => {
  it.each([0, 1, 2, 3])("shows outcome %i as a short unvalidated summary with expandable metadata", async index => {
    const wire = JSON.parse(readFileSync(resolve(process.cwd(), "src/__fixtures__/supervisor-check-observations.json"), "utf8"));
    const c = wire.cases[index]; const observed = c.entry as RecipientInboxPage["entries"][number];
    const api = native();
    api.getTeamInboxRecipients.mockResolvedValue({ teamId: observed.recipient.teamId, teamRevision: c.selectionRequest.expectedTeamRevision, recipients: [observed.recipient] });
    api.reconcileTeamInbox.mockResolvedValue(c.discovery.checkpoints[0]);
    api.getTeamInbox.mockResolvedValue(page({ recipient: observed.recipient, entries: [observed], revision: observed.sequence, queuedThrough: observed.sequence, pendingCount: observed.sequence }));
    render(<TeamInbox api={api} teamId={observed.recipient.teamId} projectId={observed.recipient.projectId} teamRevision={c.selectionRequest.expectedTeamRevision} />);
    await userEvent.click(screen.getByRole("button", { name: "Refresh shared evidence" }));
    expect(await screen.findByText(/One command outcome recorded from 2 selected checks/)).toHaveTextContent("Candidate remains unvalidated");
    expect(screen.getByText(/Synthetic runtime fixture; no native qualification/)).toBeInTheDocument();
    const metadata = screen.getByText("Check observation metadata").closest("details")!;
    expect(metadata).not.toHaveAttribute("open");
    expect(metadata).toHaveTextContent(observed.update.source.commandId);
    await userEvent.click(screen.getByText("Check observation metadata")); expect(metadata).toHaveAttribute("open");
    expect(screen.queryByRole("button", { name: /Apply|Run checks|Approve/ })).not.toBeInTheDocument();
  });
});
