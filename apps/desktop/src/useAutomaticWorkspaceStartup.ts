import { useEffect, useSyncExternalStore } from "react";
import type { CoordinatorApi } from "@codeswitchos/shared";
import {
  offlineMutationBusy, offlineStartupBusy, offlineVersion, subscribeOffline, type OfflineBackupOwner,
} from "./offline-backup-owner";
import type { StartupMode } from "./startup-mode";

export type AutomaticStartupState = "waiting" | "opening" | "manual";
const attempts = new WeakMap<CoordinatorApi, Exclude<AutomaticStartupState, "waiting">>();
const listeners = new Set<() => void>();
let version = 0;
const subscribe = (listener: () => void) => { listeners.add(listener); return () => { listeners.delete(listener); }; };
const snapshot = () => version;
function record(api: CoordinatorApi, state: Exclude<AutomaticStartupState, "waiting">) {
  attempts.set(api, state);
  version++;
  for (const listener of listeners) listener();
}

/**
 * Opens only the first verified cold choice. The existing startup action owns
 * status adoption, errors and polling; this hook never retries that action.
 */
export function useAutomaticWorkspaceStartup({ owner, mode, onOpen }: {
  owner: OfflineBackupOwner;
  mode: StartupMode;
  onOpen: () => Promise<unknown> | void;
}): AutomaticStartupState {
  const offlineRevision = useSyncExternalStore(subscribeOffline, offlineVersion, offlineVersion);
  const attemptRevision = useSyncExternalStore(subscribe, snapshot, snapshot);
  useEffect(() => {
    const api = owner.api;
    if (attempts.has(api)) return;
    // A manual or uncertain flow stays manual even if a later read says choice.
    if (api.transport !== "native" || mode === "recovery" || owner.error || owner.departedUnknown || offlineMutationBusy()) {
      record(api, "manual");
      return;
    }
    const status = owner.startup;
    if (!status || offlineStartupBusy()) return;
    if (status.phase !== "choice" || status.error) {
      record(api, "manual");
      return;
    }
    // Claim synchronously before calling into the shared mutation owner. This
    // survives StrictMode replay, navigation, and remounts with the same API.
    record(api, "opening");
    try {
      void Promise.resolve(onOpen()).then(
        () => record(api, "manual"),
        () => record(api, "manual"),
      );
    } catch {
      record(api, "manual");
    }
  }, [owner, mode, onOpen, offlineRevision, attemptRevision]);
  return attempts.get(owner.api) ?? "waiting";
}
