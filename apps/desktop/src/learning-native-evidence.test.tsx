import { act, fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import type { FileEvidenceReadResult, LearningEvidenceRequest } from "@codeswitchos/shared";
import { LearningProposals } from "./LearningProposals";
import { validateLearningDraft, validateLearningPreview } from "./learning-validation";
import * as f from "./learning-test-fixtures";
import * as files from "./file-evidence-test-fixtures";
const pin = (): LearningEvidenceRequest => ({ kind: "nativeObservation", pin: { kind: "file", reference: files.exact().observation.reference } });
const apiFixture = () => ({ ...f.apiFixture(), searchFileEvidence: vi.fn().mockResolvedValue(files.results()), readFileEvidence: vi.fn().mockResolvedValue(files.exact()) });
const props = (api: ReturnType<typeof apiFixture>) => ({ api, projectId: f.project.id, projectRevision: f.project.revision, projectName: f.project.name });
function start() { fireEvent.click(screen.getByRole("button", { name: "New learning proposal" })); fireEvent.click(screen.getByText("Choose recorded project evidence")); }
async function find() { fireEvent.change(screen.getByRole("textbox", { name: "Search saved file operations" }), { target: { value: "result.txt" } }); fireEvent.click(screen.getByRole("button", { name: "Search file evidence" })); fireEvent.click(await screen.findByRole("button", { name: "Open saved file record" })); }
describe("explicit native evidence for learning proposals", () => {
  it("prepares only the selected original reference after an exact read", async () => {
    const api = apiFixture(); render(<LearningProposals {...props(api)} />); start();
    expect(api.searchFileEvidence).not.toHaveBeenCalled(); expect(screen.getByRole("button", { name: "Prepare proposal" })).toBeDisabled();
    await find(); fireEvent.click(await screen.findByRole("button", { name: "Use this file evidence" }));
    fireEvent.change(screen.getByLabelText("Title"), { target: { value: "Original file evidence" } });
    fireEvent.change(screen.getByLabelText("Rationale"), { target: { value: "Retain the original observation." } });
    fireEvent.change(screen.getByLabelText("Proposed memory"), { target: { value: "Check the original observation before choosing a procedure." } });
    fireEvent.click(screen.getByRole("button", { name: "Prepare proposal" }));
    await screen.findByRole("region", { name: "Prepared learning proposal" });
    expect(api.prepareLearningProposal.mock.calls[0][0].draft.evidence).toEqual([pin()]);
    expect(api.stageLearningProposal).not.toHaveBeenCalled();
  });
  it("cannot add a delayed original record to a newly selected project", async () => {
    const api = apiFixture(), delayed = f.deferred<FileEvidenceReadResult>(); api.readFileEvidence.mockReturnValueOnce(delayed.promise);
    const view = render(<LearningProposals {...props(api)} />); start(); await find();
    view.rerender(<LearningProposals {...props(api)} projectId={f.id(91)} projectRevision={8} />);
    await act(async () => delayed.resolve(files.exact()));
    expect(screen.queryByRole("button", { name: "Use this file evidence" })).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Prepare proposal" })).toBeDisabled();
    expect(api.prepareLearningProposal).not.toHaveBeenCalled();
  });
  it("authenticates retained context bytes in addition to the complete candidate digest", async () => {
    const draft = { ...f.draft(), evidence: [pin()] };
    expect(validateLearningDraft(draft)).toEqual(draft);
    await expect(validateLearningPreview(f.preview(draft), draft, f.token())).resolves.toMatchObject({ active: false });
    const candidate = f.candidate(draft), evidence = candidate.evidence[0];
    if (evidence.kind !== "nativeObservation") throw Error("fixture mismatch");
    evidence.observation.context += " ";
    await expect(validateLearningPreview(f.preview(draft, f.token(), candidate), draft, f.token())).rejects.toThrow();
    evidence.observation.contextDigest = f.sha(evidence.observation.context); evidence.observation.executionAvailable = true as false;
    await expect(validateLearningPreview(f.preview(draft, f.token(), candidate), draft, f.token())).rejects.toThrow();
  });
});
