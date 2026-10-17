import { createReviewEnqueueApi, type ReviewEnqueueApi } from "./review-enqueue-api";
import { createLearningReviewApi } from "./learning-review-api";
import { createLearningMemoryApi } from "./learning-memory-api";
import type { LearningApi, LearningReviewApi, LearningMemoryApi } from "@codeswitchos/shared";
type Invoke = <T>(command: string, args?: Record<string, unknown>) => Promise<T>;
export function createLearningApi(invoke: Invoke | null): LearningApi & LearningReviewApi & LearningMemoryApi & ReviewEnqueueApi {
    const call = <T>(command: string, request: unknown): Promise<T> => invoke
        ? invoke<T>(command, { request })
        : Promise.reject(new Error("Staged learning proposals require the native desktop app."));
    return {
        ...createLearningReviewApi(invoke),
        ...createReviewEnqueueApi(invoke),
        ...createLearningMemoryApi(invoke),
        reserveLearningRead: r => call("reserve_learning_read", r),
        getLearningReadReservation: r => call("get_learning_read_reservation", r),
        previewLearningBundle: r => call("preview_learning_bundle", r),
        prepareLearningProposal: r => call("prepare_learning_proposal", r),
        stageLearningProposal: r => call("stage_learning_proposal", r),
        getLearningStageStatus: r => call("get_learning_stage_status", r),
        getLearningStageLookup: r => call("get_learning_stage_lookup", r),
        readLearningData: r => call("read_learning_data", r),
        getLearningReadStatus: r => call("get_learning_read_status", r),
    };
}
