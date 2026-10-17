import type { NativeProcessEvidenceRef, ReviewPhase } from "@codeswitchos/shared";
export type ReviewEnqueueScope = { kind: "terminal" } | { kind: "service"; sessionId: string };
export interface ReviewEnqueueReceipt {
  original: string | null; phase: ReviewPhase | null; duplicate: boolean;
  omitted: string | null; executionAvailable: false;
}
export interface ReviewEnqueueView {
  reference: NativeProcessEvidenceRef & { eventId: string }; returned: boolean; joined: boolean; noWorkerStarted: boolean;
  stopped: boolean; recoveryRequired: boolean; receipt: ReviewEnqueueReceipt | null;
  error: string | null; publication: string | null; acknowledged: boolean; historyOnly: boolean;
  executionAvailable: false;
}
export interface ReviewEnqueueItem { owner: ReviewEnqueueScope; view: ReviewEnqueueView }
export interface ReviewEnqueueApi {
  listReviewPreparations(projectId: string): Promise<unknown>;
  stopReviewPreparation(owner: ReviewEnqueueScope, projectId: string, eventId: string): Promise<unknown>;
  acknowledgeReviewPreparation(owner: ReviewEnqueueScope, projectId: string, eventId: string, publication: string): Promise<unknown>;
}
type Invoke = <T>(command: string, args?: Record<string, unknown>) => Promise<T>;
export function createReviewEnqueueApi(invoke: Invoke | null): ReviewEnqueueApi {
  const call = (command: string, request: unknown) => invoke
    ? invoke<unknown>(command, { request: structuredClone(request) })
    : Promise.reject(new Error("Review preparation controls require the native desktop app."));
  return {
    listReviewPreparations: projectId => call("ide_review_enqueue_project", { projectId }),
    stopReviewPreparation: (owner, projectId, eventId) => call("ide_review_enqueue_stop", { owner, projectId, eventId }),
    acknowledgeReviewPreparation: (owner, projectId, eventId, publication) => call("ide_review_enqueue_acknowledge", { owner, projectId, eventId, publication }),
  };
}
