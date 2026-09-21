import type { ExperimentWorkspaceJournal, ExperimentWorkspacePhase, ExperimentWorkspaceReservation, ExperimentWorkspaceSource, ExperimentWorkspaceView } from "@codeswitchos/shared";

const uuid = (v: unknown): v is string => typeof v === "string" && /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(v) && v !== "00000000-0000-0000-0000-000000000000";
const digest = (v: unknown) => typeof v === "string" && /^[0-9a-f]{64}$/.test(v);
const positive = (v: unknown) => Number.isSafeInteger(v) && Number(v) > 0;
function valid(ok: unknown): asserts ok { if (!ok) throw new Error("Invalid workspace history"); }
const same = (a: unknown, b: unknown) => JSON.stringify(a) === JSON.stringify(b);

function source(value: ExperimentWorkspaceSource, commandId: string, revision: number): ExperimentWorkspaceSource {
  valid(value && value.commandId === commandId && value.revision === revision && uuid(value.eventId) && positive(value.eventSequence));
  return { commandId, eventId: value.eventId, eventSequence: value.eventSequence, revision };
}

const phases: Record<ExperimentWorkspacePhase, readonly ExperimentWorkspacePhase[]> = {
  intent: ["allocationStarted", "stoppedBeforeEffects"],
  allocationStarted: ["allocationObserved", "reconciliationRequired"],
  allocationObserved: ["preparationStarted", "reconciliationRequired"],
  preparationStarted: ["preparedEvidence", "reconciliationRequired"],
  preparedEvidence: ["reconciliationRequired"],
  reconciliationRequired: ["reconciliationRequired"],
  stoppedBeforeEffects: [],
};

/** Bounded reachability allows skipped reads, while rejecting regressions or
 * impossible extra revisions. Reconciliation has only one subsequent Stop. */
function reachable(from: ExperimentWorkspacePhase, stopped: boolean, next: ExperimentWorkspaceJournal, steps: number): boolean {
  if (steps === 0) return from === next.phase && stopped === next.stopRequested;
  if (stopped) return false;
  return phases[from].some(phase => {
    const stops = phase === "stoppedBeforeEffects" || from === "preparedEvidence" || from === "reconciliationRequired"
      ? [true] : phase === "reconciliationRequired" ? [false, true] : [false];
    return stops.some(stop => reachable(phase, stop, next, steps - 1));
  });
}

/** Whitelist fixed fields before comparison or retention; native receipts remain
 * the source of authentication. Validation does not confer native authority. */
