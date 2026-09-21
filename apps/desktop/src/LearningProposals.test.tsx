import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import type { LearningReadView, LearningStageView } from "@codeswitchos/shared";
import { LearningProposals } from "./LearningProposals";
import { LearningOwner, learningOwner } from "./learning-owner";
import * as f from "./learning-test-fixtures";
import * as skills from "./skills-hub-test-fixtures";
const listPlan = () => ({
    kind: "data" as const, query: {
        kind: "list" as const, request: {
            projectId: f.project.id, cursor: null, limit: 16
        }
    }
});
const listResult = () => ({
    kind: "list" as const, value: {
        projectId: f.project.id, items: [], nextCursor: null, nonAtomic: true as const
    }
});
const preparePlan = () => ({
    kind: "prepare" as const, draft: f.draft(), bundlePreviewId: null
});
const props = (api = f.apiFixture()) => ({
    api, projectId: f.project.id, projectRevision: f.project.revision, projectName: f.project.name
});
async function prepared() {
    const api = f.apiFixture(), owner = learningOwner(api);
    owner.newRead(preparePlan(), f.project);
    await waitFor(() => expect(owner.prepared).not.toBeNull());
    return { api, owner };
}
async function settleRead(owner: LearningOwner) {
    await waitFor(() => expect(owner.read?.busy).toBe(false));
}
async function waitingSave() {
    const { api, owner } = await prepared(), initial = f.deferred<LearningStageView>();
    api.stageLearningProposal.mockReturnValueOnce(initial.promise);
    owner.stage(f.project);
    return {
        api, owner, initial, request: owner.save!.request, preview: owner.prepared!.view
    };
}
async function waitingRead() {
    const api = f.apiFixture(), owner = learningOwner(api), initial = f.deferred<LearningReadView>();
    api.readLearningData.mockReturnValueOnce(initial.promise);
    owner.newRead(listPlan(), f.project);
    await waitFor(() => expect(api.readLearningData).toHaveBeenCalledTimes(1));
    return {
        api, owner, initial, identity: owner.read!.identity!
    };
}
function fillBase() {
    fireEvent.change(screen.getByLabelText("Title"), { target: { value: "Build prerequisite" } });
    fireEvent.change(screen.getByLabelText("Rationale"), { target: { value: "Keep the exact original evidence for later evaluation." } });
}
async function evidence() {
    fireEvent.click(screen.getByRole("button", { name: "Load history evidence" }));
    fireEvent.click(await screen.findByRole("button", { name: "Read evidence sections" }));
    fireEvent.click(await screen.findByRole("button", { name: "Use history section 1" }));
}
function file(name: string, text = skills.content, pending?: Promise<ArrayBuffer>) {
    const bytes = new TextEncoder().encode(text);
    return {
        name, size: bytes.byteLength, arrayBuffer: vi.fn(() => pending ?? Promise.resolve(bytes.buffer))
    } as unknown as File;
}
function choose(value: File) {
    fireEvent.change(screen.getByLabelText("Complete proposed skill bundle"), { target: { files: [value] } });
}
async function skillForm() {
    const api = f.apiFixture();
    render(<LearningProposals {...props(api)}/>);
    fireEvent.click(screen.getByRole("button", { name: "New learning proposal" }));
    fillBase();
    fireEvent.change(screen.getByLabelText("Proposal type"), { target: { value: "skillCreate" } });
    fireEvent.change(screen.getByLabelText("Applicability"), { target: { value: "Before a local build" } });
    for (const label of ["Preconditions", "Inputs", "Outputs", "Steps", "Verification", "Failure handling", "Rollback"])
        fireEvent.change(screen.getByLabelText(`${label} (one item per line)`), { target: { value: `${label} detail` } });
    await evidence();
    return api;
}
async function previewFile(value: File) {
    choose(value);
    fireEvent.click(await screen.findByRole("button", { name: "Preview proposed bundle" }));
    await screen.findByText(/Proposed bundle: fixture\/complete/);
}
describe("Learning retained request and form lifecycle", () => {
    it("mounts without automatic reads, preparation or staging", () => {
        const api = f.apiFixture();
        render(<LearningProposals {...props(api)}/>);
        expect(api.reserveLearningRead).not.toHaveBeenCalled();
        expect(api.stageLearningProposal).not.toHaveBeenCalled();
        expect(screen.getByText(/Staging does not approve or activate/)).toBeInTheDocument();
    });
    it("authors a memory proposal only after explicit original evidence selection", async () => {
        const api = f.apiFixture();
        render(<LearningProposals {...props(api)}/>);
        fireEvent.click(screen.getByRole("button", { name: "New learning proposal" }));
        fillBase();
        fireEvent.change(screen.getByLabelText("Proposed memory"), { target: { value: "Check the original manifest." } });
        expect(screen.getByRole("button", { name: "Prepare proposal" })).toBeDisabled();
        await evidence();
        fireEvent.click(screen.getByRole("button", { name: "Prepare proposal" }));
        await screen.findByRole("region", { name: "Prepared learning proposal" });
        expect(api.stageLearningProposal).not.toHaveBeenCalled();
        expect(api.prepareLearningProposal.mock.calls[0][0].draft.evidence).toEqual(f.draft().evidence);
        fireEvent.click(screen.getByRole("button", { name: "Stage this proposal" }));
        await screen.findByText(/Staged · Unevaluated · Version 1/);
        expect(screen.queryByRole("button", { name: "Stage this proposal" })).not.toBeInTheDocument();
    });
    it("retires matching preparation on direct ACK and cannot stage it again after Finish", async () => {
        const { api, owner } = await prepared();
        owner.stage(f.project);
        await waitFor(() => expect(owner.save?.receipt).not.toBeNull());
        expect(owner.prepared).toBeNull();
        owner.finishSave();
        owner.stage(f.project);
        expect(api.stageLearningProposal).toHaveBeenCalledTimes(1);
    });
    it("recovers a never-settling save by exact receipt and retires the consumed preparation", async () => {
        const { api, owner, request, preview } = await waitingSave();
        api.getLearningStageLookup.mockResolvedValue({
            request, operation: f.saved(request, preview), receipt: f.receipt(request, preview)
        });
        owner.recoverStage(true);
        await waitFor(() => expect(owner.saveUnresolved).toBe(false));
        expect(api.getLearningStageLookup).toHaveBeenCalledWith(request);
        expect(owner.prepared).toBeNull();
        owner.finishSave();
        owner.stage(f.project);
        expect(api.stageLearningProposal).toHaveBeenCalledTimes(1);
    });
    it("remount keeps the original recovery identity without reconstructing a consumed preview", async () => {
        const { api, owner, request, preview } = await waitingSave();
        const ui = render(<LearningProposals {...props(api)}/>);
        ui.unmount();
        api.getLearningStageStatus.mockResolvedValue(f.saved(request, preview));
        render(<LearningProposals {...props(api)}/>);
        fireEvent.click(screen.getByRole("button", { name: "Recover save status" }));
        await screen.findByText(/Staged · Unevaluated · Version 1/);
        fireEvent.click(screen.getByRole("button", { name: "Finish recovery" }));
        expect(learningOwner(api)).toBe(owner);
        expect(owner.prepared).toBeNull();
        expect(api.stageLearningProposal).toHaveBeenCalledTimes(1);
    });
    it("late original save success cannot replace a newer prepared proposal", async () => {
        const { api, owner, request, preview, initial } = await waitingSave();
        api.getLearningStageStatus.mockResolvedValue(f.saved(request, preview));
        owner.recoverStage(false);
        await waitFor(() => expect(owner.saveUnresolved).toBe(false));
        owner.finishSave();
        const d = f.draft();
        d.proposalId = f.id(100);
        d.title = "Second preparation";
        api.prepareLearningProposal.mockImplementationOnce(async (r) => {
            const p = f.preview(r.draft, r.identity.token);
            p.previewId = f.id(101);
            return f.readView(r.identity, { kind: "prepare", value: p });
        });
        owner.newRead({
            kind: "prepare", draft: d, bundlePreviewId: null
        }, f.project);
        await settleRead(owner);
        const next = owner.prepared;
        initial.resolve(f.saved(request, preview));
        await initial.promise;
        await waitFor(() => expect(owner.prepared).toBe(next));
        expect(owner.prepared?.view.candidate.title).toBe("Second preparation");
    });
    it("an old receipt lookup cannot clear a different already prepared candidate", async () => {
        const { api, owner } = await prepared(), old = f.receipt();
        const next = { ...owner.prepared!, view: { ...owner.prepared!.view, previewId: f.id(102) } };
        owner.prepared = next;
        api.getLearningStageLookup.mockResolvedValue({
            request: old.request, operation: null, receipt: old
        });
        owner.recoverHistorical(old, f.project);
        await waitFor(() => expect(owner.save?.lookup.busy).toBe(false));
        expect(owner.prepared).toBe(next);
        owner.finishSave();
        expect(owner.save).toBeNull();
    });
    it("absence status never settles an unresolved original save", async () => {
        const { api, owner } = await waitingSave();
        api.getLearningStageStatus.mockResolvedValue(null);
        owner.recoverStage(false);
        await waitFor(() => expect(owner.save?.status.busy).toBe(false));
        owner.finishSave();
        expect(owner.saveUnresolved).toBe(true);
        expect(owner.prepared).not.toBeNull();
    });
    it("rejects old absence during retry and cannot finish after the retry reply fails", async () => {
        const { api, owner, request, preview, initial } = await waitingSave();
        initial.reject(new Error("lost"));
        await waitFor(() => expect(owner.save?.originalAwaiting).toBe(false));
        api.getLearningStageLookup.mockResolvedValueOnce({
            request, operation: f.absent(request), receipt: null
        });
        owner.recoverStage(true);
        await waitFor(() => expect(owner.save?.view?.verifiedAbsent).toBe(true));
        const retry = f.deferred<LearningStageView>(), old = f.deferred<Awaited<ReturnType<typeof api.getLearningStageLookup>>>();
        api.stageLearningProposal.mockReturnValueOnce(retry.promise);
        api.getLearningStageLookup.mockReturnValueOnce(old.promise);
        owner.retryStage(f.project);
        owner.recoverStage(true);
        expect(owner.save?.minimumRevision).toBe(5);
        old.resolve({
            request, operation: f.absent(request), receipt: null
        });
        await waitFor(() => expect(owner.save?.lookup.busy).toBe(false));
        retry.reject(new Error("unknown retry"));
        await waitFor(() => expect(owner.save?.originalAwaiting).toBe(false));
        owner.finishSave();
        expect(owner.saveUnresolved).toBe(true);
        expect(owner.save?.view?.revision).toBe(4);
        api.getLearningStageStatus.mockResolvedValue(f.saved(request, preview, 7));
        owner.recoverStage(false);
        await waitFor(() => expect(owner.saveUnresolved).toBe(false));
    });
    it("independent status succeeds while the receipt lookup never settles", async () => {
        const { api, owner, request, preview } = await waitingSave();
        api.getLearningStageLookup.mockReturnValueOnce(new Promise(() => {
        }));
        api.getLearningStageStatus.mockResolvedValue(f.saved(request, preview));
        owner.recoverStage(true);
        owner.recoverStage(false);
        await waitFor(() => expect(owner.saveUnresolved).toBe(false));
        expect(owner.save?.lookup.busy).toBe(false);
    });
    it("independent receipt lookup succeeds while save status never settles", async () => {
        const { api, owner, request, preview } = await waitingSave();
        api.getLearningStageStatus.mockReturnValueOnce(new Promise(() => {
        }));
        api.getLearningStageLookup.mockResolvedValue({
            request, operation: f.saved(request, preview), receipt: f.receipt(request, preview)
        });
        owner.recoverStage(false);
        owner.recoverStage(true);
        await waitFor(() => expect(owner.saveUnresolved).toBe(false));
        expect(owner.save?.status.busy).toBe(false);
    });
    it("late failed save and status handlers cannot regress the recovered terminal receipt", async () => {
        const { api, owner, request, preview, initial } = await waitingSave(), status = f.deferred<LearningStageView | null>();
        api.getLearningStageStatus.mockReturnValueOnce(status.promise);
        api.getLearningStageLookup.mockResolvedValue({
            request, operation: f.saved(request, preview), receipt: f.receipt(request, preview)
        });
        owner.recoverStage(false);
        owner.recoverStage(true);
        await waitFor(() => expect(owner.saveUnresolved).toBe(false));
        initial.reject(new Error("late save"));
        status.reject(new Error("late status"));
        await waitFor(() => {
            expect(owner.save?.error).toBeNull();
            expect(owner.save?.receipt).not.toBeNull();
        });
    });
    it("recovers a lost reservation ACK with the original read ID without allocating another ticket", async () => {
        const api = f.apiFixture(), owner = learningOwner(api);
        api.reserveLearningRead.mockReturnValueOnce(new Promise(() => {
        }));
        owner.newRead(listPlan(), f.project);
        const readId = owner.read!.readId;
        api.getLearningReadReservation.mockResolvedValue(f.token(readId));
        owner.recoverRead();
        await settleRead(owner);
        expect(api.getLearningReadReservation).toHaveBeenCalledWith({ readId });
        expect(api.reserveLearningRead).toHaveBeenCalledTimes(1);
        expect(api.readLearningData.mock.calls[0][0].identity.token.readId).toBe(readId);
    });
    it("unknown reservation remains unknown and does not dispatch or create a replacement read", async () => {
        const api = f.apiFixture(), owner = learningOwner(api);
        api.reserveLearningRead.mockReturnValueOnce(new Promise(() => {
        }));
        owner.newRead(listPlan(), f.project);
        api.getLearningReadReservation.mockResolvedValue(null);
        owner.recoverRead();
        await waitFor(() => expect(owner.read?.recovery.busy).toBe(false));
        expect(owner.read?.busy).toBe(true);
        expect(api.readLearningData).not.toHaveBeenCalled();
        expect(api.reserveLearningRead).toHaveBeenCalledTimes(1);
    });
    it("discarding an unstarted reservation fences its late ACK before any data call", async () => {
        const api = f.apiFixture(), owner = learningOwner(api), pending = f.deferred<ReturnType<typeof f.token>>();
        api.reserveLearningRead.mockReturnValueOnce(pending.promise);
        owner.newRead(listPlan(), f.project);
        const old = owner.read!.readId;
        owner.discardUnstarted();
        owner.newRead(listPlan(), f.project);
        await settleRead(owner);
        pending.resolve(f.token(old));
        await pending.promise;
        expect(api.readLearningData).toHaveBeenCalledTimes(1);
        expect(owner.read?.readId).not.toBe(old);
    });
    it("terminal status recovers a never-settling read and permits the next explicit read", async () => {
        const { api, owner, identity } = await waitingRead();
        api.getLearningReadStatus.mockResolvedValue(f.readView(identity, listResult()));
        owner.recoverRead();
        await settleRead(owner);
        owner.newRead(listPlan(), f.project);
        await settleRead(owner);
        expect(api.readLearningData).toHaveBeenCalledTimes(2);
        expect(api.getLearningReadStatus).toHaveBeenCalledWith(identity);
    });
    it("retired terminal status ends waiting without inventing the missing cached result", async () => {
        const { api, owner, identity } = await waitingRead();
        api.getLearningReadStatus.mockResolvedValue(f.readView(identity, null, "retired"));
        owner.recoverRead();
        await settleRead(owner);
        expect(owner.read?.view?.result).toBeNull();
        expect(owner.canRead).toBe(true);
    });
    it("status absence preserves a pending read and its exact identity", async () => {
        const { api, owner, identity } = await waitingRead();
        api.getLearningReadStatus.mockResolvedValue(null);
        owner.recoverRead();
        await waitFor(() => expect(owner.read?.recovery.busy).toBe(false));
        expect(owner.read?.busy).toBe(true);
        expect(owner.read?.identity).toEqual(identity);
    });
    it("primary read rejection does not claim completion while recovery is unresolved", async () => {
        const { api, owner, initial } = await waitingRead();
        api.getLearningReadStatus.mockReturnValueOnce(new Promise(() => {
        }));
        owner.recoverRead();
        initial.reject(new Error("lost"));
        await waitFor(() => expect(owner.read?.originalAwaiting).toBe(false));
        expect(owner.read?.busy).toBe(true);
        expect(owner.read?.recovery.busy).toBe(true);
        expect(owner.canRead).toBe(false);
    });
    it("recovery rejection does not claim completion while the primary read is unresolved", async () => {
        const { api, owner } = await waitingRead();
        api.getLearningReadStatus.mockRejectedValueOnce(new Error("lost status"));
        owner.recoverRead();
        await waitFor(() => expect(owner.read?.recovery.busy).toBe(false));
        expect(owner.read?.busy).toBe(true);
        expect(owner.read?.originalAwaiting).toBe(true);
    });
    it("primary read success retires an unresolved recovery and late errors cannot affect a later read", async () => {
        const { api, owner, initial, identity } = await waitingRead(), status = f.deferred<LearningReadView | null>();
        api.getLearningReadStatus.mockReturnValueOnce(status.promise);
        owner.recoverRead();
        initial.resolve(f.readView(identity, listResult()));
        await settleRead(owner);
        expect(owner.read?.recovery.busy).toBe(false);
        const next = f.deferred<LearningReadView>();
        api.readLearningData.mockReturnValueOnce(next.promise);
        owner.newRead(listPlan(), f.project);
        await waitFor(() => expect(api.readLearningData).toHaveBeenCalledTimes(2));
        const state = owner.read;
        status.reject(new Error("late recovery"));
        await Promise.resolve();
        expect(owner.read).toBe(state);
        expect(owner.read?.busy).toBe(true);
        expect(owner.read?.error).toBeNull();
    });
    it("recovered read success fences late primary success and failure handlers", async () => {
        const { api, owner, initial, identity } = await waitingRead();
        api.getLearningReadStatus.mockResolvedValue(f.readView(identity, listResult()));
        owner.recoverRead();
        await settleRead(owner);
        owner.newRead(listPlan(), f.project);
        await settleRead(owner);
        const next = owner.read;
        initial.resolve(f.readView(identity, null, "failed"));
        await initial.promise;
        await Promise.resolve();
        expect(owner.read).toBe(next);
        expect(owner.read?.view?.phase).toBe("complete");
    });
    it("navigation and remount preserve pending read identity and original project label", async () => {
        const { api, owner, identity } = await waitingRead();
        const ui = render(<LearningProposals {...props(api)}/>);
        ui.unmount();
        render(<LearningProposals {...props(api)} projectId={f.id(200)} projectName="Other project"/>);
        expect(screen.getByText("Showing historical data for the original project.")).toBeInTheDocument();
        api.getLearningReadStatus.mockResolvedValue(f.readView(identity, listResult()));
        fireEvent.click(screen.getByRole("button", { name: "Recover this read" }));
        await settleRead(owner);
        expect(api.getLearningReadStatus).toHaveBeenCalledWith(identity);
        expect(api.reserveLearningRead).toHaveBeenCalledTimes(1);
    });
    it("historical proposal pagination after navigation retains the original project and cursor", async () => {
        const api = f.apiFixture(), owner = learningOwner(api);
        api.readLearningData.mockImplementation(async (r) => f.readView(r.identity, {
            kind: "list", value: {
                ...listResult().value, items: [{
                        proposalId: null, receipt: null, issue: "unverifiableRecord"
                    }], nextCursor: r.query.kind === "list" && r.query.request.cursor === null ? "opaque-original-cursor" : null
            }
        }));
        owner.newRead(listPlan(), f.project);
        await settleRead(owner);
        render(<LearningProposals {...props(api)} projectId={f.id(200)} projectName="Other project"/>);
        fireEvent.click(screen.getByRole("button", { name: "Next proposal page" }));
        await settleRead(owner);
        expect(api.readLearningData.mock.calls[1][0].query).toEqual({
            kind: "list", request: {
                projectId: f.project.id, cursor: "opaque-original-cursor", limit: 16
            }
        });
    });
    it("wrong project cannot stage or retry the original preparation", async () => {
        const { api, owner } = await prepared();
        owner.stage({ ...f.project, id: f.id(200) });
        expect(api.stageLearningProposal).not.toHaveBeenCalled();
        owner.stage({ ...f.project, revision: 8 });
        expect(api.stageLearningProposal).not.toHaveBeenCalled();
    });
    it("selecting bundle B without previewing it cannot prepare previously previewed A", async () => {
        const api = await skillForm();
        await previewFile(file("a.json"));
        choose(file("b.json", `${skills.content} `));
        await screen.findByText("b.json");
        fireEvent.click(screen.getByRole("button", { name: "Prepare proposal" }));
        expect(await screen.findByRole("alert")).toHaveTextContent("Preview this selected complete bundle");
        expect(api.prepareLearningProposal).not.toHaveBeenCalled();
    });
    it("pending replacement file invalidates the old bundle and failed reading cannot restore it", async () => {
        const api = await skillForm();
        await previewFile(file("a.json"));
        const bytes = f.deferred<ArrayBuffer>();
        choose(file("broken.json", skills.content, bytes.promise));
        expect(screen.getByRole("button", { name: "Prepare proposal" })).toBeDisabled();
        bytes.reject(new Error("Unreadable file"));
        await screen.findByText("Unreadable file");
        fireEvent.click(screen.getByRole("button", { name: "Prepare proposal" }));
        expect(api.prepareLearningProposal).not.toHaveBeenCalled();
        expect(screen.getByRole("alert")).toHaveTextContent("Preview this selected complete bundle");
    });
    it("late A file bytes cannot replace the explicitly chosen B file", async () => {
        const api = await skillForm(), bytes = f.deferred<ArrayBuffer>();
        choose(file("a.json", skills.content, bytes.promise));
        // A replacement input event may arrive from the host despite disabled rendering.
        choose(file("b.json", `${skills.content} `));
        await screen.findByText("b.json");
        bytes.resolve(new TextEncoder().encode(skills.content).buffer);
        await bytes.promise;
        await act(async () => {
            await Promise.resolve();
        });
        expect(screen.queryByText("a.json")).not.toBeInTheDocument();
        fireEvent.click(screen.getByRole("button", { name: "Preview proposed bundle" }));
        await screen.findByText(/Proposed bundle:/);
        expect(api.previewLearningBundle.mock.calls[0][0].content).toBe(`${skills.content} `);
    });
    it("complete B preview binds prepare to B and includes every declared procedure field", async () => {
        const api = await skillForm();
        await previewFile(file("a.json"));
        choose(file("b.json", `${skills.content} `));
        await screen.findByText("b.json");
        fireEvent.click(screen.getByRole("button", { name: "Preview proposed bundle" }));
        await waitFor(() => expect(api.previewLearningBundle).toHaveBeenCalledTimes(2));
        await waitFor(() => expect(screen.getByRole("button", { name: "Prepare proposal" })).not.toBeDisabled());
        fireEvent.click(screen.getByRole("button", { name: "Prepare proposal" }));
        await screen.findByRole("region", { name: "Prepared learning proposal" });
        const sent = api.prepareLearningProposal.mock.calls[0][0];
        expect(sent.bundlePreviewId).toBe(skills.id(2));
        expect(sent.draft.content).toMatchObject({
            kind: "skillCreate", reference: skills.reference, procedure: { rollback: ["Rollback detail"], steps: ["Steps detail"] }
        });
        expect(api.stageLearningProposal).not.toHaveBeenCalled();
    });
    it("New proposal requires a new bundle choice even when old preview data remains", async () => {
        const api = await skillForm();
        await previewFile(file("a.json"));
        fireEvent.click(screen.getByRole("button", { name: "New learning proposal" }));
        fillBase();
        fireEvent.change(screen.getByLabelText("Proposal type"), { target: { value: "skillCreate" } });
        await evidence();
        fireEvent.click(screen.getByRole("button", { name: "Prepare proposal" }));
        expect(screen.getByRole("alert")).toHaveTextContent("Preview this selected complete bundle");
        expect(api.prepareLearningProposal).not.toHaveBeenCalled();
    });
    it("complete skill patch requires and preserves an explicitly selected saved baseline", async () => {
        const api = await skillForm();
        fireEvent.change(screen.getByLabelText("Proposal type"), { target: { value: "skillPatch" } });
        await previewFile(file("patch.json"));
        fireEvent.click(screen.getByRole("button", { name: "Prepare proposal" }));
        expect(screen.getByRole("alert")).toHaveTextContent("Choose the exact saved skill version");
        const baseline = { ...skills.reference, bundleHash: "b".repeat(64) };
        const savedPage = skills.page(true);
        savedPage.projectId = f.project.id;
        savedPage.items[0] = {
            ...savedPage.items[0], reference: baseline, importSource: { ...savedPage.items[0].importSource, commandId: `skill-registry:${f.project.id}:${f.id(60)}` }
        };
        api.readLearningData.mockImplementationOnce(async (r) => f.readView(r.identity, { kind: "sourcesSkills", value: savedPage }));
        fireEvent.click(screen.getByRole("button", { name: "Load skill evidence" }));
        fireEvent.click(await screen.findByRole("button", { name: "Use as patch baseline" }));
        fireEvent.click(screen.getByRole("button", { name: "Prepare proposal" }));
        await screen.findByRole("region", { name: "Prepared learning proposal" });
        expect(api.prepareLearningProposal.mock.calls[0][0].draft.content).toMatchObject({
            kind: "skillPatch", baseline, reference: skills.reference
        });
    });
    it("receipt-only recovery resolves a never-settling save without inventing native worker completion", async () => {
        const { api, owner, request, preview } = await waitingSave();
        const prior = f.running(request);
        api.getLearningStageStatus.mockResolvedValue(prior);
        owner.recoverStage(false);
        await waitFor(() => expect(owner.save?.view).toEqual(prior));
        api.getLearningStageLookup.mockResolvedValue({
            request, operation: null, receipt: f.receipt(request, preview)
        });
        owner.recoverStage(true);
        await waitFor(() => expect(owner.save?.receiptOnly).toBe(true));
        expect(owner.save?.view).toEqual(prior);
        expect(owner.save?.view?.inFlight).toBe(true);
        expect(owner.save?.originalAwaiting).toBe(false);
        expect(owner.saveUnresolved).toBe(false);
        expect(owner.prepared).toBeNull();
        render(<LearningProposals {...props(api)}/>);
        expect(screen.getByText("The saved proposal was recovered. This reply did not include current worker status.")).toBeInTheDocument();
        expect(screen.queryByText("The original save is still running. Navigation does not cancel it.")).not.toBeInTheDocument();
        expect(screen.getByRole("button", { name: "Retry this same save" })).toBeDisabled();
        fireEvent.click(screen.getByRole("button", { name: "Finish recovery" }));
        expect(owner.save).toBeNull();
        expect(api.stageLearningProposal).toHaveBeenCalledTimes(1);
    });
    it("late original success after receipt-only recovery cannot consume a newer preparation", async () => {
        const { api, owner, request, preview, initial } = await waitingSave();
        api.getLearningStageLookup.mockResolvedValue({
            request, operation: null, receipt: f.receipt(request, preview)
        });
        owner.recoverStage(true);
        await waitFor(() => expect(owner.save?.receiptOnly).toBe(true));
        const draft = f.draft();
        draft.proposalId = f.id(301);
        api.prepareLearningProposal.mockImplementationOnce(async (r) => {
            const view = f.preview(r.draft, r.identity.token);
            view.previewId = f.id(302);
            return f.readView(r.identity, { kind: "prepare", value: view });
        });
        owner.newRead({
            kind: "prepare", draft, bundlePreviewId: null
        }, f.project);
        await settleRead(owner);
        const next = owner.prepared;
        expect(next?.view.previewId).toBe(f.id(302));
        initial.resolve(f.saved(request, preview));
        await act(async () => {
            await initial.promise;
        });
        expect(owner.prepared).toBe(next);
        expect(owner.save?.receiptOnly).toBe(true);
        expect(owner.save?.view).toBeNull();
        expect(owner.save?.receipt?.request).toEqual(request);
    });
    it("late original and status errors after receipt-only recovery cannot regress a newer preparation", async () => {
        const { api, owner, request, preview, initial } = await waitingSave();
        const status = f.deferred<LearningStageView | null>();
        api.getLearningStageStatus.mockReturnValueOnce(status.promise);
        api.getLearningStageLookup.mockResolvedValue({
            request, operation: null, receipt: f.receipt(request, preview)
        });
        owner.recoverStage(false);
        owner.recoverStage(true);
        await waitFor(() => expect(owner.save?.receiptOnly).toBe(true));
        const draft = f.draft();
        draft.proposalId = f.id(303);
        api.prepareLearningProposal.mockImplementationOnce(async (r) => {
            const view = f.preview(r.draft, r.identity.token);
            view.previewId = f.id(304);
            return f.readView(r.identity, { kind: "prepare", value: view });
        });
        owner.newRead({
            kind: "prepare", draft, bundlePreviewId: null
        }, f.project);
        await settleRead(owner);
        const next = owner.prepared;
        await act(async () => {
            initial.reject(new Error("late original"));
            status.reject(new Error("late status"));
            await Promise.resolve();
        });
        expect(owner.prepared).toBe(next);
        expect(owner.save?.error).toBeNull();
        expect(owner.save?.status.busy).toBe(false);
        expect(owner.save?.lookup.busy).toBe(false);
        expect(owner.read?.busy).toBe(false);
    });
    it("browser mode keeps all proposal reads and writes unavailable", () => {
        const api = { ...f.apiFixture(), transport: "browser-preview" as const };
        render(<LearningProposals {...props()} api={api}/>);
        expect(screen.getByRole("button", { name: "New learning proposal" })).toBeDisabled();
        expect(screen.getByRole("button", { name: "Load staged proposals" })).toBeDisabled();
        expect(api.reserveLearningRead).not.toHaveBeenCalled();
        expect(api.stageLearningProposal).not.toHaveBeenCalled();
    });
});

