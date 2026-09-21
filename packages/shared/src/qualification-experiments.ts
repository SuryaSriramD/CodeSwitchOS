/** Original reservation facts, never current workspace progress or authority. */
export interface QualificationExperimentReservation {
  experimentId: string; commandId: string; volumeId: string; workspaceId: string;
  phase: "reserved"; reservedAtMs: number; reservedDiskMib: 256;
  provider: "codex"; runtimeVersion: string; candidateTemplateDigest: string; fixtureManifestDigest: string;
  executionAvailable: false; nativeEffectsStarted: false; capacityPhysicallyAllocated: false;
  source: { commandId: "qualification-experiment-capacity-reserved-v1"; eventId: string; eventSequence: number; revision: 1 };
}
export interface QualificationExperimentView {
  revision: number; maxActiveOrUnresolved: 1; diskPolicyCapMib: 256;
  reserved: QualificationExperimentReservation | null;
}
