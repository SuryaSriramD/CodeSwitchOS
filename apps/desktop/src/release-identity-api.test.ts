import { describe, expect, it, vi } from "vitest";
import { createReleaseIdentityApi, decodeReleaseIdentityStatus } from "./release-identity-api";

const id = "10000000-0000-4000-8000-000000000001";
const foreign = "20000000-0000-4000-8000-000000000002";
function wire(stage = "not_started") { return {
  requestId: id, stage, originalThreadJoined: false, observation: null,
  observationIsHistorical: true, activitySettled: false, downloadAvailable: false, installationAvailable: false,
}; }
function verified() { return { ...wire("verified_awaiting_rollout"), originalThreadJoined: true, observation: {
  requestId: id, releaseSequence: 2, channel: "local_beta", version: { major: 1, minor: 2, patch: 3 },
  completedChecks: 6, executionAvailable: false, source: { path: "/private/native/path" }, identitySha256: "a".repeat(64),
} }; }

describe("release identity IPC", () => {
  it("uses only the three verification commands and original cancellation UUID", async () => {
    const invoke = vi.fn().mockResolvedValueOnce(wire()).mockResolvedValueOnce(wire("verifying"))
      .mockResolvedValueOnce(wire("stopped_recovery_required"));
    const api = createReleaseIdentityApi(invoke);
    await api.status(); await api.begin(); await api.stop(id);
    expect(invoke.mock.calls).toEqual([
      ["get_release_identity_verification", undefined], ["begin_release_identity_verification", undefined],
      ["stop_release_identity_verification", { requestId: id }],
    ]);
  });
  it("never falls back to browser or demo verification", async () => {
    const api = createReleaseIdentityApi(null);
    await expect(api.status()).rejects.toThrow(/native desktop/);
    await expect(api.begin()).rejects.toThrow(/native desktop/);
    await expect(api.stop(id)).rejects.toThrow(/native desktop/);
  });
  it("keeps only display fields from a joined historical observation", () => {
    expect(decodeReleaseIdentityStatus(verified())).toEqual({ requestId: id, stage: "verified_awaiting_rollout", originalThreadJoined: true, version: "1.2.3" });
    expect(JSON.stringify(decodeReleaseIdentityStatus(verified()))).not.toContain("/private/");
    expect(JSON.stringify(decodeReleaseIdentityStatus(verified()))).not.toContain("a".repeat(64));
  });
  it.each(["stage", "identity", "history", "settled", "download", "install", "joined"])("refuses unsupported %s instead of treating it as fresh", kind => {
    const value = wire();
    if (kind === "stage") value.stage = "fresh_after_restart";
    if (kind === "identity") value.requestId = "00000000-0000-0000-0000-000000000000";
    if (kind === "history") value.observationIsHistorical = false;
    if (kind === "settled") value.activitySettled = true;
    if (kind === "download") value.downloadAvailable = true;
    if (kind === "install") value.installationAvailable = true;
    if (kind === "joined") value.originalThreadJoined = true;
    expect(() => decodeReleaseIdentityStatus(value)).toThrow();
  });
  it.each(["unjoined", "foreign", "partial", "authority", "version"])("rejects a %s positive observation", kind => {
    const value = verified();
    if (kind === "unjoined") value.originalThreadJoined = false;
    if (kind === "foreign") value.observation.requestId = foreign;
    if (kind === "partial") value.observation.completedChecks = 5;
    if (kind === "authority") value.observation.executionAvailable = true;
    if (kind === "version") value.observation.version.major = Number.NaN;
    expect(() => decodeReleaseIdentityStatus(value)).toThrow();
  });
  it("cancellation accepts only its exact requested-only reply", async () => {
    const invoke = vi.fn().mockResolvedValueOnce({ ...wire("stopped_recovery_required"), requestId: foreign })
      .mockResolvedValueOnce(verified()).mockResolvedValueOnce({ ...wire("stopped_recovery_required"), originalThreadJoined: true });
    const api = createReleaseIdentityApi(invoke);
    await expect(api.stop(id)).rejects.toThrow();
    await expect(api.stop(id)).rejects.toThrow();
    await expect(api.stop(id)).rejects.toThrow();
    await expect(api.stop("caller-invented")).rejects.toThrow();
    expect(invoke).toHaveBeenCalledTimes(3);
  });
});
