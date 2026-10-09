export type ReleaseDownloadStage = "not_started" | "preparing" | "downloading"
  | "staged_awaiting_verification" | "stop_requested" | "recovery_required";
export interface ReleaseDownloadStatus {
  requestId: string;
  stage: ReleaseDownloadStage;
  originalThreadJoined: boolean;
  acknowledgedBytes: number | null;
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
  return { requestId: value.requestId, stage, originalThreadJoined: value.originalThreadJoined, acknowledgedBytes };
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
    recover: requestId => original("recover_release_candidate_download", requestId),
    stop: async requestId => {
      const status = await original("stop_release_candidate_download", requestId);
      if (status.stage !== "stop_requested" || status.originalThreadJoined || status.acknowledgedBytes !== null) throw invalid();
      return status;
    },
  };
}
