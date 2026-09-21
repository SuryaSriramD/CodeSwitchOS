import { describe, expect, it, vi } from "vitest";
import { createApplicationReviewsApi } from "./application-reviews-api";
import { createIntegrationCandidatesApi } from "./integration-candidates-api";
import { request, readId, digest } from "./application-reviews-test-fixtures";

describe("saved application review IPC adapter", () => {
  it("preserves exact original requests for all owner and read operations", async () => {
    const invoke = vi.fn().mockResolvedValue(null);
    const api = createIntegrationCandidatesApi(invoke);
    const read = { request, readId };
    const classify = { ...read, manifestDigest: digest };
    const page = { request, manifestDigest: digest, after: 128 };
    const classifiedPage = { ...page, readId };
    const history = { projectId: request.projectId, cursorToken: readId, limit: 16 };
    await api.prepareApplicationReview(request);
    await api.getApplicationReviewStatus(request);
    await api.getApplicationReviewLookup(request);
    await api.retryApplicationReview(request);
    await api.stopApplicationReview(request);
    await api.inspectApplicationReview(read);
    await api.openApplicationReview(read);
    await api.classifyApplicationReview(classify);
    await api.getApplicationReviewReadStatus(read);
    await api.stopApplicationReviewRead(read);
    await api.getApplicationReviewPage(page);
    await api.getApplicationReviewClassificationPage(classifiedPage);
    await api.listApplicationReviews(history);
    expect(invoke.mock.calls).toEqual([
      ["prepare_application_review", { request }],
      ["get_application_review_status", { request }],
      ["get_application_review_lookup", { request }],
      ["retry_application_review", { request }],
      ["stop_application_review", { request }],
      ["inspect_application_review", { request: read }],
      ["open_application_review", { request: read }],
      ["classify_application_review", { request: classify }],
      ["get_application_review_read_status", { request: read }],
      ["stop_application_review_read", { request: read }],
      ["get_application_review_page", { request: page }],
      ["get_application_review_classification_page", { request: classifiedPage }],
      ["list_application_reviews", { request: history }],
    ]);
  });
  it("rejects every browser operation without fabricating records or readiness", async () => {
    const api = createApplicationReviewsApi(null);
    const read = { request, readId };
    const page = { request, manifestDigest: digest, after: 0 };
    const results = [
      api.prepareApplicationReview(request), api.getApplicationReviewStatus(request),
      api.getApplicationReviewLookup(request), api.retryApplicationReview(request), api.stopApplicationReview(request),
      api.inspectApplicationReview(read), api.openApplicationReview(read),
      api.classifyApplicationReview({ ...read, manifestDigest: digest }),
      api.getApplicationReviewReadStatus(read), api.stopApplicationReviewRead(read),
      api.getApplicationReviewPage(page), api.getApplicationReviewClassificationPage({ ...page, readId }),
      api.listApplicationReviews({ projectId: request.projectId, cursorToken: null, limit: 16 }),
    ];
    await Promise.all(results.map(result => expect(result).rejects.toThrow(/native desktop/)));
  });
});


describe("read-only application run IPC adapter", () => {
  it("preserves original review and exact history/read/page pins in all six endpoints", async () => {
    const invoke = vi.fn().mockResolvedValue(null), api = createApplicationReviewsApi(invoke);
    const read = { request, readId }, pinned = { ...read, historyReadId: request.commandId };
    const steps = { ...pinned, after: 128 }, classified = { ...pinned, manifestDigest: digest, after: 128 };
    await api.readApplicationRunHistory(read); await api.readApplicationRunSteps(steps); await api.inspectApplicationRun(pinned); await api.classifyApplicationRun(pinned);
    await api.getApplicationRunStepPage(steps); await api.getApplicationRunClassificationPage(classified);
    expect(invoke.mock.calls).toEqual([
      ["read_application_run_history", { request: read }], ["read_application_run_steps", { request: steps }], ["inspect_application_run", { request: pinned }],
      ["classify_application_run", { request: pinned }], ["get_application_run_step_page", { request: steps }], ["get_application_run_classification_page", { request: classified }],
    ]);
  });
  it("rejects every run read in browser preview without simulated history", async () => {
    const api = createApplicationReviewsApi(null), read = { request, readId }, pinned = { ...read, historyReadId: request.commandId }, steps = { ...pinned, after: 0 };
    const promises = [api.readApplicationRunHistory(read), api.readApplicationRunSteps(steps), api.inspectApplicationRun(pinned), api.classifyApplicationRun(pinned), api.getApplicationRunStepPage(steps), api.getApplicationRunClassificationPage({ ...pinned, manifestDigest: digest, after: 0 })];
    await Promise.all(promises.map(p => expect(p).rejects.toThrow(/native desktop/)));
  });
});
