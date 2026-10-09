/** Synthetic structural/controller fixtures only. Real Rust bytes live separately. */
import { createHash } from "node:crypto";
import { vi } from "vitest";
import type { LearningCandidate, LearningDraft, LearningPreview, LearningReadIdentity, LearningReadResult, LearningReadToken, LearningReadView, LearningReceipt, LearningStageView, StageLearningRequest } from "@codeswitchos/shared";
import { type LearningApiOwner } from "./learning-owner";
import * as history from "./project-history-test-fixtures";
import * as skills from "./skills-hub-test-fixtures";
export const id = (n: number) => `70000000-0000-4000-8000-${String(n).padStart(12, "0")}`;
export const sha = (s: string) => createHash("sha256").update(s).digest("hex");
export const project = {
    id: history.project.id, revision: 7, name: "Learning project"
};
export const scope = { expectedProjectId: project.id, expectedProjectRevision: project.revision };
export const inert = {
    inferenceAvailable: false, evaluationAvailable: false, promotionAvailable: false, active: false
} as const;
export const token = (readId = id(20), ticket = 1): LearningReadToken => ({
    brokerInstance: id(21), coreInstance: id(22), coreGeneration: 1, ticket, readId
});
export function draft(): LearningDraft {
    return {
        scope, proposalId: id(1), expectedVersion: 0, previous: null, title: "Build prerequisite", rationale: "Keep this original imported note for later evaluation.", confidenceBasisPoints: 6400, risk: "medium", content: { kind: "memoryAdd", text: "Confirm the generated manifest before the build." }, evidence: [{ kind: "importedHistorySection", pin: history.section.pin }]
    };
}
export function candidate(d = draft(), t = token()): LearningCandidate {
    return {
        projectId: d.scope.expectedProjectId, proposalId: d.proposalId, version: d.expectedVersion + 1, previous: d.previous, title: d.title, rationale: d.rationale, confidenceBasisPoints: d.confidenceBasisPoints, risk: d.risk, content: d.content, evidence: d.evidence.map(e => e.kind === "nativeObservation" ? {
            kind: e.kind, observation: { format: 1, projectId: d.scope.expectedProjectId, lifecycleGeneration: 0, pin: e.pin, context: '{"syntheticFixture":true,"executionAvailable":false}', contextDigest: sha('{"syntheticFixture":true,"executionAvailable":false}'), omissions: ["Synthetic UI fixture, no native authority."], executionAvailable: false }
        } : e.kind === "skillVersion" ? {
            kind: e.kind, reference: e.reference, blob: { hash: sha("saved skill"), size: 11 }, import_source: {
                commandId: `skill-registry:${project.id}:${id(9)}`, eventId: id(10), eventSequence: 9, revision: 1
            }
        } : {
            kind: e.kind, pin: {
                conversationId: e.pin.conversationId, rawHash: e.pin.rawHash, sectionIndex: e.pin.sectionIndex, sectionHash: e.pin.sectionHash
            }, blob: { hash: e.pin.rawHash, size: Buffer.byteLength(history.content) }, import_source: history.source(), section_event_id: history.section.eventId, section_event_sequence: 12, byte_start: 0, byte_end: Buffer.byteLength(history.content)
        }), baseline: d.content.kind === "skillPatch" ? {
            kind: "skillVersion", reference: d.content.baseline, blob: { hash: sha("baseline"), size: 8 }, import_source: {
                commandId: `skill-registry:${project.id}:${id(9)}`, eventId: id(10), eventSequence: 9, revision: 1
            }
        } : null, proposedBundle: d.content.kind === "memoryAdd" ? null : { hash: sha("proposed skill"), size: 14 }, author: {
            kind: "user", coreInstance: t.coreInstance, coreGeneration: t.coreGeneration
        }, state: "stagedUnevaluated"
    };
}
export function preview(d = draft(), t = token(), c = candidate(d, t)): LearningPreview {
    const json = JSON.stringify(c);
    return {
        previewId: id(2), reference: {
            projectId: c.projectId, proposalId: c.proposalId, version: c.version, candidateDigest: sha(`CodeSwitchOS/learning-candidate/v1\0${json}`)
        }, candidate: c, metadata: { hash: sha(json), size: Buffer.byteLength(json) }, ...inert
    };
}
export function request(p = preview()): StageLearningRequest {
    return {
        commandId: id(3), scope, previewId: p.previewId, reference: p.reference, expectedVersion: p.reference.version - 1
    };
}
export function receipt(r = request(), p = preview()): LearningReceipt {
    return {
        request: r, source: {
            commandId: `learning-command:${r.reference.projectId}:${r.reference.proposalId}:${r.commandId}`, eventId: id(4), eventSequence: 20, revision: r.reference.version
        }, metadata: p.metadata, proposedBundle: p.candidate.proposedBundle, previous: p.candidate.previous, duplicate: false, state: "stagedUnevaluated", ...inert
    };
}
export function saved(r = request(), p = preview(), revision = 3): LearningStageView {
    return {
        request: r, revision, phase: "saved", inFlight: false, workerEntered: true, previewRetained: false, retryAvailable: false, verifiedAbsent: false, receipt: receipt(r, p)
    };
}
export function running(r = request(), revision = 2): LearningStageView {
    return {
        request: r, revision, phase: "saving", inFlight: true, workerEntered: true, previewRetained: true, retryAvailable: false, verifiedAbsent: false, receipt: null
    };
}
export function absent(r = request(), revision = 4): LearningStageView {
    return {
        request: r, revision, phase: "unconfirmed", inFlight: false, workerEntered: true, previewRetained: true, retryAvailable: true, verifiedAbsent: true, receipt: null
    };
}
export function readView(identity: LearningReadIdentity, result: LearningReadResult | null = null, phase: LearningReadView["phase"] = result ? "complete" : "running"): LearningReadView {
    return {
        identity, revision: phase === "running" ? 1 : phase === "retired" ? 3 : 2, phase, inFlight: phase === "running", result, errorCode: phase === "failed" || phase === "retired" ? "unavailable" : null
    };
}
export function deferred<T>() {
    let resolve!: (value: T) => void;
    let reject!: (value: unknown) => void;
    const promise = new Promise<T>((yes, no) => {
        resolve = yes;
        reject = no;
    });
    return {
        promise, resolve, reject
    };
}
export function apiFixture() {
    let ticket = 0, reservation: LearningReadToken | null = null;
    const reads = new Map<string, LearningReadView>(), previews = new Map<string, LearningPreview>(), saves = new Map<string, LearningStageView>();
    const complete = (identity: LearningReadIdentity, result: LearningReadResult) => {
        const v = readView(identity, result);
        reads.set(identity.token.readId, v);
        return v;
    };
    const api = {
        transport: "native" as const,
        reserveLearningRead: vi.fn<LearningApiOwner["reserveLearningRead"]>(async (r: {
            readId: string;
        }) => {
            reservation = token(r.readId, ++ticket);
            return reservation;
        }),
        getLearningReadReservation: vi.fn<LearningApiOwner["getLearningReadReservation"]>(async (r: {
            readId: string;
        }) => reservation?.readId === r.readId ? reservation : null),
        previewLearningBundle: vi.fn<LearningApiOwner["previewLearningBundle"]>(async (r: Parameters<LearningApiOwner["previewLearningBundle"]>[0]) => complete(r.identity, { kind: "bundle", value: skills.preview({ scope: r.scope, content: r.content }) })),
        prepareLearningProposal: vi.fn<LearningApiOwner["prepareLearningProposal"]>(async (r: Parameters<LearningApiOwner["prepareLearningProposal"]>[0]) => {
            const p = preview(r.draft, r.identity.token);
            previews.set(p.previewId, p);
            return complete(r.identity, { kind: "prepare", value: p });
        }),
        readLearningData: vi.fn<LearningApiOwner["readLearningData"]>(async (r: Parameters<LearningApiOwner["readLearningData"]>[0]) => {
            const q = r.query;
            if (q.kind === "sourcesHistory")
                return complete(r.identity, { kind: q.kind, value: history.page(true) });
            if (q.kind === "sourceSections")
                return complete(r.identity, {
                    kind: q.kind, value: {
                        projectId: project.id, projectRevision: 7, historyRevision: 1, conversation: history.conversation, sections: [history.section], nextAfter: null, executionAvailable: false
                    }
                });
            if (q.kind === "sourcesSkills") {
                const p = skills.page();
                p.projectId = q.request.scope.expectedProjectId;
                for (const item of p.items)
                    item.importSource.commandId = `skill-registry:${p.projectId}:${id(50)}`;
                return complete(r.identity, { kind: q.kind, value: p });
            }
            if (q.kind === "list")
                return complete(r.identity, { kind: q.kind, value: {
                        projectId: q.request.projectId, items: [], nextCursor: null, nonAtomic: true
                    } });
            throw new Error("Explicit fixture reply required.");
        }),
        getLearningReadStatus: vi.fn<LearningApiOwner["getLearningReadStatus"]>(async (r: LearningReadIdentity) => reads.get(r.token.readId) ?? null),
        stageLearningProposal: vi.fn<LearningApiOwner["stageLearningProposal"]>(async (r: StageLearningRequest) => {
            const p = previews.get(r.previewId) ?? preview();
            const v = saved(r, p);
            saves.set(r.commandId, v);
            return v;
        }),
        getLearningStageStatus: vi.fn<LearningApiOwner["getLearningStageStatus"]>(async (r: StageLearningRequest) => saves.get(r.commandId) ?? null),
        getLearningStageLookup: vi.fn<LearningApiOwner["getLearningStageLookup"]>(async (r: StageLearningRequest) => ({
            request: r, operation: saves.get(r.commandId) ?? null, receipt: saves.get(r.commandId)?.receipt ?? null
        })),
    };
    return api;
}
