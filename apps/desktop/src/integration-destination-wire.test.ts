import { describe, expect, it } from "vitest";
import { destinationWires, id } from "./integration-candidates-test-fixtures";
import {
  validateCandidateReceipt, validateDestinationSummary, validateDestinationPage,
  validateDestinationStop, destinationRequest,
} from "./integration-candidates-validation";
import { historySha256 } from "./project-history-validation";
import candidateRaw from "./__fixtures__/integration-destination-candidate.json?raw";
import cleanRaw from "./__fixtures__/integration-destination-clean.json?raw";
import dirtyRaw from "./__fixtures__/integration-destination-dirty.json?raw";
import stoppedPlanRaw from "./__fixtures__/integration-destination-stopped-plan.json?raw";
import pagesRaw from "./__fixtures__/integration-destination-pages.json?raw";

const raw = { candidate: candidateRaw, clean: cleanRaw, dirty: dirtyRaw, stoppedPlan: stoppedPlanRaw, pages: pagesRaw };
const hashes = {
  candidate: "a91aeaac6e6b807e2998dc4c22aba4bedc30c8244ba05b56fe792256a3c6e3e3",
  clean: "9477509be00f9ac3bedabb96bc4afeed961ce20cbd43d074a76604e77117e4e1",
  dirty: "86a712c81cacb6fc26a3d9a918e73aa7099589ae32f3ad35ad16e4185efe6658",
  stoppedPlan: "56a395659102d502c561546048a41115343547d41bf5db2f29402b0291347728",
  pages: "1279a112f8417d2b55b5dd64af3d559ed528b35f63e333491ccc45c3d86c758c",
};

describe("actual Rust destination observation wire", () => {
  for (const name of ["candidate", "clean", "dirty", "stoppedPlan", "pages"] as const) {
    it(`preserves and validates the exact ${name} service envelope`, async () => {
      const wire = destinationWires[name];
      expect(await historySha256(raw[name])).toBe(hashes[name]);
      expect(await validateCandidateReceipt(wire.receipt)).toEqual(wire.receipt);
      expect(validateDestinationSummary(wire.summary, wire.receipt)).toEqual(wire.summary);
      let after = 0, previousPath: string | undefined;
      for (const page of wire.pages) {
        expect(validateDestinationPage(page, wire.summary, after, previousPath)).toEqual(page);
        after += page.entries.length;
        previousPath = page.entries.at(-1)?.path;
      }
      expect(after).toBe(wire.summary.totalPaths);
      expect(wire.pages.at(-1)?.nextAfter).toBeNull();
      expect(wire.summary.blockers).toContain("completeChecksUnavailable");
      expect(wire.summary.applicationAvailable).toBe(false);
    });
  }
  it("retains actual dirty, collision, HEAD and index evidence without a historical-index claim", () => {
    const { summary, pages } = destinationWires.dirty;
    expect(summary.headChanged).toBe(true);
    expect(summary.observedHead).toBe("224770d2267160785d74740e28bf689a956939ee");
    expect(summary.indexEntryCount).toBe(2);
    expect(summary.indexHash).toBe("bcecd3f5088958642a379cfba21e13d57c5d8ec6ad1ffc8be5dcf9587bd00191");
    expect(summary.indexComparedToCapture).toBe(false);
    expect(pages[0].entries[0].issues).toEqual(["workingDiffersFromBaseline", "changedSinceCapture", "indexDiffersFromBaseline"]);
    expect(pages[0].entries[1].issues).toContain("pathCollision");
    expect(pages[0].entries[0].capturedWorkingFingerprint).not.toBe(pages[0].entries[0].baseline?.contentHash);
  });
  it("distinguishes actual stopped-plan ineligibility and clean no-change samples", () => {
    expect(destinationWires.stoppedPlan.summary.currentInputsAtObservation).toBe(false);
    expect(destinationWires.stoppedPlan.summary.blockers).toContain("currentInputsUnavailable");
    expect(destinationWires.clean.summary.totalPaths).toBe(0);
    expect(destinationWires.clean.summary.blockers).toEqual(["completeChecksUnavailable"]);
    expect(destinationWires.pages.pages.map(p => p.entries.length)).toEqual([64, 6]);
  });
});

