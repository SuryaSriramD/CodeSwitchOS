import { validateCheckpointReference } from "./checkpoint-search-validation";
import { validateFileEvidenceReference } from "./file-evidence-validation";
import { validateNativeCheckEvidenceReference } from "./native-check-evidence-validation";
import { validateNativeProcessEvidenceReference } from "./native-process-evidence-validation";
import type { LearningNativePin, LearningNativeObservation, LearningBlob, LearningCandidate, LearningCandidateRef, LearningContent, LearningDataQuery, LearningDraft, LearningEvidence, LearningEvidenceRequest, LearningInspection, LearningListPage, LearningPreview, LearningProcedure, LearningReadIdentity, LearningReadResult, LearningReadToken, LearningReadView, LearningReceipt, LearningScope, LearningStageLookup, LearningStageView, LearningVersionPage, StageLearningRequest, SkillScope } from "@codeswitchos/shared";
import { same, stable, skillRef, validateSkillPage, validateSkillPreview } from "./skills-hub-validation";
import { skillSha256 } from "./skills-hub-file";
import { validateHistoryPage, validateHistoryRead, validateHistoryPin } from "./project-history-validation";
export { same as sameLearning };
const fail = (): never => {
    throw new Error("The Learning response could not be verified. Recover this same request.");
};
const requireValue = (v: unknown): void => {
    if (!v)
        fail();
};
const bytes = (s: string) => new TextEncoder().encode(s).length;
function obj(v: unknown, keys: string): Record<string, unknown> {
    if (!v || typeof v !== "object" || Array.isArray(v))
        return fail();
    const o = v as Record<string, unknown>, ks = keys.split(" ");
    if (Object.keys(o).length !== ks.length || ks.some(k => !Object.hasOwn(o, k)))
        fail();
    return o;
}
function num(v: unknown, max = Number.MAX_SAFE_INTEGER, min = 0): number {
    return typeof v === "number" && Number.isSafeInteger(v) && v >= min && v <= max ? v : fail();
}
function text(v: unknown, max: number): string {
    return typeof v === "string" && v.trim().length > 0 && bytes(v) <= max && !/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f-\u009f]/u.test(v) ? v : fail();
}
function uuid(v: unknown): string {
    return typeof v === "string" && /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(v) && v !== "00000000-0000-0000-0000-000000000000" ? v : fail();
}
function hash(v: unknown): string {
    return typeof v === "string" && /^[a-f0-9]{64}$/.test(v) ? v : fail();
}
function flag(v: unknown): boolean {
    return typeof v === "boolean" ? v : fail();
}
function choice<T extends string>(v: unknown, values: readonly T[]): T {
    return typeof v === "string" && values.includes(v as T) ? v as T : fail();
}
function arr<T>(v: unknown, max: number, parse: (v: unknown) => T, min = 0): T[] {
    if (!Array.isArray(v) || v.length > max || v.length < min)
        return fail();
    return v.map(parse);
}
function unique<T>(v: T[]): T[] {
    requireValue(new Set(v.map(stable)).size === v.length);
    return v;
}
function inert(o: Record<string, unknown>) {
    requireValue(o.inferenceAvailable === false && o.evaluationAvailable === false && o.promotionAvailable === false && o.active === false);
    return {
        inferenceAvailable: false, evaluationAvailable: false, promotionAvailable: false, active: false
    } as const;
}
function bounded(v: unknown, max: number) {
    requireValue(bytes(JSON.stringify(v)) <= max);
}
function blob(v: unknown, max = 24 * 1024 * 1024): LearningBlob {
    const o = obj(v, "hash size");
    return { hash: hash(o.hash), size: num(o.size, max, 1) };
}
function scope(v: unknown): LearningScope {
    const o = obj(v, "expectedProjectId expectedProjectRevision");
    return {
        expectedProjectId: uuid(o.expectedProjectId), expectedProjectRevision: num(o.expectedProjectRevision, Number.MAX_SAFE_INTEGER, 1)
    };
}
export function learningRef(v: unknown): LearningCandidateRef {
    const o = obj(v, "projectId proposalId version candidateDigest");
    return {
        projectId: uuid(o.projectId), proposalId: uuid(o.proposalId), version: num(o.version, Number.MAX_SAFE_INTEGER, 1), candidateDigest: hash(o.candidateDigest)
    };
}
function previous(v: unknown, r: Pick<LearningCandidateRef, "projectId" | "proposalId" | "version">): LearningCandidateRef | null {
    if (r.version === 1) {
        requireValue(v === null);
        return null;
    }
    const p = learningRef(v);
    requireValue(p.projectId === r.projectId && p.proposalId === r.proposalId && p.version === r.version - 1);
    return p;
}
function procedure(v: unknown): LearningProcedure {
    const o = obj(v, "applicability preconditions inputs outputs steps verification failureHandling rollback");
    const list = (v: unknown) => arr(v, 32, x => text(x, 2048), 1);
    return {
        applicability: text(o.applicability, 4096), preconditions: list(o.preconditions), inputs: list(o.inputs), outputs: list(o.outputs), steps: list(o.steps), verification: list(o.verification), failureHandling: list(o.failureHandling), rollback: list(o.rollback)
    };
}
function content(v: unknown): LearningContent {
    const kind = (v as {
        kind?: unknown;
    })?.kind;
    if (kind === "memoryAdd") {
        const o = obj(v, "kind text");
        return { kind, text: text(o.text, 16384) };
    }
    if (kind === "skillCreate") {
        const o = obj(v, "kind reference procedure");
        return {
            kind, reference: skillRef(o.reference), procedure: procedure(o.procedure)
        };
    }
    if (kind === "skillPatch") {
        const o = obj(v, "kind baseline reference procedure"), baseline = skillRef(o.baseline), reference = skillRef(o.reference);
        requireValue(baseline.namespace === reference.namespace && baseline.name === reference.name && baseline.bundleHash !== reference.bundleHash);
        return {
            kind, baseline, reference, procedure: procedure(o.procedure)
        };
    }
    return fail();
}
function source(v: unknown, project: string, kind: "history" | "skill") {
    const o = obj(v, "commandId eventId eventSequence revision"), commandId = text(o.commandId, 256), prefix = kind === "history" ? `project-history:${project}:` : `skill-registry:${project}:`;
    requireValue(commandId.startsWith(prefix));
    uuid(commandId.slice(prefix.length));
    return {
        commandId, eventId: uuid(o.eventId), eventSequence: num(o.eventSequence, Number.MAX_SAFE_INTEGER, 1), revision: num(o.revision, Number.MAX_SAFE_INTEGER, 1)
    };
}
export function learningNativePin(v: unknown): LearningNativePin {
    const kind = (v as { kind?: unknown })?.kind;
    if (kind === "ordinaryChat") {
        const o = obj(v, "kind conversationId commandId eventId");
        return { kind, conversationId: uuid(o.conversationId), commandId: uuid(o.commandId), eventId: uuid(o.eventId) };
    }
    const o = obj(v, "kind reference");
    if (kind === "checkpoint") {
        const reference = validateCheckpointReference(o.reference);
        const count = BigInt(reference.headerSource.canonicalBodyBytes) + BigInt(reference.handoffSource?.canonicalBodyBytes ?? "0");
        requireValue(count > 0n && count <= 131072n);
        return { kind, reference };
    }
    if (kind === "file") return { kind, reference: validateFileEvidenceReference(o.reference) };
    if (kind === "check") return { kind, reference: validateNativeCheckEvidenceReference(o.reference) };
    if (kind === "process") return { kind, reference: validateNativeProcessEvidenceReference(o.reference) };
    return fail();
}
function nativeObservation(v: unknown, project: string): LearningNativeObservation {
    const o = obj(v, "format projectId lifecycleGeneration pin context contextDigest omissions executionAvailable");
    requireValue(o.format === 1 && uuid(o.projectId) === project && o.executionAvailable === false);
    const pin = learningNativePin(o.pin);
    requireValue(pin.kind === "ordinaryChat" || pin.reference.projectId === project);
    const context = text(o.context, 16 * 1024);
    const decoded: unknown = JSON.parse(context);
    requireValue(decoded !== null && typeof decoded === "object" && !Array.isArray(decoded) && (decoded as { executionAvailable?: unknown }).executionAvailable === false);
    return { format: 1, projectId: project, lifecycleGeneration: num(o.lifecycleGeneration), pin, context, contextDigest: hash(o.contextDigest), omissions: arr(o.omissions, 8, v => text(v, 2048)), executionAvailable: false };
}
export function evidenceRequest(v: unknown): LearningEvidenceRequest {
    const kind = (v as {
        kind?: unknown;
    })?.kind;
    if (kind === "nativeObservation") {
        const o = obj(v, "kind pin");
        return { kind, pin: learningNativePin(o.pin) };
    }
    if (kind === "importedHistorySection") {
        const o = obj(v, "kind pin");
        validateHistoryPin(o.pin as Parameters<typeof validateHistoryPin>[0]);
        const p = o.pin as Extract<LearningEvidenceRequest, {
            kind: "importedHistorySection";
        }>["pin"];
        return {
            kind, pin: {
                conversationId: p.conversationId, rawHash: p.rawHash, sectionIndex: p.sectionIndex, sectionHash: p.sectionHash
            }
        };
    }
    if (kind === "skillVersion") {
        const o = obj(v, "kind reference");
        return { kind, reference: skillRef(o.reference) };
    }
    return fail();
}
export function learningEvidencePin(e: LearningEvidence): LearningEvidenceRequest {
    if (e.kind === "nativeObservation") return { kind: e.kind, pin: e.observation.pin };
    return e.kind === "skillVersion" ? { kind: e.kind, reference: e.reference } : { kind: e.kind, pin: e.pin };
}
function evidence(v: unknown, project: string): LearningEvidence {
    const kind = (v as {
        kind?: unknown;
    })?.kind;
    if (kind === "nativeObservation") {
        const o = obj(v, "kind observation");
        return { kind, observation: nativeObservation(o.observation, project) };
    }
    if (kind === "skillVersion") {
        const o = obj(v, "kind reference blob import_source");
        return {
            kind, reference: skillRef(o.reference), blob: blob(o.blob), import_source: source(o.import_source, project, "skill")
        };
    }
    if (kind === "importedHistorySection") {
        const o = obj(v, "kind pin blob import_source section_event_id section_event_sequence byte_start byte_end"), r = evidenceRequest({ kind, pin: o.pin });
        if (r.kind !== kind)
            return fail();
        const b = blob(o.blob, 1048576), start = num(o.byte_start, b.size), end = num(o.byte_end, b.size, 1);
        requireValue(b.hash === r.pin.rawHash && start < end && end - start <= 16384);
        return {
            kind, pin: r.pin, blob: b, import_source: source(o.import_source, project, "history"), section_event_id: uuid(o.section_event_id), section_event_sequence: num(o.section_event_sequence, Number.MAX_SAFE_INTEGER, 1), byte_start: start, byte_end: end
        };
    }
    return fail();
}
export function validateLearningDraft(v: unknown): LearningDraft {
    const o = obj(v, "scope proposalId expectedVersion previous title rationale confidenceBasisPoints risk content evidence"), s = scope(o.scope), proposalId = uuid(o.proposalId), expectedVersion = num(o.expectedVersion, Number.MAX_SAFE_INTEGER - 1);
    const result: LearningDraft = {
        scope: s, proposalId, expectedVersion, previous: previous(o.previous, {
            projectId: s.expectedProjectId, proposalId, version: expectedVersion + 1
        }), title: text(o.title, 256), rationale: text(o.rationale, 4096), confidenceBasisPoints: num(o.confidenceBasisPoints, 10000), risk: choice(o.risk, ["low", "medium", "high"]), content: content(o.content), evidence: unique(arr(o.evidence, 16, evidenceRequest, 1))
    };
    bounded(result, 256 * 1024);
    return result;
}
function candidate(v: unknown): LearningCandidate {
    const o = obj(v, "projectId proposalId version previous title rationale confidenceBasisPoints risk content evidence baseline proposedBundle author state"), projectId = uuid(o.projectId), proposalId = uuid(o.proposalId), version = num(o.version, Number.MAX_SAFE_INTEGER, 1), author = obj(o.author, "kind coreInstance coreGeneration");
    requireValue(author.kind === "user" && o.state === "stagedUnevaluated");
    const c: LearningCandidate = {
        projectId, proposalId, version, previous: previous(o.previous, {
            projectId, proposalId, version
        }), title: text(o.title, 256), rationale: text(o.rationale, 4096), confidenceBasisPoints: num(o.confidenceBasisPoints, 10000), risk: choice(o.risk, ["low", "medium", "high"]), content: content(o.content), evidence: arr(o.evidence, 16, x => evidence(x, projectId), 1), baseline: o.baseline === null ? null : evidence(o.baseline, projectId), proposedBundle: o.proposedBundle === null ? null : blob(o.proposedBundle), author: {
            kind: "user", coreInstance: uuid(author.coreInstance), coreGeneration: num(author.coreGeneration, Number.MAX_SAFE_INTEGER, 1)
        }, state: "stagedUnevaluated"
    };
    unique(c.evidence.map(learningEvidencePin));
    if (c.content.kind === "memoryAdd")
        requireValue(c.baseline === null && c.proposedBundle === null);
    else {
        requireValue(c.proposedBundle !== null);
        if (c.content.kind === "skillCreate")
            requireValue(c.baseline === null);
        else
            requireValue(c.baseline?.kind === "skillVersion" && same(c.baseline.reference, c.content.baseline));
    }
    bounded(c, 256 * 1024);
    return c;
}
async function authenticateCandidate(c: LearningCandidate, r: LearningCandidateRef, b: LearningBlob) {
    requireValue(c.projectId === r.projectId && c.proposalId === r.proposalId && c.version === r.version);
    for (const e of c.evidence) {
        if (e.kind === "nativeObservation") requireValue(await skillSha256(e.observation.context) === e.observation.contextDigest);
    }
    const json = JSON.stringify(c);
    requireValue(bytes(json) === b.size && await skillSha256(json) === b.hash && await skillSha256(`CodeSwitchOS/learning-candidate/v1\0${json}`) === r.candidateDigest);
}
export async function validateLearningPreview(v: unknown, draft: LearningDraft, token: Pick<LearningReadToken, "coreInstance" | "coreGeneration">): Promise<LearningPreview> {
    const o = obj(v, "previewId reference candidate metadata inferenceAvailable evaluationAvailable promotionAvailable active"), c = candidate(o.candidate), r = learningRef(o.reference), b = blob(o.metadata, 256 * 1024);
    await authenticateCandidate(c, r, b);
    requireValue(c.author.coreInstance === token.coreInstance && c.author.coreGeneration === token.coreGeneration);
    requireValue(c.projectId === draft.scope.expectedProjectId && c.proposalId === draft.proposalId && c.version === draft.expectedVersion + 1 && same(c.previous, draft.previous) && c.title === draft.title && c.rationale === draft.rationale && c.confidenceBasisPoints === draft.confidenceBasisPoints && c.risk === draft.risk && same(c.content, draft.content) && same(c.evidence.map(learningEvidencePin), draft.evidence));
    return {
        previewId: uuid(o.previewId), reference: r, candidate: c, metadata: b, ...inert(o)
    };
}
export function validateLearningStageRequest(v: unknown): StageLearningRequest {
    const o = obj(v, "commandId scope previewId reference expectedVersion"), s = scope(o.scope), r = learningRef(o.reference), n = num(o.expectedVersion, Number.MAX_SAFE_INTEGER - 1);
    requireValue(s.expectedProjectId === r.projectId && n + 1 === r.version);
    return {
        commandId: uuid(o.commandId), scope: s, previewId: uuid(o.previewId), reference: r, expectedVersion: n
    };
}
export function validateLearningReceipt(v: unknown, request?: StageLearningRequest, preview?: LearningPreview): LearningReceipt {
    const o = obj(v, "request source metadata proposedBundle previous duplicate state inferenceAvailable evaluationAvailable promotionAvailable active"), r = validateLearningStageRequest(o.request), s = obj(o.source, "commandId eventId eventSequence revision");
    requireValue(o.state === "stagedUnevaluated" && s.commandId === `learning-command:${r.reference.projectId}:${r.reference.proposalId}:${r.commandId}` && s.revision === r.reference.version);
    if (request)
        requireValue(same(r, request));
    const result: LearningReceipt = {
        request: r, source: {
            commandId: s.commandId as string, eventId: uuid(s.eventId), eventSequence: num(s.eventSequence, Number.MAX_SAFE_INTEGER, 1), revision: num(s.revision, Number.MAX_SAFE_INTEGER, 1)
        }, metadata: blob(o.metadata, 256 * 1024), proposedBundle: o.proposedBundle === null ? null : blob(o.proposedBundle), previous: previous(o.previous, r.reference), duplicate: flag(o.duplicate), state: "stagedUnevaluated", ...inert(o)
    };
    if (preview)
        requireValue(r.previewId === preview.previewId && same(r.reference, preview.reference) && same(result.metadata, preview.metadata) && same(result.proposedBundle, preview.candidate.proposedBundle) && same(result.previous, preview.candidate.previous));
    return result;
}
export function sameLearningReceipt(a: LearningReceipt, b: LearningReceipt) {
    return same({ ...a, duplicate: false }, { ...b, duplicate: false });
}
function availability(v: unknown) {
    return choice(v, ["intact", "unavailable"]);
}
async function inspection(v: unknown, r: LearningCandidateRef): Promise<LearningInspection> {
    const o = obj(v, "receipt candidate candidateBytes proposedBundleBytes evidence baseline historicalDataOnly inferenceAvailable evaluationAvailable promotionAvailable active"), receipt = validateLearningReceipt(o.receipt);
    requireValue(same(receipt.request.reference, r) && o.historicalDataOnly === true);
    const c = o.candidate === null ? null : candidate(o.candidate), candidateBytes = availability(o.candidateBytes);
    requireValue((c !== null) === (candidateBytes === "intact"));
    if (c) {
        await authenticateCandidate(c, r, receipt.metadata);
        requireValue(same(c.previous, receipt.previous) && same(c.proposedBundle, receipt.proposedBundle));
    }
    const read = (v: unknown) => {
        const a = obj(v, "evidence availability");
        return { evidence: evidence(a.evidence, r.projectId), availability: availability(a.availability) };
    }, e = arr(o.evidence, 16, read), b = o.baseline === null ? null : read(o.baseline);
    requireValue(c ? same(e.map(x => x.evidence), c.evidence) && same(b?.evidence ?? null, c.baseline) : e.length === 0 && b === null);
    const pb = o.proposedBundleBytes === null ? null : availability(o.proposedBundleBytes);
    requireValue((pb === null) === (receipt.proposedBundle === null));
    if (!c && pb !== null)
        requireValue(pb === "unavailable");
    return {
        receipt, candidate: c, candidateBytes, proposedBundleBytes: pb, evidence: e, baseline: b, historicalDataOnly: true, ...inert(o)
    };
}
function list(v: unknown, r: Extract<LearningDataQuery, {
    kind: "list";
}>["request"]): LearningListPage {
    const o = obj(v, "projectId items nextCursor nonAtomic");
    requireValue(uuid(o.projectId) === r.projectId && o.nonAtomic === true);
    const items = arr(o.items, r.limit, x => {
        const i = obj(x, "proposalId receipt issue"), proposalId = i.proposalId === null ? null : uuid(i.proposalId), receipt = i.receipt === null ? null : validateLearningReceipt(i.receipt), issue = i.issue === null ? null : choice(i.issue, ["malformedKey", "unverifiableRecord"]);
        requireValue((receipt === null) !== (issue === null));
        if (receipt)
            requireValue(proposalId === receipt.request.reference.proposalId && receipt.request.reference.projectId === r.projectId);
        return {
            proposalId, receipt, issue
        };
    });
    const nextCursor = o.nextCursor === null ? null : text(o.nextCursor, 2048);
    if (nextCursor !== null)
        requireValue(nextCursor !== r.cursor && items.length > 0);
    return {
        projectId: r.projectId, items, nextCursor, nonAtomic: true
    };
}
function history(v: unknown, r: Extract<LearningDataQuery, {
    kind: "history";
}>["request"]): LearningVersionPage {
    const o = obj(v, "projectId proposalId items nextBefore");
    requireValue(uuid(o.projectId) === r.projectId && uuid(o.proposalId) === r.proposalId);
    const items = arr(o.items, r.limit, x => validateLearningReceipt(x));
    for (let i = 0; i < items.length; i++) {
        const ref = items[i].request.reference;
        requireValue(ref.projectId === r.projectId && ref.proposalId === r.proposalId && (i === 0 ? (r.before === null || ref.version < r.before) : ref.version === items[i - 1].request.reference.version - 1));
    }
    const nextBefore = o.nextBefore === null ? null : num(o.nextBefore, Number.MAX_SAFE_INTEGER, 2);
    requireValue(nextBefore === null || items.length > 0 && nextBefore === items[items.length - 1].request.reference.version);
    return {
        projectId: r.projectId, proposalId: r.proposalId, items, nextBefore
    };
}
export function validateLearningToken(v: unknown, readId: string): LearningReadToken {
    const o = obj(v, "brokerInstance coreInstance coreGeneration ticket readId");
    requireValue(uuid(o.readId) === readId);
    return {
        brokerInstance: uuid(o.brokerInstance), coreInstance: uuid(o.coreInstance), coreGeneration: num(o.coreGeneration, Number.MAX_SAFE_INTEGER, 1), ticket: num(o.ticket, Number.MAX_SAFE_INTEGER, 1), readId
    };
}
export function validateLearningIdentity(v: unknown): LearningReadIdentity {
    const o = obj(v, "token kind requestDigest"), token = o.token as LearningReadToken;
    return {
        token: validateLearningToken(o.token, uuid(token?.readId)), kind: choice(o.kind, ["bundle", "prepare", "data"]), requestDigest: hash(o.requestDigest)
    };
}
export type LearningReadPlan = {
    kind: "bundle";
    scope: SkillScope;
    inputHash: string;
    content: string;
    choice?: {
        formId: string;
        choiceId: string;
    };
} | {
    kind: "prepare";
    draft: LearningDraft;
    bundlePreviewId: string | null;
} | {
    kind: "data";
    query: LearningDataQuery;
};
export const learningReadDigest = (p: LearningReadPlan) => skillSha256(stable(p.kind === "bundle" ? [p.scope, p.inputHash] : p.kind === "prepare" ? [p.draft, p.bundlePreviewId] : p.query));
export async function validateLearningRead(v: unknown, identity: LearningReadIdentity, plan: LearningReadPlan): Promise<LearningReadView> {
    bounded(v, 2 * 1024 * 1024);
    const o = obj(v, "identity revision phase inFlight result errorCode");
    requireValue(same(validateLearningIdentity(o.identity), identity));
    const phase = choice(o.phase, ["running", "complete", "failed", "retired"]), revision = num(o.revision, 3, 1), inFlight = flag(o.inFlight);
    requireValue(revision === (phase === "running" ? 1 : phase === "retired" ? 3 : 2) && inFlight === (phase === "running") && o.errorCode === (phase === "failed" || phase === "retired" ? "unavailable" : null));
    let result: LearningReadResult | null = null;
    if (phase === "complete") {
        const x = obj(o.result, "kind value");
        requireValue(x.kind === (plan.kind === "data" ? plan.query.kind : plan.kind));
        if (plan.kind === "bundle")
            result = { kind: "bundle", value: validateSkillPreview(x.value, plan.scope, plan.inputHash) };
        else if (plan.kind === "prepare")
            result = { kind: "prepare", value: await validateLearningPreview(x.value, plan.draft, identity.token) };
        else {
            const q = plan.query;
            switch (q.kind) {
                case "sourcesHistory":
                    result = {
                        kind: q.kind, value: validateHistoryPage(x.value as Parameters<typeof validateHistoryPage>[0], q.request)
                    };
                    break;
                case "sourceSections":
                    result = {
                        kind: q.kind, value: await validateHistoryRead(x.value as Parameters<typeof validateHistoryRead>[0], q.request)
                    };
                    break;
                case "sourcesSkills":
                    result = { kind: q.kind, value: validateSkillPage(x.value, q.request) };
                    break;
                case "list":
                    result = { kind: q.kind, value: list(x.value, q.request) };
                    break;
                case "history":
                    result = { kind: q.kind, value: history(x.value, q.request) };
                    break;
                case "inspect":
                    result = { kind: q.kind, value: await inspection(x.value, q.request) };
                    break;
            }
        }
    }
    else
        requireValue(o.result === null);
    return {
        identity, revision, phase, inFlight, result, errorCode: o.errorCode as "unavailable" | null
    };
}
export function validateLearningStage(v: unknown, r: StageLearningRequest, preview?: LearningPreview): LearningStageView {
    const o = obj(v, "request revision phase inFlight workerEntered previewRetained retryAvailable verifiedAbsent receipt");
    requireValue(same(validateLearningStageRequest(o.request), r));
    const phase = choice(o.phase, ["saving", "saved", "unconfirmed", "notEntered"]), inFlight = flag(o.inFlight), workerEntered = flag(o.workerEntered), previewRetained = flag(o.previewRetained), retryAvailable = flag(o.retryAvailable), verifiedAbsent = flag(o.verifiedAbsent), receipt = o.receipt === null ? null : validateLearningReceipt(o.receipt, r, preview);
    requireValue(inFlight === (phase === "saving") && (receipt !== null) === (phase === "saved"));
    if (inFlight)
        requireValue(!retryAvailable && !verifiedAbsent);
    if (phase === "saved")
        requireValue(!retryAvailable && !previewRetained && !verifiedAbsent);
    if (phase === "notEntered")
        requireValue(!workerEntered && verifiedAbsent);
    if (phase === "unconfirmed")
        requireValue(workerEntered);
    if (retryAvailable)
        requireValue(previewRetained && !inFlight && verifiedAbsent && receipt === null);
    return {
        request: r, revision: num(o.revision, Number.MAX_SAFE_INTEGER, 1), phase, inFlight, workerEntered, previewRetained, retryAvailable, verifiedAbsent, receipt
    };
}
export function validateLearningLookup(v: unknown, r: StageLearningRequest, preview?: LearningPreview): LearningStageLookup {
    const o = obj(v, "request operation receipt");
    requireValue(same(validateLearningStageRequest(o.request), r));
    const operation = o.operation === null ? null : validateLearningStage(o.operation, r, preview), receipt = o.receipt === null ? null : validateLearningReceipt(o.receipt, r, preview);
    if (operation?.receipt)
        requireValue(receipt !== null && sameLearningReceipt(operation.receipt, receipt));
    return {
        request: r, operation, receipt
    };
}
