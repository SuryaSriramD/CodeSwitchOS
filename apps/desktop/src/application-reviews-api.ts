import type { ApplicationReviewsApi } from "@codeswitchos/shared";

type Invoke = <T>(command: string, args?: Record<string, unknown>) => Promise<T>;

export function createApplicationReviewsApi(invoke: Invoke | null): ApplicationReviewsApi {
  const call = <T>(command: string, request: unknown): Promise<T> => invoke
    ? invoke<T>(command, { request })
    : Promise.reject(new Error("Saved application reviews require the native desktop app."));
  return {
    readApplicationRunHistory: r => call("read_application_run_history", r),
    readApplicationRunSteps: r => call("read_application_run_steps", r),
    inspectApplicationRun: r => call("inspect_application_run", r),
    classifyApplicationRun: r => call("classify_application_run", r),
    getApplicationRunStepPage: r => call("get_application_run_step_page", r),
    getApplicationRunClassificationPage: r => call("get_application_run_classification_page", r),
    prepareApplicationReview: r => call("prepare_application_review", r),
    getApplicationReviewStatus: r => call("get_application_review_status", r),
    getApplicationReviewLookup: r => call("get_application_review_lookup", r),
    retryApplicationReview: r => call("retry_application_review", r),
    stopApplicationReview: r => call("stop_application_review", r),
    inspectApplicationReview: r => call("inspect_application_review", r),
    openApplicationReview: r => call("open_application_review", r),
    classifyApplicationReview: r => call("classify_application_review", r),
    getApplicationReviewReadStatus: r => call("get_application_review_read_status", r),
    stopApplicationReviewRead: r => call("stop_application_review_read", r),
    getApplicationReviewPage: r => call("get_application_review_page", r),
    getApplicationReviewClassificationPage: r => call("get_application_review_classification_page", r),
    listApplicationReviews: r => call("list_application_reviews", r),
  };
}
