import json from "./__fixtures__/application-review-desktop.json";
import type {
  ApplicationReviewRequest, ApplicationReviewReceipt, ReviewOperationView,
  ReviewReadView, ReviewPage, ReviewClassificationPage, ReviewHistoryPage,
} from "@codeswitchos/shared";

/** Unchanged actual encrypted-service/native serde bytes; validated in tests. */
export const reviewWire = json as unknown as {
  request: ApplicationReviewRequest;
  intent: ApplicationReviewReceipt;
  planned: ApplicationReviewReceipt;
  ready: ReviewOperationView;
  inspection: ReviewReadView;
  missingInspection: ReviewReadView;
  open: ReviewReadView;
  page: ReviewPage;
  classification: ReviewReadView;
  classificationPage: ReviewClassificationPage;
  history: ReviewHistoryPage;
};
