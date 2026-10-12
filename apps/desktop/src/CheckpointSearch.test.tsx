import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import type { CheckpointSearchApi, CheckpointSearchHit, CheckpointSearchObservation, CheckpointSearchRequest } from "@codeswitchos/shared";
import type { CheckpointEvidenceObservation } from "./continuation-checkpoint-evidence";
import { CheckpointSearch } from "./CheckpointSearch";
import { validateCheckpointSearch, validateSearchedCheckpoint } from "./checkpoint-search-validation";
const project = "10000000-0000-4000-8000-000000000001", conversation = "20000000-0000-4000-8000-000000000002", command = "30000000-0000-4000-8000-000000000003";
const snapshot = { revision: 1, project: { id: project } };
const request: CheckpointSearchRequest = { projectId: project, query: "saved", provider: null, conversationId: null, cursor: null, limit: 8 };
const hit = (): CheckpointSearchHit => ({ title: "Saved checkpoint title", provider: "codex", reference: { projectId: project, conversationId: conversation, checkpointCommandId: command, expectedDigest: "a".repeat(64),
  headerSource: { epoch: project, revision: "3", lifecycleRevision: "1", canonicalBodySha256: "b".repeat(64), canonicalBodyBytes: "200" }, handoffSource: null } });
const result = (): CheckpointSearchObservation => ({ state: "available", page: { projectId: project, matches: [hit()], inspectedConversations: 2, unavailableConversations: 1, nextCursor: null, titleOnly: true, discoveryComplete: false, executionAvailable: false } });
const exact = (): CheckpointEvidenceObservation => ({ state: "available", evidence: { schema: "codeswitchos.continuation-checkpoint.evidence.v1", projectId: project, conversationId: conversation, checkpointCommandId: command,
  checkpointSchemaVersion: 1, handoffId: null, sourceConversationId: command, sourceProvider: "claude", targetProvider: "codex", content: "Exact historical checkpoint text", contentSha256: "a".repeat(64), recordedOmittedTurns: 1, recordedOmissions: [], recordedDenials: { commands: true, fileWrites: true },
  headerSource: hit().reference.headerSource, handoffSource: null, interpretation: "historicalDtoWithLegacyDefaults", rawProviderEvidenceAvailable: false, executionAvailable: false, omissions: ["This is saved context, not original provider wire."] } });