describe("destination response boundaries", () => {
  const wire = destinationWires.dirty;
  it("rejects relabeled project, candidate, revision, merge and content identity", () => {
    for (const patch of [{ projectId: id(90) }, { candidateId: id(91) }, { expectedRevision: 2 }, { expectedMergeDigest: "a".repeat(64) }]) {
      expect(() => validateDestinationSummary({ ...wire.summary, request: { ...wire.summary.request, ...patch } }, wire.receipt)).toThrow();
    }
    expect(() => validateDestinationSummary({ ...wire.summary, candidateContentDigest: "a".repeat(64) }, wire.receipt)).toThrow();
    expect(() => validateDestinationSummary({ ...wire.summary, candidateSource: { ...wire.summary.candidateSource, eventSequence: 1 } }, wire.receipt)).toThrow();
  });
  it("rejects added fields and optimistic atomic, approval, execution or coverage claims", () => {
    for (const patch of [{ destination: "/caller/path" }, { applicationAvailable: true }, { executionAvailable: true }, { atomic: true }, { previewOnly: false }, { indexComparedToCapture: true }, { coverage: "wholeCheckout" }]) {
      expect(() => validateDestinationSummary({ ...wire.summary, ...patch }, wire.receipt)).toThrow();
    }
  });
  it("requires complete ordered blockers including absent check evidence", () => {
    for (const blockers of [[], wire.summary.blockers.slice().reverse(), [...wire.summary.blockers, "completeChecksUnavailable"], ["completeChecksUnavailable"], ["headChanged", "affectedPathsNeedReview", "ready"]]) {
      expect(() => validateDestinationSummary({ ...wire.summary, blockers }, wire.receipt)).toThrow();
    }
    const stopped = destinationWires.stoppedPlan;
    expect(() => validateDestinationSummary({ ...stopped.summary, currentInputsAtObservation: true }, stopped.receipt)).toThrow();
  });
  it("rejects inconsistent HEAD, index absence, counts and widened limits", () => {
    for (const patch of [{ headChanged: false }, { indexHash: null }, { indexEntryCount: 150001 }, { indexConflictPathCount: 3 }, { issuePaths: 3 }, { totalPaths: 50001 }, { limits: { ...wire.summary.limits, pageSize: 65 } }]) {
      expect(() => validateDestinationSummary({ ...wire.summary, ...patch }, wire.receipt)).toThrow();
    }
  });
  it("rejects stale sample identity, skipped pages and inconsistent paging", () => {
    const page = wire.pages[0];
    for (const patch of [{ observationDigest: "b".repeat(64) }, { mergeDigest: "b".repeat(64) }, { candidateId: id(90) }, { projectId: id(90) }, { nextAfter: 1 }, { totalPaths: 3 }, { after: 1 }]) {
      expect(() => validateDestinationPage({ ...page, ...patch }, wire.summary, 0)).toThrow();
    }
    expect(() => validateDestinationPage(page, wire.summary, 1)).toThrow();
  });
  it("rejects duplicate, reversed, oversized and unsafe path pages", () => {
    const page = wire.pages[0];
    expect(() => validateDestinationPage({ ...page, entries: [page.entries[0], page.entries[0]] }, wire.summary, 0)).toThrow();
    expect(() => validateDestinationPage({ ...page, entries: page.entries.slice().reverse() }, wire.summary, 0)).toThrow();
    expect(() => validateDestinationPage({ ...page, entries: Array(65).fill(page.entries[0]) }, wire.summary, 0)).toThrow();
    for (const path of ["../escape", "/absolute", "dir\\alias", "a\u0000b", "x".repeat(4097)]) {
      const changed = structuredClone(page);
      changed.entries[0].path = path;
      expect(() => validateDestinationPage(changed, wire.summary, 0)).toThrow();
    }
    const pages = destinationWires.pages;
    expect(() => validateDestinationPage(pages.pages[1], pages.summary, 64, "zzzz")).toThrow();
  });
  it("rejects contradictory kind, obstruction, change and capture-observation fields", () => {
    for (const patch of [{ destination: null }, { destinationKind: "absent" }, { obstructionPath: "app.txt" }, { change: "added" }, { capturedWorkingObserved: false }, { changedSinceCapture: null }, { changedSinceCapture: false }]) {
      const page = structuredClone(wire.pages[0]);
      const entry = { ...page.entries[0], ...patch };
      expect(() => validateDestinationPage({ ...page, entries: [entry, page.entries[1]] }, wire.summary, 0)).toThrow();
    }
  });
  it("rejects missing or duplicated dirty/collision issues", () => {
    for (const entryIndex of [0, 1]) {
      const page = structuredClone(wire.pages[0]);
      page.entries[entryIndex].issues = [];
      expect(() => validateDestinationPage(page, wire.summary, 0)).toThrow();
    }
    const page = structuredClone(wire.pages[0]);
    page.entries[0].issues.push(page.entries[0].issues[0]);
    expect(() => validateDestinationPage(page, wire.summary, 0)).toThrow();
  });
  it("rejects duplicate or contradictory Git index stages and flags", () => {
    const page = wire.pages[0], original = page.entries[0].index[0];
    for (const index of [[original, original], [original, { ...original, stage: 1 }], [{ ...original, stage: 4 }], [{ ...original, assumeValid: "yes" }], [{ ...original, gitObjectId: "a".repeat(64) }]]) {
      expect(() => validateDestinationPage({ ...page, entries: [{ ...page.entries[0], index }, page.entries[1]] }, wire.summary, 0)).toThrow();
    }
  });
  it("requires the exact original request for cancellation acknowledgement", () => {
    const request = destinationRequest(wire.receipt);
    expect(validateDestinationStop({ request, stopRequested: true }, request)).toEqual({ request, stopRequested: true });
    expect(() => validateDestinationStop({ request: { ...request, candidateId: id(90) }, stopRequested: true }, request)).toThrow();
    expect(() => validateDestinationStop({ request, stopRequested: false }, request)).toThrow();
    expect(() => validateDestinationStop({ request, stopRequested: true, completed: true }, request)).toThrow();
  });
});
