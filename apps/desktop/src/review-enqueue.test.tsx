import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import type { LearningApiOwner } from "./learning-owner";
import { ReviewEnqueueMetadata } from "./ReviewEnqueueMetadata";
import { createReviewEnqueueApi, type ReviewEnqueueApi, type ReviewEnqueueItem, type ReviewEnqueueView } from "./review-enqueue-api";
import { ReviewEnqueueOwner, reviewEnqueueOwner } from "./review-enqueue-owner";
import { preparationKey, validatePreparation, validatePreparations } from "./review-enqueue-validation";
const project = { id: "11111111-1111-4111-8111-111111111111", revision: 1, name: "Original" };
const other = { id: "22222222-2222-4222-8222-222222222222", revision: 2, name: "Other" };
const event = "33333333-3333-4333-8333-333333333333", publication = "44444444-4444-4444-8444-444444444444";
const run = "55555555-5555-4555-8555-555555555555", job = "66666666-6666-4666-8666-666666666666";
function pending(): ReviewEnqueueView { return { reference: { projectId: project.id, processRunId: run, commandId: event, projectSequence: 1, revision: 2, eventId: event, requestDigest: "a".repeat(64) }, returned: false, joined: false, noWorkerStarted: false, stopped: false, recoveryRequired: false, receipt: null, error: null, publication: null, acknowledged: false, historyOnly: false, executionAvailable: false }; }
function done(): ReviewEnqueueView { return { ...pending(), returned: true, joined: true, receipt: { original: job, phase: "queued", duplicate: false, omitted: null, executionAvailable: false }, publication }; }
const item = (view = pending()): ReviewEnqueueItem => ({ owner: { kind: "terminal" }, view });
const key = preparationKey(item().owner, event);
function fixture() { return { transport: "native", listReviewPreparations: vi.fn(async () => [item()]), stopReviewPreparation: vi.fn(async () => ({ ...pending(), stopped: true })), acknowledgeReviewPreparation: vi.fn(async () => ({ ...done(), acknowledged: true, historyOnly: true })) } as unknown as LearningApiOwner & ReviewEnqueueApi; }
function deferred<T>() { let resolve!: (v: T) => void, reject!: (e: Error) => void; const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; }); return { promise, resolve, reject }; }
describe("review preparation boundary", () => {
  it("routes only exact metadata reads and negative controls with copied requests", async () => {
    const invoke = vi.fn(async () => null), api = createReviewEnqueueApi(invoke as Parameters<typeof createReviewEnqueueApi>[0]);
    const scope = { kind: "service" as const, sessionId: run };
    await api.listReviewPreparations(project.id); await api.stopReviewPreparation(scope, project.id, event);
    await api.acknowledgeReviewPreparation(scope, project.id, event, publication); scope.sessionId = other.id;
    expect(invoke.mock.calls).toEqual([
      ["ide_review_enqueue_project", { request: { projectId: project.id } }],
      ["ide_review_enqueue_stop", { request: { owner: { kind: "service", sessionId: run }, projectId: project.id, eventId: event } }],
      ["ide_review_enqueue_acknowledge", { request: { owner: { kind: "service", sessionId: run }, projectId: project.id, eventId: event, publication } }],
    ]);
    await expect(createReviewEnqueueApi(null).listReviewPreparations(project.id)).rejects.toThrow(/native desktop/);
  });
  it("accepts only joined results, retained uncertainty and proven spawn omissions", () => {
    for (const view of [pending(), { ...pending(), returned: true }, done(), { ...pending(), joined: true, recoveryRequired: true, error: "Original panicked" }, { ...done(), joined: false, noWorkerStarted: true, receipt: { original: null, phase: null, duplicate: false, omitted: "Spawn unavailable", executionAvailable: false } }]) expect(validatePreparation(view, project.id)).toEqual(view);
  });
  it.each([
    ["foreign project", () => ({ ...done(), reference: { ...done().reference, projectId: other.id } })],
    ["early publication", () => ({ ...done(), joined: false })],
    ["execution authority", () => ({ ...done(), executionAvailable: true })],
    ["changed event", () => ({ ...done(), reference: { ...done().reference, eventId: run } })],
    ["missing source", () => ({ ...done(), reference: { ...done().reference, eventId: null } })],
    ["unsafe sequence", () => ({ ...done(), reference: { ...done().reference, projectSequence: Infinity } })],
    ["unjoined job", () => ({ ...done(), noWorkerStarted: true, joined: false })],
    ["uncertain receipt", () => ({ ...done(), recoveryRequired: true, error: "unknown" })],
    ["history authority", () => ({ ...pending(), historyOnly: true })],
  ])("rejects %s", (_name, invalid) => { expect(() => validatePreparation(invalid(), project.id)).toThrow(); });
  it("rejects oversized, duplicate and invalid owner catalogues", () => {
    for (const value of [[item(), item()], Array(513).fill(item()), [{ ...item(), owner: { kind: "service", sessionId: "invalid" } }], [{ ...item(), owner: { kind: "terminal", sessionId: run } }]]) expect(() => validatePreparations(value, project.id)).toThrow();
  });
  it("retains a missing original and never infers completion or acknowledgment", async () => {
    const api = fixture(), owner = new ReviewEnqueueOwner(api);
    await owner.inspect(project.id); vi.mocked(api.listReviewPreparations).mockResolvedValue([]); await owner.inspect(project.id);
    const row = owner.project(project.id).rows.get(key)!;
    expect(row.missing).toBe(true); expect(row.item.view.joined).toBe(false);
    owner.incorporate(project.id, key, publication); await owner.acknowledge(project.id, key);
    expect(api.acknowledgeReviewPreparation).not.toHaveBeenCalled(); expect(owner.project(project.id).rows.size).toBe(1);
  });
  it("keeps Stop independent of a pending listing and binds its original source", async () => {
    const api = fixture(), owner = new ReviewEnqueueOwner(api), listing = deferred<unknown>();
    await owner.inspect(project.id); vi.mocked(api.listReviewPreparations).mockReturnValueOnce(listing.promise);
    const inspect = owner.inspect(project.id); await owner.stop(project.id, key);
    expect(api.stopReviewPreparation).toHaveBeenCalledWith({ kind: "terminal" }, project.id, event);
    expect(owner.project(project.id).rows.get(key)?.item.view.stopped).toBe(true);
    listing.resolve([item()]); await inspect;
    expect(owner.project(project.id).rows.get(key)?.item.view.stopped).toBe(true);
  });
  it("retains unknown Stop and ACK replies without replacement or invented completion", async () => {
    const api = fixture(), owner = new ReviewEnqueueOwner(api); await owner.inspect(project.id);
    vi.mocked(api.stopReviewPreparation).mockRejectedValue(new Error("lost")); await owner.stop(project.id, key);
    expect(owner.project(project.id).rows.get(key)?.item.view).toEqual(pending());
    vi.mocked(api.listReviewPreparations).mockResolvedValue([item(done())]); await owner.inspect(project.id);
    await owner.acknowledge(project.id, key); expect(api.acknowledgeReviewPreparation).not.toHaveBeenCalled();
    owner.incorporate(project.id, key, publication);
    vi.mocked(api.acknowledgeReviewPreparation).mockRejectedValue(new Error("lost")); await owner.acknowledge(project.id, key);
    expect(owner.project(project.id).rows.get(key)?.item.view.acknowledged).toBe(false);
    expect(api.acknowledgeReviewPreparation).toHaveBeenCalledWith({ kind: "terminal" }, project.id, event, publication);
  });
  it("rejects changed originals/publications and malformed ACK, retaining exact known receipt", async () => {
    const api = fixture(), owner = new ReviewEnqueueOwner(api); vi.mocked(api.listReviewPreparations).mockResolvedValue([item(done())]); await owner.inspect(project.id);
    for (const bad of [{ ...done(), publication: other.id }, { ...done(), reference: { ...done().reference, requestDigest: "b".repeat(64) } }, { ...done(), receipt: { ...done().receipt!, original: other.id } }]) {
      vi.mocked(api.listReviewPreparations).mockResolvedValue([item(bad)]); await owner.inspect(project.id);
      expect(owner.project(project.id).rows.get(key)?.item.view).toEqual(done()); expect(owner.project(project.id).error).toMatch(/unavailable/);
    }
    owner.incorporate(project.id, key, publication); vi.mocked(api.acknowledgeReviewPreparation).mockResolvedValue({ ...done(), publication: other.id, acknowledged: true, historyOnly: true });
    await owner.acknowledge(project.id, key); expect(owner.project(project.id).rows.get(key)?.item.view).toEqual(done());
  });
  it("ignores an older pending listing after exact acknowledged result", async () => {
    const api = fixture(), owner = new ReviewEnqueueOwner(api), listing = deferred<unknown>(); vi.mocked(api.listReviewPreparations).mockResolvedValue([item(done())]); await owner.inspect(project.id);
    owner.incorporate(project.id, key, publication); vi.mocked(api.listReviewPreparations).mockReturnValueOnce(listing.promise); const inspect = owner.inspect(project.id);
    await owner.acknowledge(project.id, key); listing.resolve([item()]); await inspect;
    expect(owner.project(project.id).rows.get(key)?.item.view.acknowledged).toBe(true);
  });
  it("requires rendering the joined result before manual exact ACK", async () => {
    const api = fixture(); vi.mocked(api.listReviewPreparations).mockResolvedValue([item(done())]);
    render(<ReviewEnqueueMetadata api={api} project={project}/>); fireEvent.click(screen.getByRole("button", { name: "Inspect review preparations" }));
    expect(await screen.findByText(`Review job ${job}: queued.`)).toBeInTheDocument();
    const ack = screen.getByRole("button", { name: `Acknowledge preparation result ${event}` }); await waitFor(() => expect(ack).toBeEnabled());
    expect(api.acknowledgeReviewPreparation).not.toHaveBeenCalled(); fireEvent.click(ack);
    await screen.findByText("Acknowledged preparation history."); expect(api.acknowledgeReviewPreparation).toHaveBeenCalledWith({ kind: "terminal" }, project.id, event, publication);
  });
  it("allows exact ACK of a rendered native-proven spawn omission without claiming a join", async () => {
    const api = fixture();
    const omitted: ReviewEnqueueView = { ...pending(), returned: true, noWorkerStarted: true, receipt: { original: null, phase: null, duplicate: false, omitted: "Worker could not start", executionAvailable: false }, publication };
    vi.mocked(api.listReviewPreparations).mockResolvedValue([item(omitted)]);
    vi.mocked(api.acknowledgeReviewPreparation).mockResolvedValue({ ...omitted, acknowledged: true, historyOnly: true });
    render(<ReviewEnqueueMetadata api={api} project={project}/>); fireEvent.click(screen.getByRole("button", { name: "Inspect review preparations" }));
    await screen.findByText("The native worker did not start. This omission does not assert a thread join.");
    const ack = screen.getByRole("button", { name: `Acknowledge preparation result ${event}` }); await waitFor(() => expect(ack).toBeEnabled());
    expect(api.acknowledgeReviewPreparation).not.toHaveBeenCalled(); fireEvent.click(ack); await screen.findByText("Acknowledged preparation history.");
    expect(reviewEnqueueOwner(api).project(project.id).rows.get(key)?.item.view.joined).toBe(false);
    expect(api.acknowledgeReviewPreparation).toHaveBeenCalledWith({ kind: "terminal" }, project.id, event, publication);
  });
  it("retains original pending work through project changes and remount", async () => {
    const api = fixture(), listing = deferred<unknown>(); vi.mocked(api.listReviewPreparations).mockReturnValueOnce(listing.promise);
    const mounted = render(<ReviewEnqueueMetadata api={api} project={project}/>); fireEvent.click(screen.getByRole("button", { name: "Inspect review preparations" }));
    mounted.rerender(<ReviewEnqueueMetadata api={api} project={other}/>); await act(async () => listing.resolve([item()]));
    expect(screen.queryByText(`Original observation: ${event}.`)).not.toBeInTheDocument(); mounted.unmount(); render(<ReviewEnqueueMetadata api={api} project={project}/>);
    expect(screen.getByText(`Original observation: ${event}.`)).toBeInTheDocument(); fireEvent.click(screen.getByRole("button", { name: `Stop preparation ${event}` }));
    await waitFor(() => expect(reviewEnqueueOwner(api).project(project.id).rows.get(key)?.item.view.stopped).toBe(true)); expect(api.listReviewPreparations).toHaveBeenCalledTimes(1);
  });
  it("disables browser preview without creating any metadata or inference call", () => {
    const api = fixture(); api.transport = "browser-preview"; render(<ReviewEnqueueMetadata api={api} project={project}/>);
    expect(screen.getByRole("button", { name: "Inspect review preparations" })).toBeDisabled(); expect(api.listReviewPreparations).not.toHaveBeenCalled(); expect(api.stopReviewPreparation).not.toHaveBeenCalled();
  });
});
