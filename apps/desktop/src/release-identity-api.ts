export type ReleaseIdentityStage = "not_started" | "verifying" | "publisher_unprovisioned"
  | "verified_awaiting_rollout" | "stopped_recovery_required" | "recovery_required";
export interface ReleaseIdentityStatus {
  requestId: string;
  stage: ReleaseIdentityStage;
  originalThreadJoined: boolean;
  version: string | null;
}
export interface ReleaseIdentityApi {
  status(): Promise<ReleaseIdentityStatus>;
  begin(): Promise<ReleaseIdentityStatus>;
  stop(requestId: string): Promise<ReleaseIdentityStatus>;
}
type Invoke = <T>(command: string, args?: Record<string, unknown>) => Promise<T>;
const invalid = () => new Error("The original app verification status is unavailable.");
const stages = new Set<ReleaseIdentityStage>(["not_started", "verifying", "publisher_unprovisioned",
  "verified_awaiting_rollout", "stopped_recovery_required", "recovery_required"]);
const uuid = (value: unknown): value is string => typeof value === "string"
  && /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(value)
  && value !== "00000000-0000-0000-0000-000000000000";
const object = (value: unknown): value is Record<string, unknown> => typeof value === "object" && value !== null && !Array.isArray(value);
const integer = (value: unknown, maximum: number): value is number => typeof value === "number" && Number.isSafeInteger(value) && value >= 0 && value <= maximum;

/** Deliberately keep native paths, digests and resource details out of the view.
 * Unknown stages and positive authority flags never become a fresh UI action. */
export function decodeReleaseIdentityStatus(value: unknown): ReleaseIdentityStatus {
  if (!object(value) || !uuid(value.requestId) || typeof value.stage !== "string"
    || !stages.has(value.stage as ReleaseIdentityStage) || typeof value.originalThreadJoined !== "boolean"
    || value.observationIsHistorical !== true || value.activitySettled !== false
    || value.downloadAvailable !== false || value.installationAvailable !== false) throw invalid();
  const stage = value.stage as ReleaseIdentityStage;
  let version: string | null = null;
  if (stage === "verified_awaiting_rollout") {
    const observed = value.observation;
    if (!value.originalThreadJoined || !object(observed) || observed.requestId !== value.requestId
      || observed.executionAvailable !== false || observed.completedChecks !== 6
      || !integer(observed.releaseSequence, Number.MAX_SAFE_INTEGER) || observed.releaseSequence === 0
      || (observed.channel !== "local_beta" && observed.channel !== "stable") || !object(observed.version)
      || ![observed.version.major, observed.version.minor, observed.version.patch].every(v => integer(v, 0xffff_ffff))) throw invalid();
    version = `${observed.version.major}.${observed.version.minor}.${observed.version.patch}`;
  } else if (value.observation !== null
    || (["not_started", "verifying"].includes(stage) && value.originalThreadJoined)
    || (stage === "publisher_unprovisioned" && !value.originalThreadJoined)) throw invalid();
  return { requestId: value.requestId, stage, originalThreadJoined: value.originalThreadJoined, version };
}

export function createReleaseIdentityApi(invoke: Invoke | null): ReleaseIdentityApi {
  const call = async (command: string, args?: Record<string, unknown>) => {
    if (!invoke) throw new Error("App verification requires the native desktop app.");
    return decodeReleaseIdentityStatus(await invoke<unknown>(command, args));
  };
  return {
    status: () => call("get_release_identity_verification"),
    begin: () => call("begin_release_identity_verification"),
    stop: async requestId => {
      if (!uuid(requestId)) throw invalid();
      const status = await call("stop_release_identity_verification", { requestId });
      if (status.requestId !== requestId || status.stage !== "stopped_recovery_required"
        || status.originalThreadJoined || status.version !== null) throw invalid();
      return status;
    },
  };
}
