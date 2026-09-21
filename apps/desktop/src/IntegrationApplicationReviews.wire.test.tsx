import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import type { ApplicationReviewsApi } from "@codeswitchos/shared";
import { IntegrationApplicationReviews } from "./IntegrationApplicationReviews";
import { createApplicationReviewsApi } from "./application-reviews-api";
import { reviewWire as wire } from "./application-reviews-wire-fixtures";
import { id } from "./integration-candidates-test-fixtures";

// Deliver unchanged actual Rust replies to the renderer. These tests do not run
// a native IPC process; producer provenance is retained beside the raw fixture.
function delivered() {
  return {
    ...createApplicationReviewsApi(null), transport: "native" as const,
    prepareApplicationReview: vi.fn<ApplicationReviewsApi["prepareApplicationReview"]>().mockRejectedValue(new Error("not requested")),
    listApplicationReviews: vi.fn<ApplicationReviewsApi["listApplicationReviews"]>().mockResolvedValue(wire.history),
    inspectApplicationReview: vi.fn<ApplicationReviewsApi["inspectApplicationReview"]>().mockResolvedValue(wire.missingInspection),
    openApplicationReview: vi.fn<ApplicationReviewsApi["openApplicationReview"]>().mockResolvedValue(wire.open),
    classifyApplicationReview: vi.fn<ApplicationReviewsApi["classifyApplicationReview"]>().mockResolvedValue(wire.classification),
    getApplicationReviewReadStatus: vi.fn<ApplicationReviewsApi["getApplicationReviewReadStatus"]>().mockResolvedValue(wire.open),
    getApplicationReviewPage: vi.fn<ApplicationReviewsApi["getApplicationReviewPage"]>().mockResolvedValue(wire.page),
    getApplicationReviewClassificationPage: vi.fn<ApplicationReviewsApi["getApplicationReviewClassificationPage"]>().mockResolvedValue(wire.classificationPage),
  };
}
async function withReadIds(ids: string[], work: () => Promise<void>) {
  const generate = vi.spyOn(crypto, "randomUUID");
  for (const value of ids) generate.mockReturnValueOnce(value as ReturnType<typeof crypto.randomUUID>);
  try {
    await work();
  } finally {
    generate.mockRestore();
  }
}
const refresh = () => screen.getByRole("button", { name: "Refresh saved reviews" });
const open = () => screen.getByRole("button", { name: `Open review ${wire.request.commandId}` });

describe("renderer consumes actual saved-review Rust wire", () => {
  it("discovers, opens, pages and explicitly classifies the exact saved review", async () => {
    await withReadIds([wire.open.readId, wire.classification.readId], async () => {
      const api = delivered();
      render(<IntegrationApplicationReviews api={api} projectId={wire.request.projectId} projectRevision={1} candidates={[]} />);
      expect(api.listApplicationReviews).not.toHaveBeenCalled();
      await userEvent.click(refresh());
      await userEvent.click(open());
      const metadata = await screen.findByRole("region", { name: "Ready review metadata" });
      expect(within(metadata).getByText(/eligible when this review was opened/)).toBeInTheDocument();
      expect(api.openApplicationReview).toHaveBeenCalledExactlyOnceWith({ request: wire.request, readId: wire.open.readId });
      expect(api.getApplicationReviewPage).not.toHaveBeenCalled();
      await userEvent.click(within(metadata).getByRole("button", { name: "Read first review paths" }));
      expect(await within(metadata).findByText("Paths 1–2 of 2")).toBeInTheDocument();
      expect(within(metadata).getByText("app.txt · changed")).toBeInTheDocument();
      expect(within(metadata).getByText("new.bin · added")).toBeInTheDocument();
      expect(api.getApplicationReviewPage).toHaveBeenCalledExactlyOnceWith({
        request: wire.request, manifestDigest: wire.page.manifestDigest, after: 0,
      });
      await userEvent.click(within(metadata).getByRole("button", { name: "Classify current checkout" }));
      const comparison = await screen.findByRole("region", { name: "Frozen checkout classification" });
      expect(within(comparison).getByText("Matches the saved before state: 2")).toBeInTheDocument();
      expect(within(comparison).getByText(/Matching states do not prove that application effects occurred/)).toBeInTheDocument();
      expect(api.classifyApplicationReview).toHaveBeenCalledExactlyOnceWith({
        request: wire.request, readId: wire.classification.readId, manifestDigest: wire.page.manifestDigest,
      });
      await userEvent.click(within(comparison).getByRole("button", { name: "Read first comparison paths" }));
      expect(await within(comparison).findByText("Paths 1–2 of 2")).toBeInTheDocument();
      expect(api.getApplicationReviewClassificationPage).toHaveBeenCalledExactlyOnceWith({
        request: wire.request, readId: wire.classification.readId, manifestDigest: wire.page.manifestDigest, after: 0,
      });
      expect(api.prepareApplicationReview).not.toHaveBeenCalled();
      expect(screen.queryByRole("button", { name: /apply|approve|resume|run checks/i })).not.toBeInTheDocument();
    });
  });
  it("shows a genuinely missing source alongside the separately authenticated planned streams", async () => {
    await withReadIds([wire.missingInspection.readId], async () => {
      const api = delivered();
      render(<IntegrationApplicationReviews api={api} projectId={wire.request.projectId} projectRevision={1} candidates={[]} />);
      await userEvent.click(refresh());
      await userEvent.click(screen.getByRole("button", { name: `Inspect saved data for review ${wire.request.commandId}` }));
      const inspection = await screen.findByRole("region", { name: "Saved review data inspection" });
      expect(within(inspection).getByText(/The complete planned streams were authenticated in this read/)).toBeInTheDocument();
      expect(within(inspection).getByText(/Missing · 536 bytes/)).toBeInTheDocument();
      expect(api.inspectApplicationReview).toHaveBeenCalledExactlyOnceWith({ request: wire.request, readId: wire.missingInspection.readId });
      expect(api.openApplicationReview).not.toHaveBeenCalled();
      expect(api.prepareApplicationReview).not.toHaveBeenCalled();
    });
  });
  it("recovers the unchanged actual completed read after a lost reply and project navigation", async () => {
    await withReadIds([wire.open.readId], async () => {
      const api = delivered();
      api.openApplicationReview.mockRejectedValueOnce(new Error("reply lost after original read"));
      const ui = render(<IntegrationApplicationReviews api={api} projectId={wire.request.projectId} projectRevision={1} candidates={[]} />);
      await userEvent.click(refresh());
      await userEvent.click(open());
      const article = screen.getByRole("article", { name: "Original saved review read" });
      await within(article).findByRole("alert");
      ui.rerender(<IntegrationApplicationReviews api={api} projectId={id(999)} projectRevision={2} candidates={[]} />);
      await userEvent.click(screen.getByRole("button", { name: "Recover original read status" }));
      expect(await screen.findByRole("region", { name: "Ready review metadata" })).toBeInTheDocument();
      expect(within(article).getByText(/another project/)).toBeInTheDocument();
      expect(api.getApplicationReviewReadStatus).toHaveBeenCalledExactlyOnceWith({ request: wire.request, readId: wire.open.readId });
      expect(api.openApplicationReview).toHaveBeenCalledOnce();
      expect(api.getApplicationReviewPage).not.toHaveBeenCalled();
    });
  });
});
