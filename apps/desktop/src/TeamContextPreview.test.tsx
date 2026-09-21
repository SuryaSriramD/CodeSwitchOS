import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import type { InboxRecipient, RecipientInboxEntry, TeamContextPreview as Preview, TeamContextPreviewRequest, TeamEvidenceRead } from "@codeswitchos/shared";
import { createDemoApi } from "./demo";
import { TeamContextPreview, checkObservationSummary } from "./TeamContextPreview";

const recipient: InboxRecipient = { projectId: "project", conversationId: "conversation", teamId: "team", approvedPlanRevision: 2, approvedPlanHash: "plan-hash", role: "supervisor", agentId: "supervisor", generation: 1, assignmentId: null, parentAgentId: null, parentGeneration: null };
const worker: InboxRecipient = { ...recipient, role: "worker", agentId: "worker-a", generation: 4, assignmentId: "assignment-a", parentAgentId: "supervisor", parentGeneration: 1 };
const NOTICE = "Peer transcript omitted; this is a core-normalized activity observation. Scoped retrieval through the owning parent is required for source details.";
const eventId = (sequence: number) => `11111111-1111-4111-8111-${String(sequence).padStart(12, "0")}`;
const entry = (sequence = 1, selected = recipient): RecipientInboxEntry => ({ sequence, recipient: selected, update: {
  updateId: `update-${sequence}`, projectId: "project", conversationId: "conversation", teamId: "team", approvedPlanRevision: 2, approvedPlanHash: "plan-hash",
  author: { type: "user" }, source: { projectionKey: "plan", commandId: `approval-${sequence}`, revision: 2, eventId: eventId(sequence), eventSequence: sequence + 4, eventKind: "teamPlanChanged", recordedAt: "2026-09-16T10:00:00Z", eventDigest: `event-hash-${sequence}`, projectionDigest: "projection-hash" },
  sourceDetailScope: "userApprovedPlan", evidenceKind: "observed", title: `Approved assignment ${sequence}`, detail: `Recorded assignment detail ${sequence}.`, detailTruncated: false, simulation: false, instruction: false,
} });
const request = (selected = recipient): TeamContextPreviewRequest => ({ recipient: selected, expectedTeamRevision: 3, after: null, limit: 16, maxBytes: 32768, excludedEventIds: [] });
function preview(req = request(), entries = [entry(1, req.recipient)]): Preview {
  const selected = req.recipient;
  const binding = { phase: { type: "approvedExecution" as const }, projectId: selected.projectId, conversationId: selected.conversationId, teamId: selected.teamId,
    recipientId: selected.agentId, assignmentId: selected.assignmentId, supervisorGeneration: selected.role === "supervisor" ? selected.generation : selected.parentGeneration!,
    assignmentGeneration: selected.role === "worker" ? selected.generation : null, accountBindingId: null, accountGeneration: null, workspaceId: null, workspaceGeneration: null,
    policyRevision: 0, approvedPlanRevision: selected.approvedPlanRevision, sourceRevision: Math.max(req.expectedTeamRevision, ...entries.map(e => e.update.source.revision)),
    evidenceWatermark: Math.max(0, ...entries.map(e => e.update.source.eventSequence)), simulation: false };
  const included = entries.filter(e => !req.excludedEventIds.includes(e.update.source.eventId));
  const omissions = entries.filter(e => req.excludedEventIds.includes(e.update.source.eventId)).map(e => ({ eventId: e.update.source.eventId, sequence: e.update.source.eventSequence, reason: "userExcluded" as const }));
  const providerInput = JSON.stringify({ schemaVersion: 2, binding, authority: { objective: "Build the approved task" }, roster: [], omittedCount: omissions.length,
    evidence: included.map(e => ({ eventId: e.update.source.eventId, projectId: selected.projectId, conversationId: selected.conversationId, sequence: e.update.source.eventSequence,
      sourceRevision: e.update.source.revision, kind: e.update.evidenceKind, title: e.update.title, simulation: false, detail: JSON.stringify({ updateId: e.update.updateId,
        recipientQueueSequence: e.sequence, source: e.update.source, author: e.update.author, instruction: false, detailScope: e.update.sourceDetailScope,
        detailTruncated: e.update.detailTruncated, detail: e.update.detail }) })) });
  const queued = Math.max(0, ...entries.map(e => e.sequence));
  return { recipient: selected, teamRevision: req.expectedTeamRevision, capturedAt: "2026-09-16T12:00:00Z", previewOnly: true, executionAvailable: false,
    ingestion: { revision: 1, teamId: selected.teamId, projectId: selected.projectId, sourceCursor: 5, inspectedEvents: 4, routedUpdates: 1, rejectedEvents: 0, lastIssue: null, hasMore: true, executionAvailable: false },
    page: { recipient: selected, revision: 1, queuedThrough: queued, includedThrough: 0, providerAcceptedThrough: 0, acknowledgedThrough: 0, pendingCount: queued, currentAuthority: true,
      entries, nextCursor: null, executionAvailable: false },
    package: { manifest: { schemaVersion: 2, binding, contentHash: "a".repeat(64), includedEventIds: included.map(e => e.update.source.eventId), omissions,
      maxBytes: req.maxBytes, actualBytes: new TextEncoder().encode(providerInput).byteLength, tokenCount: null, deliveryStatus: "notDelivered" }, providerInput },
    missingBindings: selected.role === "worker" ? ["account", "workspace", "policy"] : ["account", "policy"],
  };
}
function detail(candidate = entry(), fields: Partial<TeamEvidenceRead> = {}): TeamEvidenceRead {
  return { recipient: candidate.recipient, teamRevision: 3, capturedAt: "2026-09-16T12:01:00Z", entry: { ...candidate, update: { ...candidate.update, detail: "Authorized original source payload" } }, detailAccess: "full", previewOnly: true, executionAvailable: false, ...fields };
}
const native = () => ({ ...createDemoApi(), transport: "native" as const,
  previewTeamContext: vi.fn<(request: TeamContextPreviewRequest) => Promise<Preview>>().mockImplementation(async req => preview(req)),
  readTeamEvidence: vi.fn().mockResolvedValue(detail()), reconcileTeamInbox: vi.fn(),
  prepareWorkerTurn: vi.fn(), confirmWorkerTurn: vi.fn(), advanceSimulation: vi.fn(),
});
const compile = async () => { await userEvent.click(screen.getByRole("button", { name: "Compile shared context preview" })); };
function deferred<T>() { let resolve!: (value: T) => void; const promise = new Promise<T>(r => { resolve = r; }); return { promise, resolve }; }

