import type { HistoryConversation, HistoryExportRequest, HistoryExportSaveView, HistoryExportView, HistoryLimits, HistoryListRequest, HistoryMutationRequest, HistoryPage, HistoryPin, HistoryPreview, HistoryPreviewRequest, HistoryReadRequest, HistoryReadView, HistoryReceipt, HistoryScope, HistorySearchRequest, HistorySearchView, HistorySection, HistoryContextRequest, HistoryContextView, HistoryContainer, ProviderHistoryProvenance, } from "@codeswitchos/shared";
import { historyFileName, utf8Bytes } from "./project-history-file";
export const HISTORY_LIMITS: HistoryLimits = { sourceBytes: 1048576, inputBytes: 4194304, documents: 64, sectionsPerRead: 16, sectionBytes: 16384, contextSections: 16, contextBytes: 262144, page: 16 };
const ERROR = "The history response is invalid or belongs to an older selection. Refresh saved history.";
export function requireHistory(condition: unknown): asserts condition { if (!condition)
    throw new Error(ERROR); }
export const historyInteger = (value: unknown, max = Number.MAX_SAFE_INTEGER): value is number => Number.isSafeInteger(value) && (value as number) >= 0 && (value as number) <= max;
export const historyUuid = (value: unknown): value is string => typeof value === "string" && /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(value) && value !== "00000000-0000-0000-0000-000000000000";
export const historyDigest = (value: unknown): value is string => typeof value === "string" && /^[0-9a-f]{64}$/.test(value);
const text = (value: unknown, max: number): value is string => typeof value === "string" && utf8Bytes(value) <= max;
function shape(value: unknown, keys: string[]): void {
    requireHistory(typeof value === "object" && value !== null && !Array.isArray(value));
    requireHistory(Object.keys(value).length === keys.length && keys.every(key => Object.hasOwn(value, key)));
}
function scope(view: {
    projectId: string;
    projectRevision: number;
    executionAvailable: false;
}, request: HistoryScope) {
    requireHistory(historyUuid(view.projectId) && view.projectId === request.expectedProjectId && historyInteger(view.projectRevision) && view.projectRevision === request.expectedProjectRevision && view.executionAvailable === false);
}
function limits(value: HistoryLimits) {
    shape(value, Object.keys(HISTORY_LIMITS));
    for (const key of Object.keys(HISTORY_LIMITS) as (keyof HistoryLimits)[])
        requireHistory(value[key] === HISTORY_LIMITS[key]);
}
function source(value: HistoryConversation["source"], projectId: string, maxRevision: number, exactCommand?: string) {
    shape(value, ["commandId", "eventId", "eventSequence", "revision"]);
    requireHistory(historyInteger(value.revision) && value.revision > 0 && value.revision <= maxRevision && historyUuid(value.eventId) && historyInteger(value.eventSequence) && value.eventSequence > 0);
    const prefix = `project-history:${projectId}:`;
    requireHistory(typeof value.commandId === "string" && value.commandId.startsWith(prefix));
    const command = value.commandId.slice(prefix.length);
    requireHistory(historyUuid(command) && (exactCommand === undefined || command === exactCommand));
}
function container(value: HistoryContainer) {
    shape(value, ["sourceFormat", "fileName", "sourceHash"]);
    requireHistory((value.sourceFormat === "text" || value.sourceFormat === "codeswitchosHistoryV1") && historyFileName(value.fileName) && historyDigest(value.sourceHash));
}
function sectionCount(count: number, bytes: number) { requireHistory(historyInteger(count, 65) && count >= Math.ceil(bytes / 16384) && count <= Math.ceil(bytes / 16381)); }
function origin(value: HistoryConversation["origin"]) {
    shape(value, ["sourceFormat", "fileName", "sourceHash", "provider", "runtimeVersion", "nativeId", ...(Object.hasOwn(value, "discovery") ? ["discovery"] : [])]);
    requireHistory((value.sourceFormat === "text" || value.sourceFormat === "codeswitchosHistoryV1") && historyFileName(value.fileName) && historyDigest(value.sourceHash) && value.provider === null && value.runtimeVersion === null && value.nativeId === null);
    if (Object.hasOwn(value, "discovery")) {
        validateHistoryDiscovery(value.discovery!);
        requireHistory(value.discovery!.derivedTextHash === value.sourceHash);
    }
}
export function validateHistoryDiscovery(value: ProviderHistoryProvenance) {
    shape(value, ["schemaVersion", "provider", "nativeId", "runtimeVersion", "capturedResponseDigest", "derivedTextHash", "coverage", "omissionCounts", "nonAtomic"]);
    requireHistory(value.schemaVersion === 1 && value.provider === "codex" && text(value.nativeId, 256) && value.nativeId.length > 0 && text(value.runtimeVersion, 128) && value.runtimeVersion.length > 0 && historyDigest(value.capturedResponseDigest) && historyDigest(value.derivedTextHash) && value.coverage === "textProjection" && value.nonAtomic === true);
    requireHistory(!/[\x00-\x1f\x7f-\x9f]/.test(value.nativeId + value.runtimeVersion));
    shape(value.omissionCounts, ["toolItems", "reasoningItems", "attachmentBlocks", "otherItems"]);
    const counts = Object.values(value.omissionCounts);
    requireHistory(counts.every(count => historyInteger(count, 65536)) && counts.reduce((sum, count) => sum + count, 0) <= 65536);
}
export function pinKey(pin: HistoryPin): string { return `${pin.conversationId}:${pin.rawHash}:${pin.sectionIndex}:${pin.sectionHash}`; }
export function samePins(a: HistoryPin[], b: HistoryPin[]): boolean { return a.length === b.length && a.every((pin, index) => pinKey(pin) === pinKey(b[index])); }
export function validateHistoryPin(pin: HistoryPin) {
    shape(pin, ["conversationId", "rawHash", "sectionIndex", "sectionHash"]);
    requireHistory(historyUuid(pin.conversationId) && historyDigest(pin.rawHash) && historyInteger(pin.sectionIndex, 64) && historyDigest(pin.sectionHash));
}
function pins(value: HistoryPin[], max = 16) {
    requireHistory(Array.isArray(value) && value.length <= max);
    value.forEach(validateHistoryPin);
    requireHistory(new Set(value.map(pin => `${pin.conversationId}:${pin.sectionIndex}`)).size === value.length);
}
export function validateHistoryConversation(value: HistoryConversation, projectId: string, historyRevision: number) {
    shape(value, ["conversationId", "fileName", "rawHash", "rawBytes", "sectionCount", "origin", "container", "priorContainer", "importedAt", "source", "importLabel"]);
    requireHistory(historyUuid(value.conversationId) && historyFileName(value.fileName) && historyDigest(value.rawHash) && historyInteger(value.rawBytes, HISTORY_LIMITS.sourceBytes) && value.rawBytes > 0 && historyInteger(value.sectionCount, 65) && value.sectionCount > 0 && text(value.importedAt, 128) && value.importedAt.length > 0 && value.importLabel === "importedReadOnly");
    sectionCount(value.sectionCount, value.rawBytes);
    origin(value.origin);
    if (value.origin.discovery)
        requireHistory(value.origin.discovery.derivedTextHash === value.rawHash);
    container(value.container);
    if (value.priorContainer !== null)
        container(value.priorContainer);
    source(value.source, projectId, historyRevision);
}
export function validateHistoryPreviewStructure(value: HistoryPreview, request: HistoryScope): HistoryPreview {
    shape(value, ["projectId", "projectRevision", "previewId", "previewDigest", "container", "documents", "totalBytes", "limits", "importLabel", "persistenceAvailable", "executionAvailable"]);
    scope(value, request);
    limits(value.limits);
    container(value.container);
    requireHistory(historyUuid(value.previewId) && historyDigest(value.previewDigest) && value.importLabel === "importedReadOnly" && value.persistenceAvailable === true && Array.isArray(value.documents) && value.documents.length > 0 && value.documents.length <= 64 && historyInteger(value.totalBytes, HISTORY_LIMITS.sourceBytes));
    let total = 0;
    for (const document of value.documents) {
        shape(document, ["documentId", "fileName", "rawHash", "rawBytes", "sectionCount", "excerpt", "origin", "priorContainer"]);
        requireHistory(historyUuid(document.documentId) && historyFileName(document.fileName) && historyDigest(document.rawHash) && historyInteger(document.rawBytes, HISTORY_LIMITS.sourceBytes) && document.rawBytes > 0 && historyInteger(document.sectionCount, 65) && document.sectionCount > 0 && text(document.excerpt, 512));
        sectionCount(document.sectionCount, document.rawBytes);
        origin(document.origin);
        if (document.origin.discovery)
            requireHistory(document.origin.discovery.derivedTextHash === document.rawHash);
        if (document.priorContainer !== null)
            container(document.priorContainer);
        total += document.rawBytes;
    }
    requireHistory(total === value.totalBytes && new Set(value.documents.map(document => document.documentId)).size === value.documents.length);
    return value;
}
export async function validateHistoryPreview(value: HistoryPreview, request: HistoryPreviewRequest): Promise<HistoryPreview> {
    validateHistoryPreviewStructure(value, request);
    requireHistory(value.container.sourceFormat === request.format && value.container.fileName === request.fileName && value.container.sourceHash === await historySha256(request.content));
    if (request.format === "text")
        requireHistory(value.documents.every(document => document.priorContainer === null && document.origin.discovery === undefined));
    return value;
}
export function validateHistoryPage(value: HistoryPage, request: HistoryListRequest): HistoryPage {
    shape(value, ["projectId", "projectRevision", "historyRevision", "selectionRevision", "items", "selection", "total", "nextAfter", "limits", "executionAvailable"]);
    scope(value, request);
    limits(value.limits);
    pins(value.selection);
    requireHistory(historyInteger(value.historyRevision) && historyInteger(value.selectionRevision, value.historyRevision) && (request.expectedHistoryRevision === null || value.historyRevision === request.expectedHistoryRevision) && historyInteger(value.total, 64) && request.after <= value.total && Array.isArray(value.items) && value.items.length === Math.min(request.limit, value.total - request.after));
    value.items.forEach(item => validateHistoryConversation(item, value.projectId, value.historyRevision));
    requireHistory(new Set(value.items.map(item => item.conversationId)).size === value.items.length && value.nextAfter === (request.after + value.items.length < value.total ? request.after + value.items.length : null));
    if (value.historyRevision === 0)
        requireHistory(value.total === 0 && value.selectionRevision === 0 && value.selection.length === 0);
    return value;
}
export async function historySha256(value: string): Promise<string> {
    const hash = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(value));
    return Array.from(new Uint8Array(hash), byte => byte.toString(16).padStart(2, "0")).join("");
}
export async function validateHistorySection(value: HistorySection) {
    shape(value, ["pin", "eventId", "byteStart", "byteEnd", "text"]);
    validateHistoryPin(value.pin);
    requireHistory(historyUuid(value.eventId));
    requireHistory(historyInteger(value.byteStart, HISTORY_LIMITS.sourceBytes) && historyInteger(value.byteEnd, HISTORY_LIMITS.sourceBytes) && value.byteEnd >= value.byteStart && text(value.text, HISTORY_LIMITS.sectionBytes) && utf8Bytes(value.text) === value.byteEnd - value.byteStart);
    requireHistory(await historySha256(value.text) === value.pin.sectionHash);
}
export async function validateHistoryRead(value: HistoryReadView, request: HistoryReadRequest): Promise<HistoryReadView> {
    shape(value, ["projectId", "projectRevision", "historyRevision", "conversation", "sections", "nextAfter", "executionAvailable"]);
    scope(value, request);
    requireHistory(historyInteger(value.historyRevision));
    validateHistoryConversation(value.conversation, value.projectId, value.historyRevision);
    requireHistory(value.conversation.conversationId === request.conversationId && value.conversation.rawHash === request.rawHash && request.after <= value.conversation.sectionCount && Array.isArray(value.sections) && value.sections.length === Math.min(request.limit, value.conversation.sectionCount - request.after));
    let priorEnd: number | null = request.after === 0 ? 0 : null;
    for (const [index, section] of value.sections.entries()) {
        await validateHistorySection(section);
        requireHistory(section.pin.conversationId === request.conversationId && section.pin.rawHash === request.rawHash && section.pin.sectionIndex === request.after + index && section.byteEnd <= value.conversation.rawBytes && (priorEnd === null || priorEnd === section.byteStart));
        priorEnd = section.byteEnd;
    }
    const next = request.after + value.sections.length;
    requireHistory(value.nextAfter === (next < value.conversation.sectionCount ? next : null));
    if (value.nextAfter === null && value.sections.length)
        requireHistory(priorEnd === value.conversation.rawBytes);
    return value;
}
export function validateHistorySearch(value: HistorySearchView, request: HistorySearchRequest): HistorySearchView {
    shape(value, ["projectId", "projectRevision", "historyRevision", "hits", "hasMore", "executionAvailable"]);
    scope(value, request);
    requireHistory(historyInteger(value.historyRevision) && typeof value.hasMore === "boolean" && Array.isArray(value.hits) && value.hits.length <= request.limit && value.hits.length <= 16);
    for (const hit of value.hits) {
        shape(hit, ["conversation", "pin", "excerpt"]);
        validateHistoryConversation(hit.conversation, value.projectId, value.historyRevision);
        validateHistoryPin(hit.pin);
        requireHistory(hit.pin.conversationId === hit.conversation.conversationId && hit.pin.rawHash === hit.conversation.rawHash && hit.pin.sectionIndex < hit.conversation.sectionCount && text(hit.excerpt, 512));
    }
    requireHistory(new Set(value.hits.map(hit => pinKey(hit.pin))).size === value.hits.length);
    return value;
}
export function validateHistoryReceipt(value: HistoryReceipt, mutation: HistoryMutationRequest): HistoryReceipt {
    shape(value, ["projectId", "commandId", "requestDigest", "historyRevision", "selectionRevision", "operation", "conversationIds", "source", "container", "duplicate", "executionAvailable"]);
    const request = mutation.request;
    requireHistory(value.projectId === request.expectedProjectId && historyUuid(value.projectId) && value.commandId === request.commandId && historyUuid(value.commandId) && historyDigest(value.requestDigest) && value.historyRevision === request.expectedHistoryRevision + 1 && historyInteger(value.historyRevision) && historyInteger(value.selectionRevision, value.historyRevision) && value.operation === mutation.kind && value.executionAvailable === false && typeof value.duplicate === "boolean" && Array.isArray(value.conversationIds) && value.conversationIds.length <= 64 && value.conversationIds.every(historyUuid) && new Set(value.conversationIds).size === value.conversationIds.length);
    if (mutation.kind === "selectContext") {
        const ids = [...new Set(mutation.request.pins.map(pin => pin.conversationId))].sort();
        requireHistory(value.container === null && value.selectionRevision === mutation.request.expectedSelectionRevision + 1 && JSON.stringify(value.conversationIds) === JSON.stringify(ids));
    }
    else {
        requireHistory(value.container !== null && value.conversationIds.length > 0 && value.conversationIds.length <= mutation.request.documentIds.length);
        container(value.container!);
    }
    source(value.source, value.projectId, value.historyRevision, value.commandId);
    requireHistory(value.source.revision === value.historyRevision);
    return value;
}
export async function validateHistoryExport(value: HistoryExportView, request: HistoryExportRequest): Promise<HistoryExportView> {
    shape(value, ["projectId", "projectRevision", "historyRevision", "fileName", "format", "content", "contentHash", "documentCount", "rawBytes", "executionAvailable"]);
    scope(value, request);
    requireHistory(historyInteger(value.historyRevision) && historyFileName(value.fileName) && value.format === "codeswitchos.history.v1" && text(value.content, HISTORY_LIMITS.inputBytes) && historyDigest(value.contentHash) && value.documentCount === request.records.length && historyInteger(value.rawBytes, HISTORY_LIMITS.sourceBytes));
    requireHistory(await historySha256(value.content) === value.contentHash);
    return value;
}
export function validateHistorySave(value: HistoryExportSaveView, request: HistoryExportRequest): HistoryExportSaveView {
    shape(value, ["status", "projectId", "projectRevision", "historyRevision", "fileName", "contentHash", "documentCount", "rawBytes", "writtenBytes", "executionAvailable"]);
    scope(value, request);
    requireHistory((value.status === "saved" || value.status === "cancelled") && historyInteger(value.historyRevision) && historyFileName(value.fileName) && historyDigest(value.contentHash) && value.documentCount === request.records.length && historyInteger(value.rawBytes, HISTORY_LIMITS.sourceBytes) && historyInteger(value.writtenBytes, HISTORY_LIMITS.inputBytes));
    requireHistory(value.status === "cancelled" ? value.writtenBytes === 0 : value.writtenBytes > 0);
    return value;
}
export async function validateHistoryContext(value: HistoryContextView, request: HistoryContextRequest, selected: HistoryPin[]): Promise<HistoryContextView> {
    shape(value, ["projectId", "projectRevision", "historyRevision", "selectionRevision", "sections", "text", "contentHash", "package", "plan", "unavailableReason", "previewOnly", "executionAvailable"]);
    scope(value, request);
    requireHistory(historyInteger(value.historyRevision) && value.selectionRevision === request.expectedSelectionRevision && historyInteger(value.selectionRevision, value.historyRevision) && value.previewOnly === true && Array.isArray(value.sections) && value.sections.length <= 16 && samePins(value.sections.map(section => section.pin), selected) && text(value.text, request.maxBytes) && historyDigest(value.contentHash));
    for (const section of value.sections)
        await validateHistorySection(section);
    requireHistory(new Set(value.sections.map(section => section.eventId)).size === value.sections.length);
    if (value.package === null || value.plan === null) {
        requireHistory(value.package === null && value.plan === null && value.unavailableReason === "noApprovedPlan" && value.text === "" && await historySha256("") === value.contentHash);
        return value;
    }
    requireHistory(value.unavailableReason === null);
    const plan = value.plan;
    shape(plan, ["teamId", "conversationId", "teamRevision", "supervisorId", "supervisorGeneration", "approvedPlanRevision"]);
    requireHistory(historyUuid(plan.teamId) && historyUuid(plan.conversationId) && historyUuid(plan.supervisorId) && historyInteger(plan.teamRevision) && plan.teamRevision > 0 && historyInteger(plan.supervisorGeneration) && plan.supervisorGeneration > 0 && historyInteger(plan.approvedPlanRevision) && plan.approvedPlanRevision > 0);
    const pack = value.package, manifest = pack.manifest, binding = manifest.binding;
    shape(pack, ["manifest", "providerInput"]);
    shape(manifest, ["schemaVersion", "contentHash", "binding", "includedEventIds", "omissions", "maxBytes", "actualBytes", "tokenCount", "deliveryStatus"]);
    shape(binding, ["phase", "projectId", "conversationId", "teamId", "recipientId", "assignmentId", "supervisorGeneration", "assignmentGeneration", "accountBindingId", "accountGeneration", "workspaceId", "workspaceGeneration", "policyRevision", "approvedPlanRevision", "sourceRevision", "evidenceWatermark", "simulation"]);
    shape(binding.phase, ["type"]);
    requireHistory(binding.phase.type === "approvedExecution" && binding.projectId === value.projectId && binding.conversationId === plan.conversationId && binding.teamId === plan.teamId && binding.recipientId === plan.supervisorId && binding.supervisorGeneration === plan.supervisorGeneration && binding.approvedPlanRevision === plan.approvedPlanRevision && binding.sourceRevision === Math.max(plan.teamRevision, value.historyRevision) && binding.simulation === false && binding.policyRevision === 0 && historyInteger(binding.evidenceWatermark) && (value.sections.length === 0 ? binding.evidenceWatermark === 0 : binding.evidenceWatermark > 0));
    for (const key of ["assignmentId", "assignmentGeneration", "accountBindingId", "accountGeneration", "workspaceId", "workspaceGeneration"] as const)
        requireHistory(binding[key] === null);
    requireHistory(manifest.schemaVersion === 2 && manifest.deliveryStatus === "notDelivered" && manifest.tokenCount === null && manifest.contentHash === value.contentHash && pack.providerInput === value.text && manifest.maxBytes === request.maxBytes && manifest.actualBytes === utf8Bytes(value.text) && manifest.actualBytes <= request.maxBytes && Array.isArray(manifest.includedEventIds) && manifest.includedEventIds.length <= 16 && Array.isArray(manifest.omissions) && manifest.omissions.length <= 16);
    const all = new Set(value.sections.map(section => section.eventId));
    const seen = new Set<string>();
    const excluded = new Set(request.excludedPins.map(pinKey));
    for (const id of manifest.includedEventIds) {
        requireHistory(all.has(id) && !seen.has(id));
        seen.add(id);
        requireHistory(!excluded.has(pinKey(value.sections.find(section => section.eventId === id)!.pin)));
    }
    for (const omission of manifest.omissions) {
        shape(omission, ["eventId", "sequence", "reason"]);
        requireHistory(all.has(omission.eventId) && !seen.has(omission.eventId) && historyInteger(omission.sequence) && omission.sequence > 0 && omission.sequence <= binding.evidenceWatermark && (omission.reason === "userExcluded" || omission.reason === "sizeBudget"));
        const isExcluded = excluded.has(pinKey(value.sections.find(section => section.eventId === omission.eventId)!.pin));
        requireHistory(isExcluded === (omission.reason === "userExcluded"));
        seen.add(omission.eventId);
    }
    requireHistory(seen.size === all.size);
    // Match context::compile_preview: bind the exact input, omission decisions and
    // byte budget. Rebuild fields in Rust's struct order; IPC object order is not authority.
    const omissions = manifest.omissions.map(({ eventId, sequence, reason }) => ({ eventId, sequence, reason }));
    requireHistory(await historySha256(JSON.stringify([pack.providerInput, omissions, manifest.maxBytes])) === manifest.contentHash);
    return value;
}
