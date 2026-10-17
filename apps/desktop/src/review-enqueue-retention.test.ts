import { describe, expect, it, vi } from "vitest";
import type { LearningApiOwner } from "./learning-owner";
import type { ReviewEnqueueApi, ReviewEnqueueItem, ReviewEnqueueView } from "./review-enqueue-api";
import { ReviewEnqueueOwner } from "./review-enqueue-owner";
import { preparationKey } from "./review-enqueue-validation";
const project = "11111111-1111-4111-8111-111111111111";
const other = "22222222-2222-4222-8222-222222222222";
const uuid = (n: number) => `00000000-0000-4000-8000-${n.toString(16).padStart(12, "0")}`;
const key = (n: number) => preparationKey({ kind: "terminal" }, uuid(n));
function view(n: number): ReviewEnqueueView {
  return { reference: { projectId: project, processRunId: uuid(n + 1000), commandId: uuid(n), eventId: uuid(n), projectSequence: n, revision: 2, requestDigest: "a".repeat(64) }, returned: false, joined: false, noWorkerStarted: false, stopped: false, recoveryRequired: false, receipt: null, error: null, publication: null, acknowledged: false, historyOnly: false, executionAvailable: false };
}
function completed(n: number, acknowledged = true): ReviewEnqueueView {
  return { ...view(n), returned: true, joined: true, receipt: { original: uuid(n + 2000), phase: "queued", duplicate: false, omitted: null, executionAvailable: false }, publication: uuid(n + 3000), acknowledged, historyOnly: acknowledged };
}
const item = (value: ReviewEnqueueView): ReviewEnqueueItem => ({ owner: { kind: "terminal" }, view: value });
function fixture() {
  return { transport: "native", listReviewPreparations: vi.fn(), stopReviewPreparation: vi.fn(), acknowledgeReviewPreparation: vi.fn() } as unknown as LearningApiOwner & ReviewEnqueueApi;
}
function deferred<T>() { let resolve!: (v: T) => void; const promise = new Promise<T>(yes => { resolve = yes; }); return { promise, resolve }; }
describe("bounded review preparation projection", () => {
  it("retains only currently listed incorporated ACKed history across more than 512 lifetime originals", async () => {
    const api = fixture(), owner = new ReviewEnqueueOwner(api);
    for (let n = 1; n <= 600; n++) {
      const current = completed(n);
      vi.mocked(api.listReviewPreparations).mockResolvedValue([item(current)]);
      await owner.inspect(project);
      expect(owner.project(project).rows.size).toBe(1);
      owner.incorporate(project, key(n), current.publication!);
    }
    vi.mocked(api.listReviewPreparations).mockResolvedValue([]); await owner.inspect(project);
    expect(owner.project(project).rows.size).toBe(0);
    expect(api.stopReviewPreparation).not.toHaveBeenCalled(); expect(api.acknowledgeReviewPreparation).not.toHaveBeenCalled();
  });
  it("never evicts absent pending, uncertain, unacknowledged or unincorporated originals", async () => {
    const api = fixture(), owner = new ReviewEnqueueOwner(api);
    const originals = [view(1), { ...view(2), joined: true, recoveryRequired: true, error: "Unknown original" }, completed(3, false), completed(4)];
    vi.mocked(api.listReviewPreparations).mockResolvedValue(originals.map(item)); await owner.inspect(project);
    owner.incorporate(project, key(3), completed(3).publication!);
    vi.mocked(api.listReviewPreparations).mockResolvedValue([]); await owner.inspect(project);
    expect(owner.project(project).rows.size).toBe(4);
    for (const original of originals) {
      const row = owner.project(project).rows.get(preparationKey({ kind: "terminal" }, original.reference.eventId))!;
      expect(row.item.view).toEqual(original); expect(row.missing).toBe(true);
    }
  });
  it("retains an exact ACK in flight even after native history was observed and later omitted", async () => {
    const api = fixture(), owner = new ReviewEnqueueOwner(api), ack = deferred<unknown>();
    vi.mocked(api.listReviewPreparations).mockResolvedValue([item(completed(1, false))]); await owner.inspect(project);
    owner.incorporate(project, key(1), completed(1).publication!);
    vi.mocked(api.acknowledgeReviewPreparation).mockReturnValueOnce(ack.promise); const acknowledging = owner.acknowledge(project, key(1));
    vi.mocked(api.listReviewPreparations).mockResolvedValue([item(completed(1))]); await owner.inspect(project);
    vi.mocked(api.listReviewPreparations).mockResolvedValue([]); await owner.inspect(project);
    expect(owner.project(project).rows.get(key(1))?.acknowledging).toBe(true);
    ack.resolve(completed(1)); await acknowledging;
    expect(owner.project(project).rows.size).toBe(1);
    await owner.inspect(project); expect(owner.project(project).rows.size).toBe(0);
  });
  it("requires a completely valid response before retiring previously settled history", async () => {
    const api = fixture(), owner = new ReviewEnqueueOwner(api);
    vi.mocked(api.listReviewPreparations).mockResolvedValue([item(completed(1))]); await owner.inspect(project);
    owner.incorporate(project, key(1), completed(1).publication!);
    vi.mocked(api.listReviewPreparations).mockResolvedValue([item({ ...view(2), reference: { ...view(2).reference, projectId: other } })]); await owner.inspect(project);
    expect(owner.project(project).rows.size).toBe(1); expect(owner.project(project).rows.get(key(1))?.missing).toBe(false);
    vi.mocked(api.listReviewPreparations).mockRejectedValue(new Error("lost listing")); await owner.inspect(project);
    expect(owner.project(project).rows.size).toBe(1);
    vi.mocked(api.listReviewPreparations).mockResolvedValue([]); await owner.inspect(project);
    expect(owner.project(project).rows.size).toBe(0);
  });
  it("retires an incorporated native-ACKed spawn omission without inventing a join", async () => {
    const api = fixture(), owner = new ReviewEnqueueOwner(api);
    const omitted: ReviewEnqueueView = { ...view(1), returned: true, noWorkerStarted: true, receipt: { original: null, phase: null, duplicate: false, omitted: "Worker never started", executionAvailable: false }, publication: uuid(3001), acknowledged: true, historyOnly: true };
    vi.mocked(api.listReviewPreparations).mockResolvedValue([item(omitted)]); await owner.inspect(project);
    const retained = owner.project(project).rows.get(key(1))!;
    owner.incorporate(project, key(1), omitted.publication!);
    vi.mocked(api.listReviewPreparations).mockResolvedValue([]); await owner.inspect(project);
    expect(owner.project(project).rows.size).toBe(0); expect(retained.item.view.joined).toBe(false);
  });
  it("retains a negative Stop reply in flight while later native history is known", async () => {
    const api = fixture(), owner = new ReviewEnqueueOwner(api), stopped = deferred<unknown>();
    vi.mocked(api.listReviewPreparations).mockResolvedValue([item(view(1))]); await owner.inspect(project);
    vi.mocked(api.stopReviewPreparation).mockReturnValueOnce(stopped.promise); const stopping = owner.stop(project, key(1));
    vi.mocked(api.listReviewPreparations).mockResolvedValue([item(completed(1))]); await owner.inspect(project);
    owner.incorporate(project, key(1), completed(1).publication!);
    vi.mocked(api.listReviewPreparations).mockResolvedValue([]); await owner.inspect(project);
    expect(owner.project(project).rows.get(key(1))?.stopping).toBe(true);
    stopped.resolve({ ...completed(1), stopped: true }); await stopping;
    expect(owner.project(project).rows.size).toBe(1); await owner.inspect(project); expect(owner.project(project).rows.size).toBe(0);
  });
});
