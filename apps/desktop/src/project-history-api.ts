import type { ProjectHistoryApi, ProjectHistorySaveApi, ProviderHistoryApi } from "@codeswitchos/shared";
type Invoke = <T>(command: string, args?: Record<string, unknown>) => Promise<T>;
/** No automatic import, preview, file access, retry, or production fallback. */
export function createProjectHistoryApi(invoke: Invoke | null): ProjectHistoryApi & ProjectHistorySaveApi & ProviderHistoryApi {
    const call = <T>(command: string, request: unknown): Promise<T> => {
        if (!invoke)
            return Promise.reject(new Error("Selected history requires the native desktop app."));
        return invoke<T>(command, { request });
    };
    return {
        discoverProviderHistory: request => call("discover_provider_history", request),
        previewProviderHistory: request => call("preview_provider_history", request),
        previewProjectHistory: request => call("preview_project_history", request),
        importProjectHistory: request => call("import_project_history", request),
        getProjectHistoryReceipt: request => call("get_project_history_receipt", request),
        getProjectHistory: request => call("get_project_history", request),
        readProjectHistory: request => call("read_project_history", request),
        searchProjectHistory: request => call("search_project_history", request),
        selectProjectHistoryContext: request => call("select_project_history_context", request),
        previewProjectHistoryContext: request => call("preview_project_history_context", request),
        exportProjectHistory: request => call("export_project_history", request),
        saveProjectHistoryExport: request => call("save_project_history_export", request),
    };
}
