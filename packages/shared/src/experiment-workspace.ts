/** Authenticated, path-free saved facts. These DTOs never reconstruct an effect owner. */
export type ExperimentWorkspacePhase =
  | "intent" | "allocationStarted" | "allocationObserved" | "preparationStarted"
  | "preparedEvidence" | "reconciliationRequired" | "stoppedBeforeEffects";

export interface ExperimentWorkspaceSource {
  commandId: string;
  eventId: string;
  eventSequence: number;
  revision: number;
}

export interface ExperimentWorkspaceIdentity {
  experimentId: string;
  volumeId: string;
  workspaceId: string;
  reservationDigest: string;
  candidateTemplateDigest: string;
  fixtureManifestDigest: string;
  reservedDiskMib: 256;
  /** Original reservation core, which may differ from the current reader. */
  coreInstance: string;
  coreGeneration: number;
}

export interface ExperimentWorkspaceReservation {
  commandId: string;
  identity: ExperimentWorkspaceIdentity;
  source: ExperimentWorkspaceSource;
}

export interface ExperimentWorkspaceJournal {
  revision: number;
  phase: ExperimentWorkspacePhase;
  allocationMayHaveStarted: boolean;
  preparationMayHaveStarted: boolean;
  allocationDigest: string | null;
  preparationDigest: string | null;
  preparationFixtureManifestDigest: string | null;
  stopRequested: boolean;
  source: ExperimentWorkspaceSource;
}

export interface ExperimentWorkspaceView {
  state: "empty" | "reservedWithoutJournal" | "savedJournal";
  readCoreInstance: string;
  readCoreGeneration: number;
  reservationRevision: 0 | 1;
  reserved: ExperimentWorkspaceReservation | null;
  journal: ExperimentWorkspaceJournal | null;
  executionAvailable: false;
}
