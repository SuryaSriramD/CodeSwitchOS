import native from "./fixtures/dependency-native-wire.json";
import { describe, expect, it } from "vitest";
import type {
  DependencyArtifactsRequest,
  DependencyCommand,
  DependencyOverview,
  DependencyOwnerView,
  PrepareDependencyRequest,
} from "@codeswitchos/shared";
import {
  validateDependencyArtifacts,
  validateDependencyOverview,
  validateDependencyOwner,
  validateDependencyReceipt,
} from "./dependency-inputs-validation";

/** The native contract test maps an exact actual-core serde fixture through
 * desktop DTO serializers and requires equality with this file. Synthetic
 * Entry status wrappers add no authority and this is not a native launch test. */
const wire = native as unknown as {
  coreFixtureSha256: string;
  selectionCommand: DependencyCommand;
  selectionReceipt: unknown;
  withdrawalCommand: DependencyCommand;
  withdrawalReceipt: unknown;
  overview: DependencyOverview;
  withdrawnOverview: DependencyOverview;
  artifactRequest: DependencyArtifactsRequest;
  artifacts: unknown;
  prepareRequest: PrepareDependencyRequest;
  readyOwner: DependencyOwnerView;
  endedOwner: DependencyOwnerView;
};

describe("actual Rust dependency consumption wire", () => {
  it("preserves approved plan titles including LF, TAB and Unicode", () => {
    const result = validateDependencyOverview(wire.overview, wire.overview.projectId);
    expect(result).toEqual(wire.overview);
    for (const title of [result.edges[0].producerTitle, result.edges[0].consumerTitle]) {
      expect(title).toContain("\n");
      expect(title).toContain("\t");
      expect(title).toContain("café");
      expect(title).toContain("雪");
    }
  });
  it("authenticates the exact older selected version against a newer published page", () => {
    const receipt = validateDependencyReceipt(wire.selectionReceipt, wire.selectionCommand);
    const page = validateDependencyArtifacts(wire.artifacts, wire.artifactRequest);
    expect(page.items).toHaveLength(2);
    expect(receipt.record.selection.artifact).toEqual(page.items[1].pin);
    expect(page.items[0].pin.revision).toBeGreaterThan(receipt.record.selection.artifact.revision);
  });
  it("accepts the actual live Prepared consumption and final owner-ended transition", () => {
    const ready = validateDependencyOwner(wire.readyOwner, wire.prepareRequest);
    expect(ready.owner.job.status).toBe("prepared");
    expect(ready.consumption?.actualSnapshotId).toBe(wire.prepareRequest.selected.artifact.snapshotId);
    expect(ready.consumption?.actualSnapshotId).not.toBe(ready.owner.job.snapshotId);
    expect(ready.executionAvailable).toBe(false);
    const ended = validateDependencyOwner(wire.endedOwner, wire.prepareRequest, ready);
    expect(ended.owner.live).toBe(false);
    expect(ended.owner.job.status).toBe("ownerEnded");
    const impossible = structuredClone(ended);
    impossible.owner.phase = "ready";
    impossible.owner.live = true;
    impossible.owner.cancellationRequested = false;
    expect(() => validateDependencyOwner(impossible)).toThrow();
  });
  it("retains exact consumed history after authenticated withdrawal without granting readiness", () => {
    const receipt = validateDependencyReceipt(wire.withdrawalReceipt, wire.withdrawalCommand);
    expect(receipt.record.state).toBe("withdrawn");
    const result = validateDependencyOverview(wire.withdrawnOverview, wire.overview.projectId, wire.overview);
    expect(result.edges[0].status.selectedInputCurrent).toBe(false);
    expect(result.edges[0].consumption).toEqual(wire.overview.edges[0].consumption);
    expect(result.edges[0].consumption?.historyOnly).toBe(true);
  });
});
