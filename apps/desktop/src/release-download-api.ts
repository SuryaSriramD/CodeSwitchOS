export type ReleaseDownloadStage = "not_started" | "preparing" | "downloading"
  | "staged_awaiting_verification" | "stop_requested" | "recovery_required";
export type ReleasePreparationStage = "preparing" | "verified" | "recovery_required";
export interface ReleaseDownloadStatus {
  requestId: string;
  stage: ReleaseDownloadStage;
  originalThreadJoined: boolean;
  acknowledgedBytes: number | null;
  preparation?: ReleasePreparationStage;
}
export interface ReleaseDownloadPlan {
  requestId: string;
  eligible: boolean;
  version: string | null;
}
export interface ReleaseDownloadApi {
  status(): Promise<ReleaseDownloadStatus>;
  plan(verificationId: string): Promise<ReleaseDownloadPlan>;
  begin(requestId: string): Promise<ReleaseDownloadStatus>;
  prepare?(requestId: string): Promise<ReleaseDownloadStatus>;
  stop(requestId: string): Promise<ReleaseDownloadStatus>;
  recover(requestId: string): Promise<ReleaseDownloadStatus>;
}
type Invoke = <T>(command: string, args?: Record<string, unknown>) => Promise<T>;
const invalid = () => new Error("The original update download is unavailable.");
const object = (value: unknown): value is Record<string, unknown> => typeof value === "object" && value !== null && !Array.isArray(value);
const uuid = (value: unknown): value is string => typeof value === "string"
  && /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(value)
  && value !== "00000000-0000-0000-0000-000000000000";
const integer = (value: unknown): value is number => typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
const hash = (value: unknown): value is string => typeof value === "string" && /^[0-9a-f]{64}$/.test(value);
const stages = new Set<ReleaseDownloadStage>(["not_started", "preparing", "downloading", "staged_awaiting_verification", "stop_requested", "recovery_required"]);

/** Display-only projection. Native paths, locator/query strings and hashes are
 * discarded; unknown state never becomes an unused download or install action. */
