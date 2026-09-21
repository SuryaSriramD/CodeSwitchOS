import { createElement } from "react";
import { readFileSync } from "node:fs";
import { createHash } from "node:crypto";
import { resolve } from "node:path";
import { render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import type { LearningDataQuery, LearningDraft, LearningPrepareRequest, LearningPreview, LearningReadView, LearningStageLookup, LearningStageView, StageLearningRequest } from "@codeswitchos/shared";
import { LearningProposals } from "./LearningProposals";
import { learningOwner } from "./learning-owner";
import { apiFixture } from "./learning-test-fixtures";
import { learningReadDigest, validateLearningLookup, validateLearningPreview, validateLearningRead, validateLearningStage } from "./learning-validation";
// Original Rust serde bytes from the encrypted native fixture, copied unchanged.
// This fixture establishes wire compatibility, not evaluation or promotion authority.
interface Wire {
    schemaVersion: number;
    provenance: {
        kind: string;
        temporaryCheckout: boolean;
        providerCalls: boolean;
        evaluationAvailable: boolean;
        promotionAvailable: boolean;
    };
    draft: LearningDraft;
    prepareRequest: LearningPrepareRequest;
    prepareView: LearningReadView;
    preview: LearningPreview;
    request: StageLearningRequest;
    saved: LearningStageView;
    lookup: LearningStageLookup;
    listQuery: LearningDataQuery;
    list: LearningReadView;
    historyQuery: LearningDataQuery;
    history: LearningReadView;
    inspectQuery: LearningDataQuery;
    inspection: LearningReadView;
    historySourceQuery: LearningDataQuery;
    historySources: LearningReadView;
    sectionQuery: LearningDataQuery;
    sections: LearningReadView;
    skillQuery: LearningDataQuery;
    skills: LearningReadView;
    olderQuery: LearningDataQuery;
    older: LearningReadView;
    missingBundleQuery: LearningDataQuery;
    missingBundle: LearningReadView;
    missingEvidence: LearningReadView;
    missingCandidate: LearningReadView;
    patchDraft: LearningDraft;
    patchPreview: LearningPreview;
    patchRequest: StageLearningRequest;
    patchSaved: LearningStageView;
    createDraft: LearningDraft;
    createPreview: LearningPreview;
    createRequest: StageLearningRequest;
    createSaved: LearningStageView;
    revisionDraft: LearningDraft;
    revisedPreview: LearningPreview;
    revisedSaved: LearningStageView;
    historicalAfterNavigation: LearningStageLookup;
}
function original(): Wire {
    const bytes = readFileSync(resolve(process.cwd(), "src-tauri/fixtures/learning-native-wire.json"));
    expect(createHash("sha256").update(bytes).digest("hex")).toBe("cddaa463d56afd88fec1a48b0071f1076fd56124db6f888b0b8c6aa9f0fe165f");
    const value = JSON.parse(bytes.toString("utf8")) as Wire;
    expect(value.schemaVersion).toBe(1);
    expect(value.provenance).toEqual({
        kind: "actualEncryptedUserSubmission", temporaryCheckout: true, providerCalls: false, evaluationAvailable: false, promotionAvailable: false
    });
    return value;
}
async function read(view: LearningReadView, query: LearningDataQuery) {
    const plan = { kind: "data" as const, query };
    expect(view.identity.requestDigest).toBe(await learningReadDigest(plan));
    return validateLearningRead(view, view.identity, plan);
}
describe("Learning original encrypted Rust wire", () => {
    it("authenticates actual memory, complete skill create, patch and revision candidates and ACKs", async () => {
        const w = original(), token = w.prepareRequest.identity.token;
        await expect(validateLearningRead(w.prepareView, w.prepareRequest.identity, {
            kind: "prepare", draft: w.draft, bundlePreviewId: null
        })).resolves.toEqual(w.prepareView);
        for (const [draft, preview, saved] of [[w.draft, w.preview, w.saved], [w.patchDraft, w.patchPreview, w.patchSaved], [w.createDraft, w.createPreview, w.createSaved], [w.revisionDraft, w.revisedPreview, w.revisedSaved]] as const) {
            await expect(validateLearningPreview(preview, draft, token)).resolves.toEqual(preview);
            expect(validateLearningStage(saved, saved.request, preview)).toEqual(saved);
        }
        expect(validateLearningLookup(w.lookup, w.request, w.preview)).toEqual(w.lookup);
        expect(w.patchDraft.content.kind).toBe("skillPatch");
        expect(w.createDraft.content.kind).toBe("skillCreate");
        expect(w.revisedSaved.receipt?.previous).toEqual(w.request.reference);
    });
    it("consumes original bounded source, list and version pages with their exact read digests", async () => {
        const w = original();
        for (const [view, query] of [[w.list, w.listQuery], [w.history, w.historyQuery], [w.inspection, w.inspectQuery], [w.historySources, w.historySourceQuery], [w.sections, w.sectionQuery], [w.skills, w.skillQuery], [w.older, w.olderQuery]] as const)
            await expect(read(view, query)).resolves.toEqual(view);
        expect(w.skills.result?.kind).toBe("sourcesSkills");
        expect(w.older.result?.kind).toBe("history");
    });
    it("preserves original missing evidence, bundle and candidate distinctions without inventing bytes", async () => {
        const w = original();
        await expect(read(w.missingEvidence, w.inspectQuery)).resolves.toMatchObject({ result: { value: { candidateBytes: "intact", evidence: [{ availability: "unavailable" }] } } });
        await expect(read(w.missingBundle, w.missingBundleQuery)).resolves.toMatchObject({ result: { value: { candidateBytes: "intact", proposedBundleBytes: "unavailable" } } });
        await expect(read(w.missingCandidate, w.inspectQuery)).resolves.toMatchObject({ result: { value: {
                    candidateBytes: "unavailable", candidate: null, evidence: []
                } } });
        const altered = structuredClone(w.inspection);
        if (altered.result?.kind !== "inspect")
            throw new Error("Expected actual inspection");
        altered.result.value.receipt.proposedBundle = { hash: "f".repeat(64), size: 1 };
        await expect(read(altered, w.inspectQuery)).rejects.toThrow();
    });
    it("renders the original recovered staged receipt after navigation without rebuilding a prepared owner", async () => {
        const w = original(), api = apiFixture(), owner = learningOwner(api);
        expect(validateLearningLookup(w.historicalAfterNavigation, w.request)).toEqual(w.historicalAfterNavigation);
        api.getLearningStageLookup.mockResolvedValue(w.historicalAfterNavigation);
        const origin = {
            id: w.request.reference.projectId, revision: w.request.scope.expectedProjectRevision, name: "Original encrypted fixture project"
        };
        owner.recoverHistorical(w.saved.receipt!, origin);
        render(createElement(LearningProposals, {
            api, projectId: "90000000-0000-4000-8000-000000000001", projectRevision: 1, projectName: "Different selected project"
        }));
        await waitFor(() => expect(owner.save?.lookup.busy).toBe(false));
        expect(screen.getByRole("heading", { name: "Save for Original encrypted fixture project" })).toBeInTheDocument();
        expect(screen.getByText(/Staged · Unevaluated · Version 1/)).toBeInTheDocument();
        expect(screen.queryByRole("button", { name: "Stage this proposal" })).not.toBeInTheDocument();
        expect(api.stageLearningProposal).not.toHaveBeenCalled();
        expect(owner.prepared).toBeNull();
    });
});
