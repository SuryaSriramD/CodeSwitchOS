import type { HistoryContainer, HistoryMutationRequest, HistoryPage, HistoryReceipt, HistoryExportSaveView, ProjectHistoryApi, ProjectHistorySaveApi } from "@codeswitchos/shared";
import { requireHistory, validateHistoryReceipt } from "./project-history-validation";
export type HistoryApi = ProjectHistoryApi & ProjectHistorySaveApi & {
    transport: "native" | "browser-preview";
};
export type HistoryPending = {
    mutation: HistoryMutationRequest;
    projectName: string;
    container: HistoryContainer | null;
    absent: boolean;
};
export type HistoryOwner = {
    id: number;
    pending: HistoryPending | null;
    running: boolean;
    checking: boolean;
    discoveryRunning: boolean;
    page: {
        key: string;
        view: HistoryPage;
    } | null;
    last: {
        receipt: HistoryReceipt;
        projectName: string;
    } | null;
    retired: {
        commandId: string;
        projectId: string;
        projectName: string;
    } | null;
    saving: {
        projectId: string;
        projectName: string;
    } | null;
    saved: {
        view: HistoryExportSaveView;
        projectName: string;
    } | null;
    error: string | null;
    listeners: Set<() => void>;
};
const owners = new WeakMap<object, HistoryOwner>();
let nextOwner = 0;
export function historyOwner(api: object): HistoryOwner {
    let owner = owners.get(api);
    if (!owner) {
        owner = { id: ++nextOwner, pending: null, running: false, checking: false, discoveryRunning: false, page: null, last: null, retired: null, saving: null, saved: null, error: null, listeners: new Set() };
        owners.set(api, owner);
    }
    return owner;
}
export function notifyHistory(owner: HistoryOwner) { for (const listener of owner.listeners)
    listener(); }
export const historyMessage = (cause: unknown) => {
    const message = typeof cause === "string" ? cause : cause instanceof Error ? cause.message : "The history request could not finish.";
    return message.length <= 600 ? message : "The history request could not finish. Refresh or check its saved outcome.";
};
/** An authenticated receipt settles persistence, never the physical lifetime of the original IPC. */
function acceptReceipt(owner: HistoryOwner, pending: HistoryPending, raw: unknown): boolean {
    const receipt = validateHistoryReceipt(raw as Parameters<typeof validateHistoryReceipt>[0], pending.mutation);
    if (owner.pending !== pending)
        return false;
    if (pending.mutation.kind === "import") {
        const expected = pending.container;
        requireHistory(expected && receipt.container && expected.fileName === receipt.container.fileName && expected.sourceHash === receipt.container.sourceHash && expected.sourceFormat === receipt.container.sourceFormat);
    }
    owner.last = { receipt, projectName: pending.projectName };
    owner.pending = null;
    owner.error = null;
    owner.page = null;
    return true;
}
/** One physically outstanding mutation per API owner, including after receipt-only recovery. */
export async function mutateHistory(api: HistoryApi, mutation: HistoryMutationRequest, projectName: string, container: HistoryContainer | null = null): Promise<boolean> {
    const owner = historyOwner(api);
    if (api.transport !== "native" || owner.running || owner.checking || (owner.pending && owner.pending.mutation !== mutation))
        return false;
    const pending = owner.pending ?? { mutation, projectName, container, absent: false };
    if (owner.pending && !pending.absent)
        return false;
    pending.absent = false;
    owner.pending = pending;
    owner.running = true;
    owner.error = null;
    notifyHistory(owner);
    try {
        const raw = mutation.kind === "import" ? await api.importProjectHistory(mutation.request) : await api.selectProjectHistoryContext(mutation.request);
        return acceptReceipt(owner, pending, raw);
    }
    catch (cause) {
        if (owner.pending === pending)
            owner.error = `${historyMessage(cause)} Check this original command's saved outcome before retrying.`;
        return false;
    }
    finally {
        // No other mutation can start while this physical Promise remains outstanding.
        owner.running = false;
        notifyHistory(owner);
    }
}
/** Independent, bounded receipt lane: null while the original IPC is pending grants no retry permission. */
export async function recoverHistory(api: HistoryApi): Promise<boolean> {
    const owner = historyOwner(api), pending = owner.pending;
    if (!pending || owner.checking || api.transport !== "native")
        return false;
    owner.checking = true;
    pending.absent = false;
    owner.error = null;
    notifyHistory(owner);
    try {
        const raw = await api.getProjectHistoryReceipt({ projectId: pending.mutation.request.expectedProjectId, mutation: pending.mutation });
        if (raw === null) {
            if (owner.pending === pending && !owner.running)
                pending.absent = true;
            return false;
        }
        return acceptReceipt(owner, pending, raw);
    }
    catch (cause) {
        if (owner.pending === pending)
            owner.error = historyMessage(cause);
        return false;
    }
    finally {
        owner.checking = false;
        notifyHistory(owner);
    }
}
