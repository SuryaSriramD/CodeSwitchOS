import type { ProviderHistoryDiscoverRequest, ProviderHistoryPage, ProviderHistoryPreview, ProviderHistoryPreviewRequest, ProviderHistorySource, } from "@codeswitchos/shared";
import { utf8Bytes } from "./project-history-file";
import { historyInteger, historyUuid, requireHistory, validateHistoryPreviewStructure } from "./project-history-validation";
function shape(value: unknown, keys: string[]) {
    requireHistory(typeof value === "object" && value !== null && !Array.isArray(value));
    requireHistory(Object.keys(value).length === keys.length && keys.every(key => Object.hasOwn(value, key)));
}
function text(value: unknown, max: number, nonempty = false, multiline = false): value is string {
    const controls = multiline ? /[\x00-\x08\x0b\x0c\x0e-\x1f\x7f-\x9f]/ : /[\x00-\x1f\x7f-\x9f]/;
    return typeof value === "string" && (!nonempty || value.length > 0) && utf8Bytes(value) <= max && !controls.test(value);
}
function absoluteCwd(value: string): boolean {
    return value === "/" || (value.startsWith("/") && !value.endsWith("/") && !value.includes("//") && value.split("/").every(part => part !== "." && part !== ".."));
}
export function validateProviderHistoryPage(value: ProviderHistoryPage, request: ProviderHistoryDiscoverRequest): ProviderHistoryPage {
    shape(value, ["projectId", "projectRevision", "discoveryId", "archived", "items", "nextCursor", "coverage", "executionAvailable"]);
    requireHistory(value.projectId === request.expectedProjectId && historyUuid(value.projectId) && value.projectRevision === request.expectedProjectRevision && historyInteger(value.projectRevision));
    requireHistory(historyUuid(value.discoveryId) && value.archived === request.archived && typeof value.archived === "boolean" && value.coverage === "stateDatabaseOnly" && value.executionAvailable === false);
    requireHistory(Array.isArray(value.items) && value.items.length <= 16 && (value.nextCursor === null || historyUuid(value.nextCursor)) && (value.nextCursor === null || value.nextCursor !== request.cursor) && (value.items.length > 0 || value.nextCursor === null));
    for (const item of value.items) {
        shape(item, ["sourceId", "nativeId", "title", "preview", "cwd", "createdAt", "updatedAt", "runtimeVersion", "historyMode"]);
        requireHistory(historyUuid(item.sourceId) && text(item.nativeId, 256, true) && (item.title === null || text(item.title, 512, false, true)) && text(item.preview, 4096, false, true) && text(item.cwd, 4096, true) && absoluteCwd(item.cwd) && text(item.runtimeVersion, 128, true));
        requireHistory(historyInteger(item.createdAt) && historyInteger(item.updatedAt) && item.updatedAt >= item.createdAt && (item.historyMode === "legacy" || item.historyMode === "paginated"));
    }
    requireHistory(new Set(value.items.map(item => item.sourceId)).size === value.items.length && new Set(value.items.map(item => item.nativeId)).size === value.items.length);
    requireHistory(utf8Bytes(JSON.stringify(value)) <= 1048576);
    return value;
}
/** Native captures retain text; renderer has no original content to hash. Bind the exact chosen source and all derived identities instead. */
export function validateProviderHistoryPreview(value: ProviderHistoryPreview, request: ProviderHistoryPreviewRequest, source: ProviderHistorySource): ProviderHistoryPreview {
    shape(value, ["discoveryId", "sourceId", "preview"]);
    requireHistory(value.discoveryId === request.discoveryId && historyUuid(value.discoveryId) && value.sourceId === request.sourceId && historyUuid(value.sourceId) && source.sourceId === request.sourceId);
    const preview = validateHistoryPreviewStructure(value.preview, request);
    requireHistory(preview.documents.length === 1 && preview.container.sourceFormat === "text");
    const document = preview.documents[0], discovery = document.origin.discovery;
    requireHistory(discovery && discovery.nativeId === source.nativeId && document.priorContainer === null && document.origin.sourceFormat === "text");
    requireHistory(document.fileName === preview.container.fileName && document.origin.fileName === document.fileName && preview.container.sourceHash === document.rawHash && document.rawHash === document.origin.sourceHash && document.rawHash === discovery.derivedTextHash);
    requireHistory(utf8Bytes(JSON.stringify(value)) <= 1048576);
    return value;
}
