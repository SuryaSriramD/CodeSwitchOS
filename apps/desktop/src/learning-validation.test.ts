import { describe, expect, it } from "vitest";
import type { LearningInspection, LearningReadIdentity } from "@codeswitchos/shared";
import { learningReadDigest, validateLearningDraft, validateLearningLookup, validateLearningPreview, validateLearningRead, validateLearningReceipt, validateLearningStage, validateLearningToken } from "./learning-validation";
import * as f from "./learning-test-fixtures";
const inspection = (): LearningInspection => ({
    receipt: f.receipt(), candidate: f.preview().candidate, candidateBytes: "intact", proposedBundleBytes: null, evidence: f.preview().candidate.evidence.map(e => ({ evidence: e, availability: "intact" })), baseline: null, historicalDataOnly: true, ...f.inert
});
async function inspect(value: LearningInspection) {
    const query = { kind: "inspect" as const, request: value.receipt.request.reference }, plan = { kind: "data" as const, query };
    const identity: LearningReadIdentity = {
        token: f.token(), kind: "data", requestDigest: await learningReadDigest(plan)
    };
    return validateLearningRead(f.readView(identity, { kind: "inspect", value }), identity, plan);
}
describe("Learning strict original-data validation", () => {
    it("accepts the exact User draft and canonical prepared metadata", async () => {
        expect(validateLearningDraft(f.draft())).toEqual(f.draft());
        await expect(validateLearningPreview(f.preview(), f.draft(), f.token())).resolves.toEqual(f.preview());
    });
    it("rejects invented author and authority fields in a draft", () => {
        expect(() => validateLearningDraft({ ...f.draft(), author: "supervisor" })).toThrow();
        expect(() => validateLearningDraft({ ...f.draft(), evaluationAvailable: true })).toThrow();
    });
    it("requires every nullable draft field and exact original evidence keys", () => {
        const d = structuredClone(f.draft()) as unknown as Record<string, unknown>;
        delete d.previous;
        expect(() => validateLearningDraft(d)).toThrow();
        const bad = structuredClone(f.draft());
        bad.evidence = [{ kind: "importedHistorySection", pin: { ...f.draft().evidence[0], rawHash: "a".repeat(64) } } as never];
        expect(() => validateLearningDraft(bad)).toThrow();
    });
    it("rejects duplicate evidence, overlong memory and out-of-range confidence", () => {
        const d = f.draft();
        expect(() => validateLearningDraft({ ...d, evidence: [d.evidence[0], d.evidence[0]] })).toThrow();
        expect(() => validateLearningDraft({ ...d, content: { kind: "memoryAdd", text: "x".repeat(16385) } })).toThrow();
        expect(() => validateLearningDraft({ ...d, confidenceBasisPoints: 10001 })).toThrow();
    });
    it("rejects modified candidate bytes without a matching domain digest", async () => {
        const p = f.preview();
        p.candidate.title = "Other candidate";
        await expect(validateLearningPreview(p, f.draft(), f.token())).rejects.toThrow();
    });
    it("binds full prepared content and evidence to the explicit original draft", async () => {
        const d = f.draft();
        d.rationale = "Different but valid rationale";
        await expect(validateLearningPreview(f.preview(d), f.draft(), f.token())).rejects.toThrow();
    });
    it("rejects a different fresh core author even with recomputed valid hashes", async () => {
        const d = f.draft(), c = f.candidate();
        c.author.coreInstance = f.id(90);
        await expect(validateLearningPreview(f.preview(d, f.token(), c), d, f.token())).rejects.toThrow();
    });
    it("rejects a different fresh author generation even with recomputed valid hashes", async () => {
        const d = f.draft(), c = f.candidate();
        c.author.coreGeneration++;
        await expect(validateLearningPreview(f.preview(d, f.token(), c), d, f.token())).rejects.toThrow();
    });
    it("accepts historical candidate authorship from its original generation", async () => {
        const d = f.draft(), c = f.candidate();
        c.author.coreGeneration = 88;
        const p = f.preview(d, f.token(), c), r = f.request(p), v = inspection();
        v.candidate = c;
        v.receipt = f.receipt(r, p);
        await expect(inspect(v)).resolves.toMatchObject({ phase: "complete" });
    });
    it("rejects a memory receipt spuriously claiming a proposed bundle", async () => {
        const v = inspection();
        v.receipt.proposedBundle = { hash: "a".repeat(64), size: 10 };
        v.proposedBundleBytes = "intact";
        await expect(inspect(v)).rejects.toThrow();
    });
    it("rejects candidate and receipt predecessor digest mismatch", async () => {
        const d = f.draft();
        d.expectedVersion = 1;
        d.previous = f.preview().reference;
        const p = f.preview(d), r = f.request(p), v = inspection();
        v.candidate = p.candidate;
        v.receipt = f.receipt(r, p);
        v.receipt.previous = { ...d.previous, candidateDigest: "f".repeat(64) };
        await expect(inspect(v)).rejects.toThrow();
    });
    it("keeps intact candidate and unavailable original evidence distinct", async () => {
        const v = inspection();
        v.evidence[0].availability = "unavailable";
        await expect(inspect(v)).resolves.toMatchObject({ result: { value: { candidateBytes: "intact", evidence: [{ availability: "unavailable" }] } } });
    });
    it("requires no fabricated evidence details when candidate bytes are unavailable", async () => {
        const v = inspection();
        v.candidate = null;
        v.candidateBytes = "unavailable";
        await expect(inspect(v)).rejects.toThrow();
        v.evidence = [];
        await expect(inspect(v)).resolves.toMatchObject({ result: { value: { candidate: null } } });
    });
    it("rejects any positive execution or activation flag", () => {
        for (const key of Object.keys(f.inert))
            expect(() => validateLearningReceipt({ ...f.receipt(), [key]: true })).toThrow();
    });
    it("binds receipt metadata, previous version and bundle to the reviewed preview", () => {
        const r = f.receipt();
        r.metadata.hash = "f".repeat(64);
        expect(() => validateLearningReceipt(r, f.request(), f.preview())).toThrow();
    });
    it("rejects Save plus absence and unverified retry promises", () => {
        expect(() => validateLearningStage({ ...f.saved(), verifiedAbsent: true }, f.request())).toThrow();
        expect(() => validateLearningStage({ ...f.absent(), verifiedAbsent: false }, f.request())).toThrow();
    });
    it("rejects contradictory saved lookup absence", () => {
        expect(() => validateLearningLookup({
            request: f.request(), operation: f.saved(), receipt: null
        }, f.request())).toThrow();
    });
    it("rejects unsafe ticket integers, omitted token fields and relabeled reads", async () => {
        expect(() => validateLearningToken({ ...f.token(), ticket: Number.MAX_SAFE_INTEGER + 1 }, f.token().readId)).toThrow();
        const value = { ...f.token() } as Record<string, unknown>;
        delete value.coreGeneration;
        expect(() => validateLearningToken(value, f.token().readId)).toThrow();
        const plan = {
            kind: "data" as const, query: { kind: "list" as const, request: {
                    projectId: f.project.id, cursor: null, limit: 16
                } }
        }, identity = {
            token: f.token(), kind: "data" as const, requestDigest: await learningReadDigest(plan)
        };
        const v = f.readView(identity, null, "retired");
        v.identity = { ...identity, requestDigest: "f".repeat(64) };
        await expect(validateLearningRead(v, identity, plan)).rejects.toThrow();
    });
    it("rejects retired reads that claim cached data or running work", async () => {
        const plan = {
            kind: "data" as const, query: { kind: "list" as const, request: {
                    projectId: f.project.id, cursor: null, limit: 16
                } }
        }, identity = {
            token: f.token(), kind: "data" as const, requestDigest: await learningReadDigest(plan)
        }, v = f.readView(identity, null, "retired");
        v.inFlight = true;
        await expect(validateLearningRead(v, identity, plan)).rejects.toThrow();
    });
});
