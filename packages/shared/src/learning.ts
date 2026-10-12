/** Proposed data only: nothing here is evaluation, approval or active context. */
import type { CheckpointSearchReference } from "./checkpoint-search";
import type { FileEvidenceRef } from "./file-evidence";
import type { NativeCheckEvidenceRef } from "./native-check-evidence";
import type { NativeProcessEvidenceRef } from "./native-process-evidence";
import type { HistoryListRequest, HistoryPage, HistoryPin, HistoryReadRequest, HistoryReadView, HistorySource } from "./project-history";
import type { SkillListRequest, SkillPreview, SkillRegistryPage, SkillScope, SkillSource, SkillVersionRef } from "./skills-hub";
export interface LearningBlob {
    hash: string;
    size: number;
}
export interface LearningScope {
    expectedProjectId: string;
    expectedProjectRevision: number;
}
export interface LearningCandidateRef {
    projectId: string;
    proposalId: string;
    version: number;
    candidateDigest: string;
}
export interface LearningProcedure {
    applicability: string;
    preconditions: string[];
    inputs: string[];
    outputs: string[];
    steps: string[];
    verification: string[];
    failureHandling: string[];
    rollback: string[];
}
export type LearningContent = {
    kind: "memoryAdd";
    text: string;
} | {
    kind: "skillCreate";
    reference: SkillVersionRef;
    procedure: LearningProcedure;
} | {
    kind: "skillPatch";
    baseline: SkillVersionRef;
    reference: SkillVersionRef;
    procedure: LearningProcedure;
};
export type LearningNativePin =
    | { kind: "ordinaryChat"; conversationId: string; commandId: string; eventId: string }
    | { kind: "file"; reference: FileEvidenceRef }
    | { kind: "check"; reference: NativeCheckEvidenceRef }
    | { kind: "process"; reference: NativeProcessEvidenceRef }
    | { kind: "checkpoint"; reference: CheckpointSearchReference };