describe("Learning proposal identity and dismissal focus", () => {
    it.each(["inspect", "history", "recover"])("distinguishes same-version proposals and routes %s to the selected original receipt", async action => {
        const api = f.apiFixture(), owner = learningOwner(api);
        const first = f.receipt(), otherDraft = f.draft();
        otherDraft.proposalId = f.id(401);
        const otherPreview = f.preview(otherDraft), second = f.receipt(f.request(otherPreview), otherPreview);
        api.readLearningData.mockReturnValue(new Promise(() => {}));
        api.readLearningData.mockImplementationOnce(async request => f.readView(request.identity, {
            kind: "list", value: {
                projectId: f.project.id,
                items: [first, second].map(receipt => ({ proposalId: receipt.request.reference.proposalId, receipt, issue: null })),
                nextCursor: null, nonAtomic: true
            }
        }));
        api.getLearningStageLookup.mockReturnValue(new Promise(() => {}));
        render(<LearningProposals {...props(api)}/>);
        fireEvent.click(screen.getByRole("button", { name: "Load staged proposals" }));
        await settleRead(owner);
        for (const receipt of [first, second]) {
            const id = receipt.request.reference.proposalId;
            expect(screen.getByText(`Proposal ${id} · Version 1`)).toBeVisible();
            expect(screen.getByRole("button", { name: `Inspect proposal ${id}, version 1` })).toBeEnabled();
            expect(screen.getByRole("button", { name: `Version history for proposal ${id}, version 1` })).toBeEnabled();
            expect(screen.getByRole("button", { name: `Recover saved receipt for proposal ${id}, version 1` })).toBeEnabled();
        }
        const id = second.request.reference.proposalId;
        const label = action === "inspect" ? `Inspect proposal ${id}, version 1` : action === "history" ? `Version history for proposal ${id}, version 1` : `Recover saved receipt for proposal ${id}, version 1`;
        fireEvent.click(screen.getByRole("button", { name: label }));
        if (action === "recover") {
            await waitFor(() => expect(api.getLearningStageLookup).toHaveBeenCalledWith(second.request));
            expect(owner.save?.receipt).toEqual(second);
        }
        else {
            const query = action === "inspect" ? { kind: "inspect", request: second.request.reference } : {
                kind: "history", request: { projectId: f.project.id, proposalId: id, before: null, limit: 16 }
            };
            await waitFor(() => expect(api.readLearningData).toHaveBeenLastCalledWith(expect.objectContaining({ query })));
        }
        expect(api.prepareLearningProposal).not.toHaveBeenCalled();
        expect(api.stageLearningProposal).not.toHaveBeenCalled();
    });
    it("distinguishes original versions in history without inventing proposal titles", async () => {
        const api = f.apiFixture(), owner = learningOwner(api), first = f.receipt(), draft = f.draft();
        draft.expectedVersion = 1;
        draft.previous = first.request.reference;
        const preview = f.preview(draft), second = f.receipt(f.request(preview), preview);
        const query = { kind: "history" as const, request: { projectId: f.project.id, proposalId: draft.proposalId, before: null, limit: 16 } };
        api.readLearningData.mockReturnValue(new Promise(() => {}));
        api.readLearningData.mockImplementationOnce(async request => f.readView(request.identity, {
            kind: "history", value: {
                projectId: f.project.id, proposalId: draft.proposalId, items: [second, first], nextBefore: null
            }
        }));
        owner.newRead({ kind: "data", query }, f.project);
        await settleRead(owner);
        render(<LearningProposals {...props(api)}/>);
        for (const version of [1, 2]) {
            expect(screen.getByText(`Proposal ${draft.proposalId} · Version ${version}`)).toBeVisible();
            expect(screen.getByRole("button", { name: `Recover saved receipt for proposal ${draft.proposalId}, version ${version}` })).toBeEnabled();
        }
        expect(screen.queryByText(draft.title)).not.toBeInTheDocument();
        fireEvent.click(screen.getByRole("button", { name: `Inspect proposal ${draft.proposalId}, version 1` }));
        await waitFor(() => expect(api.readLearningData).toHaveBeenLastCalledWith(expect.objectContaining({ query: { kind: "inspect", request: first.request.reference } })));
        expect(api.prepareLearningProposal).not.toHaveBeenCalled();
    });
    it("returns focused Finish recovery to the stable learning heading after exact saved evidence", async () => {
        const { api, owner } = await prepared();
        owner.stage(f.project);
        await waitFor(() => expect(owner.save?.receipt).not.toBeNull());
        render(<LearningProposals {...props(api)}/>);
        const button = screen.getByRole("button", { name: "Finish recovery" });
        button.focus();
        expect(button).toHaveFocus();
        fireEvent.click(button);
        expect(owner.save).toBeNull();
        expect(screen.queryByRole("region", { name: "Learning save" })).not.toBeInTheDocument();
        expect(screen.getByRole("heading", { name: "Learning proposals", level: 2 })).toHaveFocus();
        expect(api.stageLearningProposal).toHaveBeenCalledTimes(1);
    });
    it("returns focused Discard unstarted read to the stable learning heading without dispatch", () => {
        const api = f.apiFixture(), owner = learningOwner(api);
        api.reserveLearningRead.mockReturnValueOnce(new Promise(() => {}));
        owner.newRead(listPlan(), f.project);
        render(<LearningProposals {...props(api)}/>);
        const button = screen.getByRole("button", { name: "Discard unstarted read" });
        button.focus();
        expect(button).toHaveFocus();
        fireEvent.click(button);
        expect(owner.read).toBeNull();
        expect(screen.queryByRole("region", { name: "Learning read" })).not.toBeInTheDocument();
        expect(screen.getByRole("heading", { name: "Learning proposals", level: 2 })).toHaveFocus();
        expect(api.readLearningData).not.toHaveBeenCalled();
    });
    it("keeps focus on Finish when the owner refuses removal after the button rendered", async () => {
        const { api, owner } = await prepared();
        owner.stage(f.project);
        await waitFor(() => expect(owner.save?.receipt).not.toBeNull());
        render(<LearningProposals {...props(api)}/>);
        const button = screen.getByRole("button", { name: "Finish recovery" }), original = owner.save;
        const refusal = vi.spyOn(owner, "finishSave").mockImplementationOnce(() => {});
        button.focus();
        fireEvent.click(button);
        expect(refusal).toHaveBeenCalledOnce();
        expect(owner.save).toBe(original);
        expect(button).toHaveFocus();
        expect(screen.getByRole("region", { name: "Learning save" })).toBeInTheDocument();
    });
    it("keeps focus on Discard when the owner refuses removal after the button rendered", () => {
        const api = f.apiFixture(), owner = learningOwner(api);
        api.reserveLearningRead.mockReturnValueOnce(new Promise(() => {}));
        owner.newRead(listPlan(), f.project);
        render(<LearningProposals {...props(api)}/>);
        const button = screen.getByRole("button", { name: "Discard unstarted read" }), original = owner.read;
        const refusal = vi.spyOn(owner, "discardUnstarted").mockImplementationOnce(() => {});
        button.focus();
        fireEvent.click(button);
        expect(refusal).toHaveBeenCalledOnce();
        expect(owner.read).toBe(original);
        expect(button).toHaveFocus();
        expect(screen.getByRole("region", { name: "Learning read" })).toBeInTheDocument();
    });
    it("preserves keyboard focus while background receipt recovery updates the save", async () => {
        const { api, owner, request, preview } = await waitingSave();
        render(<LearningProposals {...props(api)}/>);
        const button = screen.getByRole("button", { name: "Recover save status" });
        button.focus();
        api.getLearningStageLookup.mockResolvedValue({ request, operation: null, receipt: f.receipt(request, preview) });
        act(() => owner.recoverStage(true));
        await waitFor(() => expect(owner.save?.receiptOnly).toBe(true));
        expect(button).toHaveFocus();
        expect(screen.getByRole("region", { name: "Learning save" })).toBeInTheDocument();
    });
});
