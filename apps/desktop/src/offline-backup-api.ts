import type { OfflineBackupApi, OfflineStatus, OfflineRecoveryStatus, StartupStatus } from "@codeswitchos/shared";
type Invoke = <T>(command: string, args?: Record<string, unknown>) => Promise<T>;
export function createOfflineBackupApi(invoke: Invoke): OfflineBackupApi {
    return {
        listRestoredDirectory: request => invoke("list_restored_directory", { request }),
        readRestoredFile: request => invoke("read_restored_file", { request }),
        startOfflineRecoveryOperation: request => invoke<OfflineRecoveryStatus>("start_offline_recovery_operation", { request }),
        getOfflineRecoveryStatus: request => invoke<OfflineRecoveryStatus>("get_offline_recovery_status", { request }),
        enterOfflineBackup: () => invoke<StartupStatus>("enter_offline_backup"),
        leaveOfflineBackup: request => invoke<StartupStatus>("leave_offline_backup", { request }),
        startOfflineBackupOperation: request => invoke<OfflineStatus>("start_offline_backup_operation", { request }),
        getOfflineBackupStatus: request => invoke<OfflineStatus>("get_offline_backup_status", { request }),
        stopOfflineBackupOperation: request => invoke<OfflineStatus>("stop_offline_backup_operation", { request }),
    };
}