export interface LearningNativeObservation {
    format: 1;
    projectId: string;
    lifecycleGeneration: number;
    pin: LearningNativePin;
    context: string;
    contextDigest: string;
    omissions: string[];
    executionAvailable: false;
}
export type LearningEvidenceRequest = {
    kind: "nativeObservation";
    pin: LearningNativePin;
} | {
    kind: "importedHistorySection";
    pin: HistoryPin;
} | {
    kind: "skillVersion";
    reference: SkillVersionRef;
};
/** Preserve core enum field spellings; these are original source references. */
export type LearningEvidence = {
    kind: "nativeObservation";
    observation: LearningNativeObservation;
} | {
    kind: "importedHistorySection";
    pin: HistoryPin;
    blob: LearningBlob;
    import_source: HistorySource;
    section_event_id: string;
    section_event_sequence: number;
    byte_start: number;
    byte_end: number;
} | {
    kind: "skillVersion";
    reference: SkillVersionRef;
    blob: LearningBlob;
    import_source: SkillSource;
};
export type LearningRisk = "low" | "medium" | "high";
export interface LearningDraft {
    scope: LearningScope;
    proposalId: string;
    expectedVersion: number;
    previous: LearningCandidateRef | null;
    title: string;
    rationale: string;
    confidenceBasisPoints: number;
    risk: LearningRisk;
    content: LearningContent;
    evidence: LearningEvidenceRequest[];
}
export interface LearningCandidate {
    projectId: string;
    proposalId: string;
    version: number;
    previous: LearningCandidateRef | null;
    title: string;
    rationale: string;
    confidenceBasisPoints: number;
    risk: LearningRisk;
    content: LearningContent;
    evidence: LearningEvidence[];
    baseline: LearningEvidence | null;
    proposedBundle: LearningBlob | null;
    author: {
        kind: "user";
        coreInstance: string;
        coreGeneration: number;
    };
    state: "stagedUnevaluated";
}
export interface LearningInert {
    inferenceAvailable: false;
    evaluationAvailable: false;
    promotionAvailable: false;
    active: false;
}
export interface LearningPreview extends LearningInert {
    previewId: string;
    reference: LearningCandidateRef;
    candidate: LearningCandidate;
    metadata: LearningBlob;
}
export interface StageLearningRequest {
    commandId: string;
    scope: LearningScope;
    previewId: string;
    reference: LearningCandidateRef;
    expectedVersion: number;
}
export interface LearningReceipt extends LearningInert {
    request: StageLearningRequest;
    source: {
        commandId: string;
        eventId: string;
        eventSequence: number;
        revision: number;
    };
    metadata: LearningBlob;
    proposedBundle: LearningBlob | null;
    previous: LearningCandidateRef | null;
    duplicate: boolean;
    state: "stagedUnevaluated";
}
export type LearningAvailability = "intact" | "unavailable";
export interface LearningEvidenceAvailability {
    evidence: LearningEvidence;
    availability: LearningAvailability;
}
export interface LearningInspection extends LearningInert {
    receipt: LearningReceipt;
    candidate: LearningCandidate | null;
    candidateBytes: LearningAvailability;
    proposedBundleBytes: LearningAvailability | null;
    evidence: LearningEvidenceAvailability[];
    baseline: LearningEvidenceAvailability | null;
    historicalDataOnly: true;
}
export interface LearningListPage {
    projectId: string;
    items: {
        proposalId: string | null;
        receipt: LearningReceipt | null;
        issue: "malformedKey" | "unverifiableRecord" | null;
    }[];
    nextCursor: string | null;
    nonAtomic: true;
}
export interface LearningVersionPage {
    projectId: string;
    proposalId: string;
    items: LearningReceipt[];
    nextBefore: number | null;
}
export interface LearningReadToken {
    brokerInstance: string;
    coreInstance: string;
    coreGeneration: number;
    ticket: number;
    readId: string;
}
export interface LearningReadIdentity {
    token: LearningReadToken;
    kind: "bundle" | "prepare" | "data";
    requestDigest: string;
}
export interface LearningBundleRequest {
    identity: LearningReadIdentity;
    scope: SkillScope;
    inputHash: string;
    content: string;
}
export interface LearningPrepareRequest {
    identity: LearningReadIdentity;
    draft: LearningDraft;
    bundlePreviewId: string | null;
}
export type LearningDataQuery = {
    kind: "sourcesHistory";
    request: HistoryListRequest;
} | {
    kind: "sourceSections";
    request: HistoryReadRequest;
} | {
    kind: "sourcesSkills";
    request: SkillListRequest;
} | {
    kind: "list";
    request: {
        projectId: string;
        cursor: string | null;
        limit: number;
    };
} | {
    kind: "history";
    request: {
        projectId: string;
        proposalId: string;
        before: number | null;
        limit: number;
    };
} | {
    kind: "inspect";
    request: LearningCandidateRef;
};
export interface LearningDataRequest {
    identity: LearningReadIdentity;
    query: LearningDataQuery;
}
export type LearningReadResult = {
    kind: "bundle";
    value: SkillPreview;
} | {
    kind: "prepare";
    value: LearningPreview;
} | {
    kind: "sourcesHistory";
    value: HistoryPage;
} | {
    kind: "sourceSections";
    value: HistoryReadView;
} | {
    kind: "sourcesSkills";
    value: SkillRegistryPage;
} | {
    kind: "list";
    value: LearningListPage;
} | {
    kind: "history";
    value: LearningVersionPage;
} | {
    kind: "inspect";
    value: LearningInspection;
};
export interface LearningReadView {
    identity: LearningReadIdentity;
    revision: number;
    phase: "running" | "complete" | "failed" | "retired";
    inFlight: boolean;
    result: LearningReadResult | null;
    errorCode: "unavailable" | null;
}
export interface LearningStageView {
    request: StageLearningRequest;
    revision: number;
    phase: "saving" | "saved" | "unconfirmed" | "notEntered";
    inFlight: boolean;
    workerEntered: boolean;
    previewRetained: boolean;
    retryAvailable: boolean;
    verifiedAbsent: boolean;
    receipt: LearningReceipt | null;
}
export interface LearningStageLookup {
    request: StageLearningRequest;
    operation: LearningStageView | null;
    receipt: LearningReceipt | null;
}
export interface LearningApi {
    reserveLearningRead(request: {
        readId: string;
    }): Promise<LearningReadToken>;
    getLearningReadReservation(request: {
        readId: string;
    }): Promise<LearningReadToken | null>;
    previewLearningBundle(request: LearningBundleRequest): Promise<LearningReadView>;
    prepareLearningProposal(request: LearningPrepareRequest): Promise<LearningReadView>;
    stageLearningProposal(request: StageLearningRequest): Promise<LearningStageView>;
    getLearningStageStatus(request: StageLearningRequest): Promise<LearningStageView | null>;
    getLearningStageLookup(request: StageLearningRequest): Promise<LearningStageLookup>;
    readLearningData(request: LearningDataRequest): Promise<LearningReadView>;
    getLearningReadStatus(request: LearningReadIdentity): Promise<LearningReadView | null>;
}
