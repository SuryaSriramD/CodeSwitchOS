import type { LearningReviewApi } from "@codeswitchos/shared";
type Invoke = <T>(command: string, args?: Record<string, unknown>) => Promise<T>;
export function createLearningReviewApi(invoke: Invoke | null): LearningReviewApi {
  const call = <T>(command: string, args?: Record<string, unknown>): Promise<T> => invoke
    ? invoke<T>(command, args)
    : Promise.reject(new Error("Review controls require the native desktop app."));
  return {
    submitLearningReviewMetadata: request => call("submit_learning_review_metadata", { request }),
    getLearningReviewMetadataStatus: requestId => call("learning_review_metadata_status", { requestId }),
    listLearningReviewMetadata: () => call("learning_review_metadata_tasks"),
    stopLearningReviewMetadata: requestId => call("stop_learning_review_metadata", { requestId }),
    acknowledgeLearningReviewMetadata: (requestId, publication) => call("acknowledge_learning_review_metadata", { requestId, publication }),
  };
}
