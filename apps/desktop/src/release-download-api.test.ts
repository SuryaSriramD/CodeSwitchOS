import { describe, expect, it, vi } from "vitest";
import { createReleaseDownloadApi, decodeReleaseDownloadPlan, decodeReleaseDownloadStatus } from "./release-download-api";
const id = "10000000-0000-4000-8000-000000000001";
const verification = "20000000-0000-4000-8000-000000000002";
const wire = (stage = "not_started"): Record<string, unknown> => ({ requestId: id, stage, receipt: null,
  originalThreadJoined: false, observationIsHistorical: true, activitySettled: false, installationAvailable: false });
const plan = (): Record<string, unknown> => ({ requestId: verification, stage: "observed", observationIsHistorical: true,
  downloadAvailable: false, installationAvailable: false, plan: { version: { major: 1, minor: 2, patch: 3 }, eligibility: "metadata_eligible",
    executionAvailable: false, artifactVerificationRequired: true, bundleSignatureAndLaunchHealthRequired: true } });
const staged = () => ({ ...wire("staged_awaiting_verification"), receipt: { requestId: id, revision: 2, intentDigest: "a".repeat(64),
  expectedArtifactSha256: "b".repeat(64), expectedArtifactBytes: 64, bytesAcknowledged: 64, observedSha256: "b".repeat(64),
  status: "verified", executionAvailable: false, observedAtMs: 123, file: { path: "/private/original" } } });
describe("original candidate download IPC", () => {
  it("uses native exact identities for begin, cancellation and receipt reconciliation", async () => {
    const invoke = vi.fn().mockResolvedValueOnce(wire()).mockResolvedValueOnce(plan()).mockResolvedValueOnce(wire("preparing"))
      .mockResolvedValueOnce(wire("stop_requested")).mockResolvedValueOnce(wire("recovery_required"));
    const api = createReleaseDownloadApi(invoke);
    await api.status(); await api.plan(verification); await api.begin(id); await api.stop(id); await api.recover(id);
    expect(invoke.mock.calls).toEqual([
      ["get_release_candidate_download", undefined], ["get_release_update_plan", { requestId: verification }],
      ["begin_release_candidate_download", { requestId: id }], ["stop_release_candidate_download", { requestId: id }],
      ["recover_release_candidate_download", { requestId: id }],
    ]);
  });
  it("does not fall back to browser transfer or create a caller identity", async () => {
    const api = createReleaseDownloadApi(null);
    await expect(api.status()).rejects.toThrow(/native desktop/);
    await expect(api.begin(id)).rejects.toThrow(/native desktop/);
    await expect(api.stop(id)).rejects.toThrow(/native desktop/);
    await expect(api.recover(id)).rejects.toThrow(/native desktop/);
    await expect(api.plan(verification)).rejects.toThrow(/native desktop/);
  });
  it("discards paths, hashes and private receipt details", () => {
    const result = decodeReleaseDownloadStatus(staged());
    expect(result).toEqual({ requestId: id, stage: "staged_awaiting_verification", originalThreadJoined: false, acknowledgedBytes: 64 });
    expect(JSON.stringify(result)).not.toContain("/private/");
    expect(JSON.stringify(result)).not.toContain("b".repeat(64));
  });
  it.each(["stage", "settled", "install", "history", "joined", "receipt"])("refuses unsupported %s instead of treating it as fresh", kind => {
    const value = wire();
    if (kind === "stage") value.stage = "unused_after_restart";
    if (kind === "settled") value.activitySettled = true;
    if (kind === "install") value.installationAvailable = true;
    if (kind === "history") value.observationIsHistorical = false;
    if (kind === "joined") value.originalThreadJoined = true;
    if (kind === "receipt") value.receipt = staged().receipt;
    expect(() => decodeReleaseDownloadStatus(value)).toThrow();
  });
  it.each(["foreign", "partial", "digest", "authority", "missing"])("refuses %s staged completion", kind => {
    const value = staged();
    if (kind === "foreign") value.receipt.requestId = verification;
    if (kind === "partial") value.receipt.bytesAcknowledged = 12;
    if (kind === "digest") value.receipt.observedSha256 = "c".repeat(64);
    if (kind === "authority") value.receipt.executionAvailable = true;
    if (kind === "missing") value.receipt.file = null as unknown as { path: string };
    expect(() => decodeReleaseDownloadStatus(value)).toThrow();
  });
  it("requires exact original and requested-only cancellation ACK", async () => {
    const invoke = vi.fn().mockResolvedValueOnce({ ...wire("stop_requested"), requestId: verification })
      .mockResolvedValueOnce(staged()).mockResolvedValueOnce({ ...wire("stop_requested"), originalThreadJoined: true });
    const api = createReleaseDownloadApi(invoke);
    await expect(api.begin(id)).rejects.toThrow();
    await expect(api.stop(id)).rejects.toThrow();
    await expect(api.stop(id)).rejects.toThrow();
    await expect(api.recover("caller-created")).rejects.toThrow();
    expect(invoke).toHaveBeenCalledTimes(3);
  });
  it("treats an eligible plan as display data only and rejects foreign or positive authority flags", () => {
    expect(decodeReleaseDownloadPlan(plan(), verification)).toEqual({ requestId: verification, eligible: true, version: "1.2.3" });
    for (const value of [{ ...plan(), requestId: id }, { ...plan(), installationAvailable: true }, { ...plan(), downloadAvailable: true },
      { ...plan(), plan: { ...(plan().plan as object), executionAvailable: true } }, { ...plan(), stage: "unknown" }]) {
      expect(() => decodeReleaseDownloadPlan(value, verification)).toThrow();
    }
    expect(decodeReleaseDownloadPlan({ ...plan(), stage: "unavailable", plan: null }, verification).eligible).toBe(false);
  });
});