export function validateExperimentWorkspace(value: ExperimentWorkspaceView, previous: ExperimentWorkspaceView | null): ExperimentWorkspaceView {
  valid(value && value.executionAvailable === false && uuid(value.readCoreInstance) && positive(value.readCoreGeneration));
  valid((value.state === "empty" && value.reservationRevision === 0 && value.reserved === null && value.journal === null)
    || (value.state === "reservedWithoutJournal" && value.reservationRevision === 1 && value.reserved !== null && value.journal === null)
    || (value.state === "savedJournal" && value.reservationRevision === 1 && value.reserved !== null && value.journal !== null));
  let reserved: ExperimentWorkspaceReservation | null = null;
  let journal: ExperimentWorkspaceJournal | null = null;
  if (value.reserved !== null) {
    const r = value.reserved; const i = r.identity;
    valid(i && [r.commandId, i.experimentId, i.volumeId, i.workspaceId, i.coreInstance].every(uuid)
      && new Set([r.commandId, i.experimentId, i.volumeId, i.workspaceId]).size === 4
      && i.reservedDiskMib === 256 && positive(i.coreGeneration) && i.coreGeneration <= value.readCoreGeneration
      && (i.coreGeneration !== value.readCoreGeneration || i.coreInstance === value.readCoreInstance)
      && [i.reservationDigest, i.candidateTemplateDigest, i.fixtureManifestDigest].every(digest));
    reserved = { commandId: r.commandId, identity: { experimentId: i.experimentId, volumeId: i.volumeId, workspaceId: i.workspaceId,
      reservationDigest: i.reservationDigest, candidateTemplateDigest: i.candidateTemplateDigest, fixtureManifestDigest: i.fixtureManifestDigest,
      reservedDiskMib: 256, coreInstance: i.coreInstance, coreGeneration: i.coreGeneration },
      source: source(r.source, "qualification-experiment-capacity-reserved-v1", 1) };
  }
  if (value.journal !== null) {
    const j = value.journal;
    valid(reserved && positive(j.revision) && j.revision <= 8 && Object.hasOwn(phases, j.phase)
      && typeof j.allocationMayHaveStarted === "boolean" && typeof j.preparationMayHaveStarted === "boolean" && typeof j.stopRequested === "boolean"
      && (j.allocationDigest === null || digest(j.allocationDigest)) && (j.preparationDigest === null || digest(j.preparationDigest))
      && (j.preparationDigest === null ? j.preparationFixtureManifestDigest === null : j.preparationFixtureManifestDigest === reserved.identity.fixtureManifestDigest)
      && (!j.preparationMayHaveStarted || (j.allocationMayHaveStarted && j.allocationDigest !== null))
      && (j.allocationDigest === null || j.allocationMayHaveStarted)
      && (j.preparationDigest === null || (j.allocationDigest !== null && j.preparationMayHaveStarted)));
    valid(reachable("intent", false, j, j.revision - 1));
    switch (j.phase) {
      case "intent": valid(!j.allocationMayHaveStarted); break;
      case "allocationStarted": valid(j.allocationMayHaveStarted && !j.preparationMayHaveStarted && j.allocationDigest === null); break;
      case "allocationObserved": valid(j.allocationDigest !== null && !j.preparationMayHaveStarted); break;
      case "preparationStarted": valid(j.allocationDigest !== null && j.preparationMayHaveStarted && j.preparationDigest === null); break;
      case "preparedEvidence": valid(j.preparationDigest !== null); break;
      case "reconciliationRequired": valid(j.allocationMayHaveStarted && (!j.preparationMayHaveStarted || j.revision >= 5)); break;
      case "stoppedBeforeEffects": valid(!j.allocationMayHaveStarted); break;
    }
    const receipt = source(j.source, `experiment-workspace:${reserved.identity.experimentId}:${j.revision}`, j.revision);
    valid(receipt.eventSequence >= reserved.source.eventSequence + j.revision && receipt.eventId !== reserved.source.eventId);
    journal = { revision: j.revision, phase: j.phase, allocationMayHaveStarted: j.allocationMayHaveStarted,
      preparationMayHaveStarted: j.preparationMayHaveStarted, allocationDigest: j.allocationDigest,
      preparationDigest: j.preparationDigest, preparationFixtureManifestDigest: j.preparationFixtureManifestDigest,
      stopRequested: j.stopRequested, source: receipt };
  }
  if (previous) {
    valid(value.readCoreGeneration >= previous.readCoreGeneration
      && (value.readCoreGeneration !== previous.readCoreGeneration || value.readCoreInstance === previous.readCoreInstance));
    if (previous.reserved) valid(same(reserved, previous.reserved));
    if (previous.journal) {
      const old = previous.journal;
      valid(journal && journal.revision >= old.revision);
      if (journal.revision === old.revision) valid(same(journal, old));
      else {
        valid(reachable(old.phase, old.stopRequested, journal, journal.revision - old.revision)
          && journal.source.eventSequence >= old.source.eventSequence + journal.revision - old.revision && journal.source.eventId !== old.source.eventId
          && (!old.allocationMayHaveStarted || journal.allocationMayHaveStarted) && (!old.preparationMayHaveStarted || journal.preparationMayHaveStarted)
          && (old.allocationDigest === null || journal.allocationDigest === old.allocationDigest)
          && (old.preparationDigest === null || journal.preparationDigest === old.preparationDigest));
      }
    }
  }
  return { state: value.state, readCoreInstance: value.readCoreInstance, readCoreGeneration: value.readCoreGeneration,
    reservationRevision: value.reservationRevision, reserved, journal, executionAvailable: false };
}
