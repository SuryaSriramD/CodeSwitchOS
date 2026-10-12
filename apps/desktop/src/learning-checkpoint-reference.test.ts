import { describe, expect, it } from "vitest";
import { learningNativePin } from "./learning-validation";
const id = "10000000-0000-4000-8000-000000000001";
const reference = () => ({ projectId: id, conversationId: id, checkpointCommandId: id, expectedDigest: "a".repeat(64), headerSource: { epoch: id, revision: "2", lifecycleRevision: "0", canonicalBodySha256: "b".repeat(64), canonicalBodyBytes: "200" }, handoffSource: null });
describe("checkpoint learning selections", () => {
  it("retains exact provenance as data without execution flags", () => {
    const pin = { kind: "checkpoint", reference: reference() };
    expect(learningNativePin(pin)).toEqual(pin);
    expect(learningNativePin(pin)).not.toBe(pin);
  });
  it.each(["bytes", "epoch", "revision", "extra", "source-extra", "missing", "handoff"])("refuses %s source drift", kind => {
    const value: Record<string, unknown> = reference(); const header = value.headerSource as ReturnType<typeof reference>["headerSource"];
    if (kind === "bytes") header.canonicalBodyBytes = "131073";
    if (kind === "epoch") header.epoch = "00000000-0000-0000-0000-000000000000";
    if (kind === "revision") header.revision = "0";
    if (kind === "extra") value.authorized = true;
    if (kind === "source-extra") Object.assign(header, { available: true });
    if (kind === "missing") delete value.expectedDigest;
    if (kind === "handoff") value.handoffSource = { ...header, lifecycleRevision: "1" };
    expect(() => learningNativePin({ kind: "checkpoint", reference: value })).toThrow();
  });
});