describe("production context preview", () => {
  it("only compiles after an explicit click and labels freshness, omissions, and missing authority", async () => {
    const api = native(); render(<TeamContextPreview api={api} selected={recipient} teamRevision={3} />);
    expect(api.previewTeamContext).not.toHaveBeenCalled(); expect(api.readTeamEvidence).not.toHaveBeenCalled();
    await compile();
    expect(await screen.findByRole("textbox", { name: "Production preview content" })).toHaveValue(preview().package.providerInput);
    expect(api.previewTeamContext).toHaveBeenCalledExactlyOnceWith(request());
    expect(screen.getByText(/Missing execution bindings: account, policy/)).toBeInTheDocument();
    expect(screen.getByText(/More committed source events await inbox refresh/)).toBeInTheDocument();
    expect(screen.getByText(/immutable input/)).toBeInTheDocument();
    expect(screen.getByText(/Team revision 3 · Source cursor 5 · Queue through 1/)).toBeInTheDocument();
    expect(api.reconcileTeamInbox).not.toHaveBeenCalled(); expect(api.prepareWorkerTurn).not.toHaveBeenCalled();
    expect(api.confirmWorkerTurn).not.toHaveBeenCalled(); expect(api.advanceSimulation).not.toHaveBeenCalled();
    expect(screen.queryByRole("button", { name: /Send|Run|Approve|Instruct/ })).not.toBeInTheDocument();
  });
  it("disables inspection in browser demo mode", () => {
    const api = native(); render(<TeamContextPreview api={{ ...api, transport: "browser-preview" }} selected={recipient} teamRevision={3} />);
    expect(screen.getByRole("button", { name: "Compile shared context preview" })).toBeDisabled();
    expect(api.previewTeamContext).not.toHaveBeenCalled();
  });
  it("invalidates the displayed package on exclusion or budget changes and recompiles exact options", async () => {
    const api = native(); render(<TeamContextPreview api={api} selected={recipient} teamRevision={3} />); await compile();
    await screen.findByRole("textbox", { name: "Production preview content" });
    await userEvent.click(screen.getByRole("checkbox", { name: "Include source event 5" }));
    expect(screen.queryByRole("textbox", { name: "Production preview content" })).not.toBeInTheDocument();
    expect(screen.getByRole("status")).toHaveTextContent("Preview settings changed");
    expect(api.previewTeamContext).toHaveBeenCalledTimes(1);
    await userEvent.selectOptions(screen.getByRole("combobox", { name: "Production context byte limit" }), "8192");
    await compile();
    expect(await screen.findByText("Source event 5: excluded by you")).toBeInTheDocument();
    expect(api.previewTeamContext).toHaveBeenLastCalledWith({ ...request(), maxBytes: 8192, excludedEventIds: [eventId(1)] });
    expect((screen.getByRole("textbox", { name: "Production preview content" }) as HTMLTextAreaElement).value).not.toContain("Recorded assignment detail");
  });
  it("paginates explicitly with exact cursor and clears exclusions for the next page", async () => {
    const api = native(); api.previewTeamContext.mockImplementation(async req => {
      const value = preview(req, [entry(req.after ? 2 : 1)]); value.page.nextCursor = req.after ? null : "cursor-1"; return value;
    });
    render(<TeamContextPreview api={api} selected={recipient} teamRevision={3} />); await compile(); await screen.findByText("Approved assignment 1");
    await userEvent.click(screen.getByRole("checkbox", { name: "Include source event 5" }));
    await userEvent.click(screen.getByRole("button", { name: "Preview next evidence page" }));
    expect(await screen.findByText("Approved assignment 2")).toBeInTheDocument();
    expect(screen.queryByText("Approved assignment 1")).not.toBeInTheDocument();
    expect(api.previewTeamContext).toHaveBeenLastCalledWith({ ...request(), after: "cursor-1" });
    expect(screen.getByRole("button", { name: "Preview next evidence page" })).toBeDisabled();
    await userEvent.click(screen.getByRole("button", { name: "Preview first evidence page" }));
    expect(await screen.findByText("Approved assignment 1")).toBeInTheDocument();
    expect(api.previewTeamContext).toHaveBeenLastCalledWith(request()); expect(api.reconcileTeamInbox).not.toHaveBeenCalled();
  });
  it("rejects a nonadvancing page and preserves no foreign page content", async () => {
    const api = native(); api.previewTeamContext.mockImplementation(async req => { const value = preview(req); value.page.nextCursor = "same-cursor"; return value; });
    render(<TeamContextPreview api={api} selected={recipient} teamRevision={3} />); await compile();
    await screen.findByText("Approved assignment 1"); await userEvent.click(screen.getByRole("button", { name: "Preview next evidence page" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("could not be verified");
    expect(screen.queryByRole("textbox")).not.toBeInTheDocument();
  });
  it.each([
    ["recipient parent", (value: Preview) => { value.recipient = { ...recipient, parentGeneration: 999 }; }],
    ["plan hash", (value: Preview) => { value.page.recipient = { ...recipient, approvedPlanHash: "changed" }; }],
    ["team revision", (value: Preview) => { value.teamRevision = 4; }],
    ["historical page", (value: Preview) => { value.page.currentAuthority = false; }],
    ["manifest generation", (value: Preview) => { value.package.manifest.binding.supervisorGeneration = 4; }],
    ["claimed execution authority", (value: Preview) => { value.package.manifest.binding.accountBindingId = "account"; }],
    ["source digest", (value: Preview) => { value.page.entries[0].update.source.eventDigest = "forged"; }],
    ["duplicate source", (value: Preview) => { value.page.entries.push(value.page.entries[0]); }],
    ["unlisted content", (value: Preview) => { value.package.manifest.includedEventIds = []; }],
    ["oversized content", (value: Preview) => { value.package.providerInput += "x".repeat(40000); }],
    ["wrong byte limit", (value: Preview) => { value.package.manifest.maxBytes = 8192; }],
    ["wrong omission reason", (value: Preview) => { value.package.manifest.includedEventIds = []; value.package.manifest.omissions = [{ eventId: eventId(1), sequence: 5, reason: "userExcluded" }]; }],
  ] as const)("rejects %s before rendering evidence", async (_name, mutate) => {
    const api = native(), value = preview(); mutate(value); api.previewTeamContext.mockResolvedValue(value);
    render(<TeamContextPreview api={api} selected={recipient} teamRevision={3} />); await compile();
    expect(await screen.findByRole("alert")).toHaveTextContent("could not be verified");
    expect(screen.queryByText("Recorded assignment detail 1.")).not.toBeInTheDocument(); expect(screen.queryByRole("textbox")).not.toBeInTheDocument();
  });
  it("does not render arbitrary provider error strings", async () => {
    const api = native(); api.previewTeamContext.mockRejectedValue(new Error("SECRET PATH AND CREDENTIALS"));
    render(<TeamContextPreview api={api} selected={recipient} teamRevision={3} />); await compile();
    expect(await screen.findByRole("alert")).not.toHaveTextContent("SECRET");
  });
  it.each(["recipient", "revision", "api"] as const)("discards late preview responses after %s changes", async kind => {
    const api = native(), delayed = deferred<Preview>(); api.previewTeamContext.mockReturnValue(delayed.promise);
    const view = render(<TeamContextPreview api={api} selected={recipient} teamRevision={3} />); await compile();
    const replacement = kind === "api" ? native() : api;
    view.rerender(<TeamContextPreview api={replacement} selected={kind === "recipient" ? worker : recipient} teamRevision={kind === "revision" ? 4 : 3} />);
    await act(async () => delayed.resolve(preview()));
    expect(screen.queryByRole("textbox")).not.toBeInTheDocument(); expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Compile shared context preview" })).toBeEnabled();
  });
  it("prevents duplicate in-flight requests", async () => {
    const api = native(), delayed = deferred<Preview>(); api.previewTeamContext.mockReturnValue(delayed.promise);
    render(<TeamContextPreview api={api} selected={recipient} teamRevision={3} />);
    await userEvent.dblClick(screen.getByRole("button", { name: "Compile shared context preview" }));
    expect(api.previewTeamContext).toHaveBeenCalledTimes(1); await act(async () => delayed.resolve(preview()));
  });
});

describe("scoped production evidence retrieval", () => {
  it("explicitly retrieves exact source identity and labels bounded original detail", async () => {
    const api = native(); api.readTeamEvidence.mockResolvedValue(detail(entry(), { entry: { ...entry(), update: { ...entry().update, detail: "Authorized truncated detail", detailTruncated: true } } }));
    render(<TeamContextPreview api={api} selected={recipient} teamRevision={3} />); await compile(); await screen.findByText("Approved assignment 1");
    expect(api.readTeamEvidence).not.toHaveBeenCalled(); await userEvent.click(screen.getByRole("button", { name: "Inspect source event 5" }));
    const panel = await screen.findByRole("region", { name: "Retrieved source detail" });
    expect(within(panel).getByText("Authorized source detail")).toBeInTheDocument(); expect(panel).toHaveTextContent("Detail truncated");
    expect(panel).toHaveTextContent("Authorized truncated detail");
    expect(api.readTeamEvidence).toHaveBeenCalledExactlyOnceWith({ recipient, expectedTeamRevision: 3, sequence: 1, updateId: "update-1" });
    expect(api.reconcileTeamInbox).not.toHaveBeenCalled(); expect(api.prepareWorkerTurn).not.toHaveBeenCalled();
  });
  it.each(["source", "generation", "update", "scope", "size"] as const)("rejects mismatching %s detail without rendering its text", async kind => {
    const api = native(), value = detail();
    if (kind === "source") value.entry.update.source = { ...value.entry.update.source, eventDigest: "different" };
    if (kind === "generation") value.entry.recipient = { ...recipient, generation: 99 };
    if (kind === "update") value.entry.update.updateId = "other-update";
    if (kind === "scope") value.detailAccess = "normalized";
    if (kind === "size") value.entry.update.detail = "x".repeat(8193);
    api.readTeamEvidence.mockResolvedValue(value);
    render(<TeamContextPreview api={api} selected={recipient} teamRevision={3} />); await compile(); await screen.findByText("Approved assignment 1");
    await userEvent.click(screen.getByRole("button", { name: "Inspect source event 5" })); await screen.findByRole("alert");
    expect(screen.queryByRole("region", { name: "Retrieved source detail" })).not.toBeInTheDocument();
    expect(screen.queryByText("Authorized original source payload")).not.toBeInTheDocument();
  });
  it("shows a sibling's normalized activity while rejecting raw sibling detail even when called full", async () => {
    const api = native(), candidate = entry(1, worker);
    candidate.update = { ...candidate.update, author: { type: "worker", agentId: "worker-b", assignmentId: "assignment-b", generation: 5, parentAgentId: "supervisor", parentGeneration: 1 }, sourceDetailScope: "authorAndParent", detail: NOTICE };
    api.previewTeamContext.mockImplementation(async req => preview(req, [candidate]));
    api.readTeamEvidence.mockResolvedValueOnce(detail(candidate, { entry: candidate, detailAccess: "normalized" })).mockResolvedValueOnce(detail(candidate));
    render(<TeamContextPreview api={api} selected={worker} teamRevision={3} />); await compile(); await screen.findByText("Approved assignment 1");
    expect((screen.getByRole("textbox") as HTMLTextAreaElement).value).toContain(NOTICE);
    await userEvent.click(screen.getByRole("button", { name: "Inspect source event 5" }));
    expect(await screen.findByText("Shared activity only")).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Inspect source event 5" })); await screen.findByRole("alert");
    expect(screen.queryByRole("region", { name: "Retrieved source detail" })).not.toBeInTheDocument();
    expect(screen.queryByText("Authorized original source payload")).not.toBeInTheDocument();
  });
  it.each(["page", "package"] as const)("rejects raw sibling text accidentally included in the %s", async location => {
    const api = native(), candidate = entry(1, worker);
    candidate.update = { ...candidate.update, author: { type: "worker", agentId: "worker-b", assignmentId: "assignment-b", generation: 5, parentAgentId: "supervisor", parentGeneration: 1 }, sourceDetailScope: "authorAndParent", detail: NOTICE };
    const value = preview(request(worker), [candidate]);
    if (location === "page") candidate.update.detail = "Private sibling content";
    else { value.package.providerInput = value.package.providerInput.replace(NOTICE, "Private sibling content"); value.package.manifest.actualBytes = new TextEncoder().encode(value.package.providerInput).byteLength; }
    api.previewTeamContext.mockResolvedValue(value);
    render(<TeamContextPreview api={api} selected={worker} teamRevision={3} />); await compile(); await screen.findByRole("alert");
    expect(screen.queryByRole("textbox")).not.toBeInTheDocument(); expect(screen.queryByText("Private sibling content")).not.toBeInTheDocument();
  });
  it("discards a late detail response after the selected recipient changes", async () => {
    const api = native(), delayed = deferred<TeamEvidenceRead>(); api.readTeamEvidence.mockReturnValue(delayed.promise);
    const view = render(<TeamContextPreview api={api} selected={recipient} teamRevision={3} />); await compile(); await screen.findByText("Approved assignment 1");
    await userEvent.click(screen.getByRole("button", { name: "Inspect source event 5" })); view.rerender(<TeamContextPreview api={api} selected={worker} teamRevision={3} />);
    await act(async () => delayed.resolve(detail()));
    expect(screen.queryByRole("region", { name: "Retrieved source detail" })).not.toBeInTheDocument();
    await waitFor(() => expect(screen.getByRole("button", { name: "Compile shared context preview" })).toBeEnabled());
  });
});

describe("required dependency context evidence", () => {
  it.each([recipient, worker])("retrieves unchanged source digests for the routed $role", async selected => {
    const api = native(), candidate = entry(1, selected);
    candidate.update = { ...candidate.update, sourceDetailScope: "requiredDependency", title: "Required dependency invalidated",
      detail: '{"kind":"requiredInputInvalidated","refreshCompleted":false}',
      source: { ...candidate.update.source, eventKind: "artifactDependencyChanged", projectionKey: "artifact.dependency.v1.edge", commandId: "artifact-dependency-command:change" } };
    api.previewTeamContext.mockImplementation(async req => preview(req, [candidate]));
    api.readTeamEvidence.mockResolvedValue(detail(candidate));
    render(<TeamContextPreview api={api} selected={selected} teamRevision={3} />);
    await compile();
    expect(await screen.findByText("Required dependency invalidated")).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Inspect source event 5" }));
    expect(await screen.findByText("Authorized original source payload")).toBeInTheDocument();
    expect(api.readTeamEvidence).toHaveBeenCalledExactlyOnceWith({ recipient: selected, expectedTeamRevision: 3, sequence: 1, updateId: candidate.update.updateId });
    expect(api.prepareWorkerTurn).not.toHaveBeenCalled();
    expect(api.confirmWorkerTurn).not.toHaveBeenCalled();
  });
  it.each(["worker", "wrongEvent", "changedDigest"])("rejects dependency evidence with %s", async mismatch => {
    const api = native(), candidate = entry();
    candidate.update = { ...candidate.update, sourceDetailScope: "requiredDependency", title: "Required dependency invalidated", source: { ...candidate.update.source, eventKind: "artifactDependencyChanged" } };
    if (mismatch === "worker") candidate.update.author = { type: "worker", agentId: "worker-a", assignmentId: "assignment-a", generation: 4, parentAgentId: "supervisor", parentGeneration: 1 };
    if (mismatch === "wrongEvent") candidate.update.source.eventKind = "teamPlanChanged";
    api.previewTeamContext.mockImplementation(async req => preview(req, [candidate]));
    const reply = detail(candidate); reply.entry.update.source = { ...reply.entry.update.source, eventDigest: "different-source" };
    api.readTeamEvidence.mockResolvedValue(reply);
    render(<TeamContextPreview api={api} selected={recipient} teamRevision={3} />);
    await compile();
    if (mismatch === "changedDigest") { await screen.findByText("Required dependency invalidated"); await userEvent.click(screen.getByRole("button", { name: "Inspect source event 5" })); }
    await screen.findByRole("alert");
    expect(screen.queryByText("Authorized original source payload")).not.toBeInTheDocument();
  });
});

describe("authenticated normalized check summary", () => {
  const actual = () => JSON.parse(readFileSync(resolve(process.cwd(), "src/__fixtures__/supervisor-check-observations.json"), "utf8")).cases[0];
  it("uses actual normalized source bytes and keeps metadata out of the primary summary", async () => {
    const c = actual(), observed = c.entry as RecipientInboxEntry;
    const api = native();
    api.previewTeamContext.mockImplementation(async req => preview(req, [observed]));
    api.readTeamEvidence.mockResolvedValue(c.evidenceRead);
    render(<TeamContextPreview api={api} selected={observed.recipient} teamRevision={c.evidenceRead.teamRevision} />);
    await compile();
    await userEvent.click(await screen.findByRole("button", { name: `Inspect source event ${observed.update.source.eventSequence}` }));
    const retrieved = await screen.findByRole("region", { name: "Retrieved source detail" });
    expect(within(retrieved).getByText(/One command outcome recorded from 2 selected checks/)).toBeInTheDocument();
    expect(within(retrieved).getByText("Check observation metadata").closest("details")).not.toHaveAttribute("open");
    expect(api.prepareWorkerTurn).not.toHaveBeenCalled(); expect(api.confirmWorkerTurn).not.toHaveBeenCalled();
    expect(c.evidenceRead.detailAccess).toBe("normalized");
  });
  it.each(["candidateValidated", "descendantQuiescenceVerified", "workspaceReconciled"])("rejects synthetic positive %s substitution in real metadata", flag => {
    const observed = actual().entry as RecipientInboxEntry;
    expect(checkObservationSummary(observed)).not.toBeNull();
    const d = JSON.parse(observed.update.detail); d.result[flag] = true; observed.update.detail = JSON.stringify(d);
    expect(checkObservationSummary(observed)).toBeNull();
  });
  it("rejects foreign authors, recipients, unbounded detail and full-detail substitution", async () => {
    const c = actual(), observed = c.entry as RecipientInboxEntry;
    expect(checkObservationSummary({ ...observed, update: { ...observed.update, author: { type: "user" } } })).toBeNull();
    expect(checkObservationSummary({ ...observed, recipient: { ...observed.recipient, role: "worker" } })).toBeNull();
    expect(checkObservationSummary({ ...observed, update: { ...observed.update, detail: "x".repeat(8193) } })).toBeNull();
    const api = native(); api.previewTeamContext.mockImplementation(async req => preview(req, [observed]));
    api.readTeamEvidence.mockResolvedValue({ ...c.evidenceRead, detailAccess: "full" });
    render(<TeamContextPreview api={api} selected={observed.recipient} teamRevision={c.evidenceRead.teamRevision} />); await compile();
    await userEvent.click(await screen.findByRole("button", { name: `Inspect source event ${observed.update.source.eventSequence}` }));
    expect(await screen.findByRole("alert")).toHaveTextContent("could not be verified");
    expect(screen.queryByRole("region", { name: "Retrieved source detail" })).not.toBeInTheDocument();
  });
});