function api() { return { transport: "native", searchCheckpointEvidence: vi.fn<CheckpointSearchApi["searchCheckpointEvidence"]>().mockResolvedValue(result()), readSearchedCheckpointEvidence: vi.fn<CheckpointSearchApi["readSearchedCheckpointEvidence"]>().mockResolvedValue(exact()) }; }
function find() { fireEvent.change(screen.getByRole("textbox", { name: "Checkpoint conversation title" }), { target: { value: "saved" } }); fireEvent.click(screen.getByRole("button", { name: "Search checkpoint titles" })); }
describe("checkpoint title discovery", () => {
  it("offers only the exact inspected checkpoint and drops selection after scope changes", async () => {
    const source = api(), onSelect = vi.fn(); const ui = render(<CheckpointSearch api={source} snapshot={snapshot} onSelect={onSelect} />);
    expect(screen.queryByRole("button", { name: "Use this checkpoint evidence" })).not.toBeInTheDocument();
    find(); fireEvent.click(await screen.findByRole("button", { name: "Read exact checkpoint" }));
    fireEvent.click(await screen.findByRole("button", { name: "Use this checkpoint evidence" }));
    expect(onSelect).toHaveBeenCalledExactlyOnceWith(hit().reference);
    expect(source.readSearchedCheckpointEvidence).toHaveBeenCalledTimes(1);
    ui.rerender(<CheckpointSearch api={source} snapshot={{ revision: 2, project: { id: conversation } }} onSelect={onSelect} />);
    expect(screen.queryByRole("button", { name: "Use this checkpoint evidence" })).not.toBeInTheDocument();
    expect(onSelect).toHaveBeenCalledTimes(1);
  });

  it("uses actual search then exact reference read, with no fabricated event or positive action", async () => {
    const source = api(); render(<CheckpointSearch api={source} snapshot={snapshot} />); expect(source.searchCheckpointEvidence).not.toHaveBeenCalled(); find();
    fireEvent.click(await screen.findByRole("button", { name: "Read exact checkpoint" }));
    expect(await screen.findByText("Exact historical checkpoint text")).toBeInTheDocument();
    expect(source.searchCheckpointEvidence).toHaveBeenCalledExactlyOnceWith(request);
    expect(source.readSearchedCheckpointEvidence).toHaveBeenCalledExactlyOnceWith({ reference: hit().reference });
    expect(screen.getByText(/body text is not searched/)).toBeInTheDocument(); expect(screen.getByText(/Discovery may be incomplete/)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /^(Save|Resume|Send)\b/ })).not.toBeInTheDocument();
  });
  it("replaces one bounded page and keeps unavailable candidates visible", async () => {
    const source = api(), first = result(); if (first.state !== "available") throw Error(); first.page.nextCursor = "sealed-next";
    source.searchCheckpointEvidence.mockResolvedValueOnce(first).mockResolvedValueOnce({ state: "available", page: { ...first.page, matches: [], nextCursor: null, inspectedConversations: 1, unavailableConversations: 1 } });
    render(<CheckpointSearch api={source} snapshot={snapshot} />); find(); fireEvent.click(await screen.findByRole("button", { name: "Next checkpoint candidates" }));
    await waitFor(() => expect(screen.queryByRole("button", { name: "Read exact checkpoint" })).not.toBeInTheDocument());
    expect(source.searchCheckpointEvidence).toHaveBeenLastCalledWith({ ...request, cursor: "sealed-next" });
    expect(await screen.findByText(/1 conversation candidates inspected; 0 checkpoints found; 1 exact sources unavailable/)).toBeInTheDocument();
  });
  it("cannot resurrect an old response after query away and back", async () => {
    const source = api(); let resolve!: (v: unknown) => void; source.searchCheckpointEvidence.mockReturnValueOnce(new Promise(done => { resolve = done; }));
    render(<CheckpointSearch api={source} snapshot={snapshot} />); find();
    fireEvent.change(screen.getByRole("textbox", { name: "Checkpoint conversation title" }), { target: { value: "other" } });
    fireEvent.change(screen.getByRole("textbox", { name: "Checkpoint conversation title" }), { target: { value: "saved" } });
    resolve(result()); await waitFor(() => expect(screen.getByRole("button", { name: "Search checkpoint titles" })).toBeEnabled());
    expect(screen.queryByRole("button", { name: "Read exact checkpoint" })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Search checkpoint titles" })); await screen.findByRole("button", { name: "Read exact checkpoint" });
  });
  it("drops displayed and pending content after reader replacement and lifecycle snapshot changes", async () => {
    const source = api(), replacement = api(); const ui = render(<CheckpointSearch api={source} snapshot={snapshot} />); find();
    fireEvent.click(await screen.findByRole("button", { name: "Read exact checkpoint" })); await screen.findByText("Exact historical checkpoint text");
    let resolve!: (v: unknown) => void; source.readSearchedCheckpointEvidence.mockReturnValueOnce(new Promise(done => { resolve = done; }));
    fireEvent.click(screen.getByRole("button", { name: "Read exact checkpoint" }));
    ui.rerender(<CheckpointSearch api={replacement} snapshot={{ ...snapshot, revision: 2 }} />);
    ui.rerender(<CheckpointSearch api={source} snapshot={snapshot} />); resolve(exact());
    await waitFor(() => expect(screen.getByRole("button", { name: "Search checkpoint titles" })).toBeEnabled());
    expect(screen.queryByText("Exact historical checkpoint text")).not.toBeInTheDocument();
    expect(replacement.searchCheckpointEvidence).not.toHaveBeenCalled();
  });
  it("keeps native unavailable distinct from an empty search or visible text", async () => {
    const source = api(); source.searchCheckpointEvidence.mockResolvedValue({ state: "unavailable", reason: "Original migration remains frozen." });
    render(<CheckpointSearch api={source} snapshot={snapshot} />); find(); await waitFor(() => expect(screen.getByRole("status")).toHaveTextContent("Original migration remains frozen.")); expect(source.readSearchedCheckpointEvidence).not.toHaveBeenCalled();
  });
  it.each(["project", "provider", "title", "capacity", "complete", "source", "duplicate", "cursor"])("refuses %s result mismatch", (kind) => {
    const value = result(); if (value.state !== "available") throw Error(); const p = value.page;
    if (kind === "project") p.projectId = conversation; if (kind === "provider") p.matches[0].provider = "claude";
    if (kind === "title") p.matches[0].title = "Different title"; if (kind === "capacity") p.inspectedConversations = 9;
    if (kind === "complete") Object.assign(p, { discoveryComplete: true }); if (kind === "source") p.matches[0].reference.headerSource.revision = "0";
    if (kind === "duplicate") { p.matches.push(hit()); p.inspectedConversations = 3; }
    if (kind === "cursor") p.nextCursor = "prior";
    expect(() => validateCheckpointSearch(value, { ...request, provider: "codex", cursor: kind === "cursor" ? "prior" : null })).toThrow();
  });
  it.each(["revision", "body", "lifecycle", "provider"])("refuses changed exact %s after search", kind => {
    const value = exact(); if (value.state !== "available") throw Error();
    if (kind === "revision") value.evidence.headerSource.revision = "4";
    if (kind === "body") value.evidence.headerSource.canonicalBodySha256 = "c".repeat(64);
    if (kind === "lifecycle") value.evidence.headerSource.lifecycleRevision = "2";
    if (kind === "provider") value.evidence.targetProvider = "claude";
    expect(() => validateSearchedCheckpoint(value, hit())).toThrow();
  });
});