export function decodeReleaseDownloadStatus(value: unknown): ReleaseDownloadStatus {
  if (!object(value) || !uuid(value.requestId) || typeof value.stage !== "string"
    || !stages.has(value.stage as ReleaseDownloadStage) || typeof value.originalThreadJoined !== "boolean"
    || value.observationIsHistorical !== true || value.activitySettled !== false
    || value.installationAvailable !== false) throw invalid();
  const stage = value.stage as ReleaseDownloadStage;
  let acknowledgedBytes: number | null = null;
  const receipt = value.receipt;
  if (receipt !== null) {
    if (!object(receipt) || receipt.requestId !== value.requestId || receipt.executionAvailable !== false
      || !integer(receipt.revision) || receipt.revision === 0 || !hash(receipt.intentDigest)
      || !hash(receipt.expectedArtifactSha256) || !integer(receipt.expectedArtifactBytes) || receipt.expectedArtifactBytes === 0
      || !integer(receipt.bytesAcknowledged) || receipt.bytesAcknowledged > receipt.expectedArtifactBytes
      || !integer(receipt.observedAtMs) || receipt.observedAtMs === 0
      || !["verified", "rejected", "recovery_required"].includes(String(receipt.status))
      || (receipt.observedSha256 !== null && !hash(receipt.observedSha256))) throw invalid();
    if (receipt.status === "verified" && (receipt.bytesAcknowledged !== receipt.expectedArtifactBytes
      || receipt.observedSha256 !== receipt.expectedArtifactSha256 || !object(receipt.file))) throw invalid();
    if (stage === "staged_awaiting_verification" && receipt.status !== "verified") throw invalid();
    if (stage === "not_started" || stage === "preparing" || stage === "downloading") throw invalid();
    acknowledgedBytes = receipt.bytesAcknowledged;
  } else if (stage === "staged_awaiting_verification") throw invalid();
  if ((stage === "not_started" || stage === "preparing" || stage === "downloading") && value.originalThreadJoined) throw invalid();
  const preparation = decodePreparation(value.preparation, value.requestId);
  if (preparation && (receipt === null || ["not_started", "preparing", "downloading"].includes(stage))) throw invalid();
  return { requestId: value.requestId, stage, originalThreadJoined: value.originalThreadJoined, acknowledgedBytes,
    ...(preparation ? { preparation } : {}) };
}
function decodePreparation(value: unknown, request: string): ReleasePreparationStage | undefined {
  if (value === undefined) return undefined;
  if (!object(value) || value.originalClaimed !== true || value.executionAvailable !== false
    || !["preparing", "verified", "recovery_required"].includes(String(value.stage))) throw invalid();
  if (value.receipt !== null) {
    const receipt = value.receipt;
    if (!object(receipt) || receipt.requestId !== request || receipt.executionAvailable !== false
      || !integer(receipt.revision) || receipt.revision === 0 || !hash(receipt.intentDigest)
      || !integer(receipt.observedAtMs) || receipt.observedAtMs === 0
      || !integer(receipt.completedChecks) || receipt.completedChecks > 6
      || !["claimed", "verified", "recovery_required"].includes(String(receipt.status))
      || ![null, "interrupted", "validation_or_effect_uncertain"].includes(receipt.failure as string | null)) throw invalid();
    if (receipt.status === "verified") {
      const tree = receipt.tree;
      if (receipt.completedChecks !== 6 || receipt.failure !== null || !object(tree)
        || !integer(tree.device) || !integer(tree.inode) || !integer(tree.entries) || tree.entries === 0
        || tree.entries > 10000 || !integer(tree.bytes) || tree.bytes > 2 * 1024 * 1024 * 1024
        || !hash(tree.inventorySha256)) throw invalid();
    } else if (receipt.tree !== null) throw invalid();
    if (value.stage === "verified" && receipt.status !== "verified") throw invalid();
  } else if (value.stage === "verified") throw invalid();
  return value.stage as ReleasePreparationStage;
}
export function decodeReleaseDownloadPlan(value: unknown, verificationId: string): ReleaseDownloadPlan {
  if (!uuid(verificationId) || !object(value) || value.requestId !== verificationId
    || value.observationIsHistorical !== true || value.downloadAvailable !== false || value.installationAvailable !== false
    || !["not_started", "verifying", "unavailable", "observed"].includes(String(value.stage))) throw invalid();
  if (value.stage !== "observed") {
    if (value.plan !== null) throw invalid();
    return { requestId: verificationId, eligible: false, version: null };
  }
  const plan = value.plan;
  if (!object(plan) || plan.executionAvailable !== false || !object(plan.version)
    || ![plan.version.major, plan.version.minor, plan.version.patch].every(v => integer(v) && v <= 0xffff_ffff)
    || !["metadata_eligible", "no_new_release", "outside_rollout"].includes(String(plan.eligibility))
    || plan.artifactVerificationRequired !== true || plan.bundleSignatureAndLaunchHealthRequired !== true) throw invalid();
  return { requestId: verificationId, eligible: plan.eligibility === "metadata_eligible",
    version: `${plan.version.major}.${plan.version.minor}.${plan.version.patch}` };
}
export function createReleaseDownloadApi(invoke: Invoke | null): ReleaseDownloadApi {
  const call = async (command: string, args?: Record<string, unknown>) => {
    if (!invoke) throw new Error("Update downloads require the native desktop app.");
    return invoke<unknown>(command, args);
  };
  const original = async (command: string, requestId: string) => {
    if (!uuid(requestId)) throw invalid();
    const result = decodeReleaseDownloadStatus(await call(command, { requestId }));
    if (result.requestId !== requestId) throw invalid();
    return result;
  };
  return {
    status: async () => decodeReleaseDownloadStatus(await call("get_release_candidate_download")),
    plan: async verificationId => {
      if (!uuid(verificationId)) throw invalid();
      return decodeReleaseDownloadPlan(await call("get_release_update_plan", { requestId: verificationId }), verificationId);
    },
    begin: requestId => original("begin_release_candidate_download", requestId),
    prepare: async requestId => {
      const status = await original("prepare_release_candidate_bundle", requestId);
      if (!status.preparation) throw invalid();
      return status;
    },
    recover: requestId => original("recover_release_candidate_download", requestId),
    stop: async requestId => {
      const status = await original("stop_release_candidate_download", requestId);
      if (status.stage !== "stop_requested" || status.originalThreadJoined || status.acknowledgedBytes !== null) throw invalid();
      return status;
    },
  };
}
