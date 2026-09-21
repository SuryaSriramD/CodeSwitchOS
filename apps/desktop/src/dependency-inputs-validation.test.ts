import { describe, expect, it } from "vitest";
import { artifacts, command, id, overview, owner, readyOwner, receipt } from "./dependency-inputs-test-fixtures";
import {
  validateDependencyArtifacts,
  validateDependencyLookup,
  validateDependencyOverview,
  validateDependencyOwner,
  validateDependencyReceipt,
  validateDependencyRetry
} from "./dependency-inputs-validation";

describe("exact dependency response validation", () => {
  it("accepts selected, withdrawn and invalidated original receipts", () => {
    const selected = receipt();
    expect(validateDependencyReceipt(selected, selected.record.command)).toEqual(selected);
    for (const kind of ["withdraw", "invalidate"] as const) {
      const r = command();
      r.commandId = id(45);
      r.expectedRevision = 1;
      r.operation = kind === "withdraw" ? { kind, expected: selected.record.selection } : {
        kind,
        expected: selected.record.selection,
        reason: "incorrectInput"
      };
      expect(validateDependencyReceipt(receipt(r), r).record.state).toBe(kind === "withdraw" ? "withdrawn" : "invalidated");
    }
  });
  it("rejects changed exact commands, wrong provenance and execution claims", () => {
    for (const mutate of [
      (r: ReturnType<typeof receipt>) => {
        r.record.command.scope.expectedTeamRevision += 1;
      },
      (r: ReturnType<typeof receipt>) => {
        r.source.commandId = "different";
      },
      (r: ReturnType<typeof receipt>) => {
        r.record.selection.artifact.archiveDigest = "0".repeat(64);
      },
      (r: ReturnType<typeof receipt>) => {
        (r.record as { executionAvailable: boolean }).executionAvailable = true;
      },
    ]) {
      const r = receipt();
      mutate(r);
      expect(() => validateDependencyReceipt(r, command())).toThrow();
    }
  });
  it("rejects unknown keys and malformed enum objects", () => {
    expect(() => validateDependencyReceipt({ ...receipt(), authority: true })).toThrow();
    const r = receipt();
    (r.record as unknown as { state: unknown }).state = { selected: null };
    expect(() => validateDependencyReceipt(r)).toThrow();
  });
  it("keeps old selected version valid when a newer publication exists", () => {
    const r = overview(receipt());
    expect(validateDependencyOverview(r, id(1)).edges[0].status.receipt?.record.selection.artifact.revision).toBe(1);
    expect(validateDependencyArtifacts(artifacts(), { scope: r.edges[0].scope, beforeRevision: null }).items[0].pin.revision).toBe(2);
  });
  it("rejects missing or rolled-back previously authenticated edge heads", () => {
    const old = overview(receipt());
    expect(() => validateDependencyOverview(overview(), id(1), old)).toThrow();
    const r = command();
    r.commandId = id(46);
    r.expectedRevision = 1;
    r.operation = { kind: "withdraw", expected: receipt().record.selection };
    expect(() => validateDependencyOverview(old, id(1), overview(receipt(r)))).toThrow();
  });
  it("requires pinned contiguous artifact pages without alias or duplicate entries", () => {
    const request = { scope: artifacts().scope, beforeRevision: 3 };
    expect(validateDependencyArtifacts(artifacts(), request).items).toHaveLength(2);
    const a = artifacts();
    a.items.shift();
    expect(() => validateDependencyArtifacts(a, request)).toThrow();
    const b = artifacts();
    b.items[1] = b.items[0];
    expect(() => validateDependencyArtifacts(b, request)).toThrow();
    const c = artifacts();
    c.items[0].workspaceId = id(99);
    expect(() => validateDependencyArtifacts(c, request)).toThrow();
  });
  it("rejects wrong project and unjustified current selection", () => {
    expect(() => validateDependencyOverview(overview(), id(99))).toThrow();
    const r = overview();
    r.edges[0].status.selectedInputCurrent = true;
    expect(() => validateDependencyOverview(r, id(1))).toThrow();
  });
  it("keeps terminal absence distinct from unseen or in-flight attempts", () => {
    for (const attempt of ["terminal", "inFlight", "unseen"] as const) {
      const r = {
        request: command(),
        receipt: null,
        attempt
      };
      expect(validateDependencyLookup(r, command())).toEqual(r);
    }
    expect(() => validateDependencyLookup({
      request: command(),
      receipt: null,
      attempt: "committed"
    }, command())).toThrow();
  });
  it("rejects history-to-live resurrection and sticky Stop rollback", () => {
    const current = owner();
    current.owner.revision = 2;
    current.owner.live = false;
    current.owner.phase = "ended";
    const next = owner();
    next.owner.revision = 3;
    expect(() => validateDependencyOwner(next, undefined, current)).toThrow();
    current.owner.live = true;
    current.owner.phase = "cancellationRequested";
    current.owner.cancellationRequested = true;
    expect(() => validateDependencyOwner(next, undefined, current)).toThrow();
  });
  it("requires exact owner request and private pending acknowledgment state", () => {
    const r = owner();
    expect(validateDependencyOwner(r, r.request)).toEqual(r);
    r.retryAvailable = true;
    expect(() => validateDependencyOwner(r)).toThrow();
    r.acknowledgementPending = true;
    expect(validateDependencyOwner(r).retryAvailable).toBe(true);
    r.terminalUncertainty = true;
    expect(() => validateDependencyOwner(r)).toThrow();
  });
  it("accepts only the original bounded retry receipt", () => {
    const request = {
      jobId: id(32),
      expectedRevision: 5,
      commandId: id(47)
    };
    expect(validateDependencyRetry({ request, acknowledged: true }, request).acknowledged).toBe(true);
    expect(() => validateDependencyRetry({ request: { ...request, expectedRevision: 6 }, acknowledged: true }, request)).toThrow();
  });
  it("rejects same-revision owner changes and relabelled original physical identity", () => {
    const prior = owner();
    const changed = owner();
    changed.owner.phase = "ready";
    expect(() => validateDependencyOwner(changed, undefined, prior)).toThrow();
    changed.owner.revision = 2;
    changed.owner.job.volumeId = id(99);
    expect(() => validateDependencyOwner(changed, undefined, prior)).toThrow();
  });
  it("requires a genuinely newer immutable source for a newer selection revision", () => {
    const prior = overview(receipt());
    const r = command();
    r.commandId = id(49);
    r.expectedRevision = 1;
    r.operation = { kind: "withdraw", expected: receipt().record.selection };
    const next = overview(receipt(r));
    next.edges[0].status.receipt!.source.eventSequence = prior.edges[0].status.receipt!.source.eventSequence;
    expect(() => validateDependencyOverview(next, id(1), prior)).toThrow();
  });

  it("accepts only a complete original Ready repository", () => {
    const view = readyOwner();
    expect(validateDependencyOwner(view)).toEqual(view);
    const stopped = structuredClone(view);
    stopped.owner.revision += 1;
    stopped.owner.phase = "cancellationRequested";
    stopped.owner.cancellationRequested = true;
    expect(validateDependencyOwner(stopped, undefined, view)).toEqual(stopped);
    stopped.owner.revision += 1;
    stopped.owner.phase = "ended";
    stopped.owner.live = false;
    stopped.owner.job.revision += 1;
    stopped.owner.job.status = "ownerEnded";
    expect(validateDependencyOwner(stopped, undefined, view)).toEqual(stopped);
  });
  it("rejects Ready with incomplete, historical or mismatched consumption", () => {
    for (const mutate of [
      (v: ReturnType<typeof readyOwner>) => {
        v.owner.job.status = "pending";
      },
      (v: ReturnType<typeof readyOwner>) => {
        v.owner.job.status = "ownerEnded";
      },
      (v: ReturnType<typeof readyOwner>) => {
        v.owner.job.stage = "registeringAllocation";
      },
      (v: ReturnType<typeof readyOwner>) => {
        v.consumption = null;
      },
      (v: ReturnType<typeof readyOwner>) => {
        v.consumption!.revision = 4;
        v.consumption!.phase = "preparedEvidence";
      },
      (v: ReturnType<typeof readyOwner>) => {
        v.consumption!.historyOnly = true;
        v.consumption!.source = {
          commandId: "saved",
          eventId: id(70),
          eventSequence: 70,
          revision: 5
        };
      },
      (v: ReturnType<typeof readyOwner>) => {
        v.consumption!.actualSnapshotId = "0".repeat(64);
      },
      (v: ReturnType<typeof readyOwner>) => {
        v.owner.live = false;
      },
    ]) {
      const view = readyOwner();
      mutate(view);
      expect(() => validateDependencyOwner(view)).toThrow();
    }
  });
  it("rejects Ready with Stop, unresolved acknowledgments or terminal uncertainty", () => {
    for (const mutate of [
      (v: ReturnType<typeof readyOwner>) => {
        v.owner.cancellationRequested = true;
      },
      (v: ReturnType<typeof readyOwner>) => {
        v.acknowledgementPending = true;
      },
      (v: ReturnType<typeof readyOwner>) => {
        v.acknowledgementPending = true;
        v.retryAvailable = true;
      },
      (v: ReturnType<typeof readyOwner>) => {
        v.terminalUncertainty = true;
      },
      (v: ReturnType<typeof readyOwner>) => {
        v.owner.error = "Preparation failed";
      },
    ]) {
      const view = readyOwner();
      mutate(view);
      expect(() => validateDependencyOwner(view)).toThrow();
    }
  });
  it("preserves plan title LF, TAB and Unicode without weakening identifiers", () => {
    const view = overview();
    view.edges[0].producerTitle = "Build\nAPI\tcafé";
    view.edges[0].consumerTitle = "Build\t雪 client";
    expect(validateDependencyOverview(view, id(1))).toEqual(view);
    // Rust trim does not treat a BOM as whitespace; preserve the producer contract.
    view.edges[0].producerTitle = "\ufeff";
    expect(validateDependencyOverview(view, id(1))).toEqual(view);
    view.edges[0].scope.producerAssignmentId += "\t";
    expect(() => validateDependencyOverview(view, id(1))).toThrow();
  });
  it("rejects blank, overlong and prohibited-control plan titles", () => {
    for (const title of ["", " \n\t\u0085\u3000", "Bad\rtitle", "Bad\0title", "Bad\u0085title", "雪".repeat(171), "x".repeat(513), "\ud800"]) {
      const view = overview();
      view.edges[0].producerTitle = title;
      expect(() => validateDependencyOverview(view, id(1))).toThrow();
    }
  });

});
