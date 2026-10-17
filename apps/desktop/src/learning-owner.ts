import type { ReviewEnqueueApi } from "./review-enqueue-api";
import type { ChatExportApi, CheckpointSearchApi, LearningReviewApi, LearningMemoryApi, ChatArchiveApi, FileEvidenceApi, NativeCheckEvidenceApi, NativeProcessEvidenceApi, LearningApi, LearningDraft, LearningPreview, LearningReadIdentity, LearningReadToken, LearningReadView, LearningReceipt, LearningStageView, SkillPreview, StageLearningRequest } from "@codeswitchos/shared";
import { learningReadDigest, sameLearning, sameLearningReceipt, validateLearningDraft, validateLearningLookup, validateLearningRead, validateLearningStage, validateLearningToken, type LearningReadPlan } from "./learning-validation";
export type LearningApiOwner = LearningApi & Partial<ReviewEnqueueApi & ChatExportApi & CheckpointSearchApi & LearningReviewApi & LearningMemoryApi & ChatArchiveApi & FileEvidenceApi & NativeCheckEvidenceApi & NativeProcessEvidenceApi> & {
    transport: "native" | "browser-preview";
};
export interface LearningProject {
    id: string;
    revision: number;
    name: string;
}
interface Lane {
    busy: boolean;
    epoch: number;
}
export interface LearningReadState {
    plan: LearningReadPlan;
    project: LearningProject;
    readId: string;
    token: LearningReadToken | null;
    identity: LearningReadIdentity | null;
    view: LearningReadView | null;
    error: string | null;
    started: boolean;
    busy: boolean;
    originalAwaiting: boolean;
    epoch: number;
    recovery: Lane;
}
export interface LearningSaveState {
    project: LearningProject;
    request: StageLearningRequest;
    preview: LearningPreview | null;
    view: LearningStageView | null;
    receipt: LearningReceipt | null;
    receiptOnly: boolean;
    error: string | null;
    minimumRevision: number;
    originalAwaiting: boolean;
    epoch: number;
    status: Lane;
    lookup: Lane;
}
const owners = new WeakMap<LearningApiOwner, LearningOwner>();
const errorText = "This reply is unavailable. Recover this same request to check what finished.";
export function learningOwner(api: LearningApiOwner) {
    let owner = owners.get(api);
    if (!owner) {
        owner = new LearningOwner(api);
        owners.set(api, owner);
    }
    return owner;
}
export class LearningOwner {
    private listeners = new Set<() => void>();
    private revision = 0;
    read: LearningReadState | null = null;
    save: LearningSaveState | null = null;
    bundle: {
        project: LearningProject;
        view: SkillPreview;
        choice: {
            formId: string;
            choiceId: string;
        } | null;
    } | null = null;
    prepared: {
        project: LearningProject;
        draft: LearningDraft;
        view: LearningPreview;
    } | null = null;
    constructor(readonly api: LearningApiOwner) {
    }
    subscribe = (fn: () => void) => {
        this.listeners.add(fn);
        return () => {
            this.listeners.delete(fn);
        };
    };
    snapshot = () => this.revision;
    private changed() {
        this.revision++;
        this.listeners.forEach(fn => fn());
    }
    get saveUnresolved() {
        const s = this.save;
        if (!s || s.receiptOnly)
            return false;
        return s.originalAwaiting || !s.view || s.view.revision < s.minimumRevision || s.view.inFlight || (!s.receipt && !s.view.verifiedAbsent);
    }
    get canRead() {
        return this.api.transport === "native" && !this.read?.busy && !this.saveUnresolved;
    }
    newRead(plan: LearningReadPlan, project: LearningProject) {
        if (!this.canRead)
            return;
        if (plan.kind === "prepare")
            validateLearningDraft(plan.draft);
        const r: LearningReadState = {
            plan: structuredClone(plan), project: { ...project }, readId: crypto.randomUUID(), token: null, identity: null, view: null, error: null, started: false, busy: true, originalAwaiting: true, epoch: 1, recovery: { busy: false, epoch: 0 }
        };
        this.read = r;
        this.changed();
        const epoch = r.epoch;
        void this.api.reserveLearningRead({ readId: r.readId }).then(t => this.reserved(r, t, epoch)).catch(() => {
            if (this.read === r && r.epoch === epoch) {
                r.error = errorText;
                if (!r.started)
                    r.originalAwaiting = false;
                this.changed();
            }
        });
    }
    /** Reservation alone has no data read. Abandoning it invalidates every late
     * callback before the explicit replacement can dispatch any new work. */
    discardUnstarted() {
        const r = this.read;
        if (!r || r.started)
            return;
        r.epoch++;
        r.busy = false;
        r.originalAwaiting = false;
        r.recovery.busy = false;
        this.read = null;
        this.changed();
    }
    private async reserved(r: LearningReadState, value: unknown, epoch: number) {
        const token = validateLearningToken(value, r.readId);
        if (this.read !== r || r.epoch !== epoch || r.started)
            return;
        if (r.token && !sameLearning(r.token, token))
            throw new Error(errorText);
        r.token = token;
        const requestDigest = await learningReadDigest(r.plan);
        if (this.read !== r || r.epoch !== epoch || r.started)
            return;
        r.identity = {
            token, kind: r.plan.kind, requestDigest
        };
        r.started = true;
        r.originalAwaiting = true;
        r.error = null;
        this.changed();
        const identity = r.identity;
        const call = r.plan.kind === "bundle" ? this.api.previewLearningBundle({
            identity, scope: r.plan.scope, inputHash: r.plan.inputHash, content: r.plan.content
        }) : r.plan.kind === "prepare" ? this.api.prepareLearningProposal({
            identity, draft: r.plan.draft, bundlePreviewId: r.plan.bundlePreviewId
        }) : this.api.readLearningData({ identity, query: r.plan.query });
        void call.then(v => this.acceptRead(r, v, epoch)).catch(() => {
            if (this.read === r && r.epoch === epoch) {
                r.error = errorText;
                this.changed();
            }
        }).finally(() => {
            if (this.read === r && r.epoch === epoch) {
                r.originalAwaiting = false;
                this.changed();
            }
        });
    }
    recoverRead() {
        const r = this.read;
        if (!r || r.recovery.busy || !r.busy)
            return;
        const epoch = r.epoch, slot = ++r.recovery.epoch;
        r.recovery.busy = true;
        this.changed();
        const call = r.identity ? this.api.getLearningReadStatus(r.identity).then(v => v === null ? undefined : this.acceptRead(r, v, epoch)) : this.api.getLearningReadReservation({ readId: r.readId }).then(v => v === null ? undefined : this.reserved(r, v, epoch));
        void call.catch(() => {
            if (this.read === r && r.epoch === epoch && r.recovery.epoch === slot) {
                r.error = errorText;
                this.changed();
            }
        }).finally(() => {
            if (this.read === r && r.epoch === epoch && r.recovery.epoch === slot) {
                r.recovery.busy = false;
                this.changed();
            }
        });
    }
    private async acceptRead(r: LearningReadState, value: unknown, epoch: number) {
        if (!r.identity)
            throw new Error(errorText);
        const v = await validateLearningRead(value, r.identity, r.plan);
        if (this.read !== r || r.epoch !== epoch || v.revision < (r.view?.revision ?? 0))
            return;
        if (r.view && v.revision === r.view.revision && !sameLearning(r.view, v))
            throw new Error(errorText);
        r.view = v;
        r.error = null;
        if (!v.inFlight) {
            r.busy = false;
            r.originalAwaiting = false;
            r.recovery.busy = false;
            r.epoch++;
            r.recovery.epoch++;
            if (v.result?.kind === "prepare" && r.plan.kind === "prepare") {
                this.prepared = {
                    project: r.project, draft: r.plan.draft, view: v.result.value
                };
                this.bundle = null;
            }
            if (v.result?.kind === "bundle") {
                this.prepared = null;
                this.bundle = {
                    project: r.project, view: v.result.value, choice: r.plan.kind === "bundle" ? r.plan.choice ?? null : null
                };
            }
        }
        this.changed();
    }
    stage(project: LearningProject) {
        const p = this.prepared;
        if (!p || this.read?.busy || this.saveUnresolved || this.api.transport !== "native" || p.project.id !== project.id || p.project.revision !== project.revision)
            return;
        const request: StageLearningRequest = {
            commandId: crypto.randomUUID(), scope: { expectedProjectId: project.id, expectedProjectRevision: project.revision }, previewId: p.view.previewId, reference: p.view.reference, expectedVersion: p.draft.expectedVersion
        };
        const s: LearningSaveState = {
            project: { ...project }, request, preview: p.view, view: null, receipt: null, receiptOnly: false, error: null, minimumRevision: 1, originalAwaiting: false, epoch: 0, status: { busy: false, epoch: 0 }, lookup: { busy: false, epoch: 0 }
        };
        this.save = s;
        this.sendStage(s);
    }
    private sendStage(s: LearningSaveState) {
        const epoch = ++s.epoch;
        s.originalAwaiting = true;
        s.error = null;
        this.changed();
        void this.api.stageLearningProposal(s.request).then(v => {
            if (this.save === s && s.epoch === epoch)
                this.acceptStage(s, v);
        }).catch(() => {
            if (this.save === s && s.epoch === epoch) {
                s.error = errorText;
                this.changed();
            }
        }).finally(() => {
            if (this.save === s && s.epoch === epoch) {
                s.originalAwaiting = false;
                this.changed();
            }
        });
    }
    retryStage(project: LearningProject) {
        const s = this.save;
        if (!s || s.receipt || this.prepared?.view.previewId !== s.request.previewId || s.originalAwaiting || s.view?.inFlight || !s.view?.retryAvailable || s.view.revision < s.minimumRevision || s.request.scope.expectedProjectId !== project.id || s.request.scope.expectedProjectRevision !== project.revision || this.read?.busy)
            return;
        s.minimumRevision = s.view.revision + 1;
        this.sendStage(s);
    }
    recoverStage(lookup: boolean) {
        const s = this.save;
        if (!s)
            return;
        const lane = lookup ? s.lookup : s.status;
        if (lane.busy)
            return;
        const epoch = s.epoch, slot = ++lane.epoch;
        lane.busy = true;
        this.changed();
        const call = lookup ? this.api.getLearningStageLookup(s.request).then(v => {
            const out = validateLearningLookup(v, s.request, s.preview ?? undefined);
            if (this.save !== s || s.epoch !== epoch || lane.epoch !== slot)
                return;
            const accepted = out.operation ? this.acceptStage(s, out.operation) : false;
            if (out.receipt) {
                if (s.receipt && !sameLearningReceipt(s.receipt, out.receipt))
                    throw new Error(errorText);
                s.receipt = out.receipt;
                this.retirePrepared(out.receipt);
                if (out.operation === null) {
                    // Exact saved bytes settle persistence only. No current native
                    // worker status exists in this reply; retain the old view as history.
                    s.receiptOnly = true;
                    s.originalAwaiting = false;
                    s.error = null;
                    s.status.busy = false;
                    s.lookup.busy = false;
                    s.epoch++;
                    s.status.epoch++;
                    s.lookup.epoch++;
                }
                this.changed();
            }
            else if (!accepted) { /* Absence never settles a newer or still-unseen native attempt. */
            }
        }) : this.api.getLearningStageStatus(s.request).then(v => {
            if (v !== null && this.save === s && s.epoch === epoch && lane.epoch === slot)
                this.acceptStage(s, v);
        });
        void call.catch(() => {
            if (this.save === s && s.epoch === epoch && lane.epoch === slot) {
                s.error = errorText;
                this.changed();
            }
        }).finally(() => {
            if (this.save === s && s.epoch === epoch && lane.epoch === slot) {
                lane.busy = false;
                this.changed();
            }
        });
    }
    private acceptStage(s: LearningSaveState, value: unknown): boolean {
        const v = validateLearningStage(value, s.request, s.preview ?? undefined);
        if (v.revision < s.minimumRevision || v.revision < (s.view?.revision ?? 0))
            return false;
        if (s.view && v.revision === s.view.revision && !sameLearning(s.view, v))
            throw new Error(errorText);
        if (v.receipt && s.receipt && !sameLearningReceipt(v.receipt, s.receipt))
            throw new Error(errorText);
        s.view = v;
        s.receiptOnly = false;
        if (v.receipt) {
            s.receipt = v.receipt;
            this.retirePrepared(v.receipt);
        }
        s.error = null;
        if (!v.inFlight) {
            s.originalAwaiting = false;
            s.status.busy = false;
            s.lookup.busy = false;
            s.epoch++;
            s.status.epoch++;
            s.lookup.epoch++;
        }
        this.changed();
        return true;
    }
    private retirePrepared(receipt: LearningReceipt) {
        const p = this.prepared;
        if (p && p.view.previewId === receipt.request.previewId && sameLearning(p.view.reference, receipt.request.reference) && sameLearning(p.view.metadata, receipt.metadata))
            this.prepared = null;
    }
    /** A discovered immutable receipt is evidence, never a reconstructed preview. */
    recoverHistorical(receipt: LearningReceipt, project: LearningProject) {
        if (this.saveUnresolved)
            return;
        this.save = {
            project: { ...project, id: receipt.request.reference.projectId }, request: receipt.request, preview: null, view: null, receipt, receiptOnly: false, error: null, minimumRevision: 1, originalAwaiting: false, epoch: 0, status: { busy: false, epoch: 0 }, lookup: { busy: false, epoch: 0 }
        };
        this.changed();
        this.recoverStage(true);
    }
    finishSave() {
        const s = this.save;
        if (!s || s.originalAwaiting || !s.receiptOnly && s.view?.inFlight)
            return;
        if (s.receiptOnly && s.receipt) {
            this.save = null;
            this.changed();
        }
        else if (s.view && s.view.revision >= s.minimumRevision && (s.receipt || s.view.verifiedAbsent)) {
            this.save = null;
            this.changed();
        }
        else if (s.preview === null && s.receipt && !s.status.busy && !s.lookup.busy) {
            this.save = null;
            this.changed();
        }
    }
}
