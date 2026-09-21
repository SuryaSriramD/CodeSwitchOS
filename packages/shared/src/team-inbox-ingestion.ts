import type { InboxRecipient, TeamInboxIngestionView } from "./team-inbox";

/** Observed classification cursor; triggerCount is history, never unresolved work. */
export interface TeamSupervisorTriggerScan {
  teamId: string;
  teamRevision: number;
  recipient: InboxRecipient;
  progress: { revision: number; scannedThrough: number; observedQueueBound: number; triggerCount: number; hasMore: boolean };
  createdTriggerId: string | null;
  executionAvailable: false;
}

/** Independent bounded immutable check-key scan. Completion is not check validation. */
export interface CheckInboxDiscovery {
  pass: number;
  scannedKeys: number;
  completedPass: boolean;
  hasMore: boolean;
  disposition: "pendingObservation" | "routed" | "alreadyRouted" | "historicalPlan" | null;
  issue: "discoveryUnavailable" | "invalidBatchKey" | "observationUnavailable" | null;
}
export interface TeamInboxPoll {
  coreInstance: string;
  coreGeneration: number;
  pass: number;
  scannedKeys: number;
  eligibleTeams: number;
  checkpoints: TeamInboxIngestionView[];
  triggerScans: TeamSupervisorTriggerScan[];
  issues: { teamId: string | null; code: "invalidTeamKey" | "teamUnavailable" | "ingestionUnavailable" | "triggerScanUnavailable" }[];
  discoveryHasMore: boolean;
  completedPass: boolean;
  /** Omitted only by historical status producers; coverage is then unavailable. */
  checkDiscovery?: CheckInboxDiscovery;
  executionAvailable: false;
}

/** Coverage observed during one bounded discovery pass; never global freshness. */
export interface TeamInboxSweepCoverage {
  pass: number;
  scannedKeys: number;
  eligibleTeams: number;
  teamsWithBacklog: number;
  triggerTeamsChecked: number;
  teamsWithTriggerBacklog: number;
  /** Historical total observed once per team in this discovery pass. */
  recordedTriggers: number;
  failedTeams: number;
  complete: boolean;
}

export interface TeamInboxIngestionStatus {
  phase: "idle" | "running" | "partial" | "waiting" | "retrying" | "stopped";
  lastBatch: TeamInboxPoll | null;
  coverage: TeamInboxSweepCoverage | null;
  error: "storageUnavailable" | "ownerFenced" | "ownerFailed" | null;
}
