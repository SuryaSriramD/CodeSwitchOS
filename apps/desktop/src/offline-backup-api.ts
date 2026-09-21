import type { OfflineBackupApi, OfflineStatus, StartupStatus } from "@codeswitchos/shared";
type Invoke = <T>(command: string, args?: Record<string, unknown>) => Promise<T>;
export function createOfflineBackupApi(invoke: Invoke): OfflineBackupApi {
    return {
        enterOfflineBackup: () => invoke<StartupStatus>("enter_offline_backup"),
        leaveOfflineBackup: request => invoke<StartupStatus>("leave_offline_backup", { request }),
        startOfflineBackupOperation: request => invoke<OfflineStatus>("start_offline_backup_operation", { request }),
        getOfflineBackupStatus: request => invoke<OfflineStatus>("get_offline_backup_status", { request }),
        stopOfflineBackupOperation: request => invoke<OfflineStatus>("stop_offline_backup_operation", { request }),
    };
}
