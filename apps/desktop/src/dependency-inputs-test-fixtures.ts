import type {
  DependencyArtifactPin,
  DependencyArtifactsView,
  DependencyCommand,
  DependencyOverview,
  DependencyOwnerView,
  DependencyReceipt,
  DependencyScope,
  PrepareDependencyRequest,
} from "@codeswitchos/shared";
export const id = (n: number) => `00000000-0000-0000-0000-${n.toString(16).padStart(12, "0")}`;
export const scope: DependencyScope = {
  selection: {
    expectedProjectId: id(1),
    expectedTeamId: id(2),
    expectedSelectionRevision: 1
  },
  expectedProjectRevision: 1,
  expectedTeamRevision: 3,
  approvedPlanRevision: 1,
  approvedPlanHash: "a".repeat(64),
  producerAssignmentId: id(3),
  producerAssignmentGeneration: 1,
  consumerAssignmentId: id(4),
  consumerAssignmentGeneration: 1,
};
export const artifact = (revision = 1): DependencyArtifactPin => ({
  artifactId: id(10 + revision),
  revision,
  snapshotId: "c".repeat(64),
  captureDigest: "d".repeat(64),
  archiveDigest: "e".repeat(64),
  workingTreeDigest: "f".repeat(64),
});
export const command = (): DependencyCommand => ({
  commandId: id(20),
  scope: structuredClone(scope),
  expectedRevision: 0,
  operation: { kind: "select", artifact: artifact() }
});
export const receipt = (request = command()): DependencyReceipt => ({
  record: {
    revision: request.expectedRevision + 1,
    edgeId: id(21),
    command: structuredClone(request),
    selection: request.operation.kind === "select" ? {
      edgeId: id(21),
      revision: request.expectedRevision + 1,
      commandId: request.commandId,
      artifact: request.operation.artifact
    } : request.operation.expected,
    artifactSource: {
      publication: {
        commandId: "artifact-publication",
        eventId: id(22),
        eventSequence: 20,
        revision: 6
      },
      jobId: id(23),
      workspaceId: id(24),
      baseline: {
        captureId: id(25),
        revision: 1,
        snapshotId: "b".repeat(64),
        captureDigest: "b".repeat(64),
        source: {
          commandId: "capture",
          eventId: id(26),
          eventSequence: 10,
          revision: 1
        },
      },
    },
    provenance: {
      actor: "user",
      coreInstance: id(27),
      coreGeneration: 1
    },
    state: request.operation.kind === "select" ? "selected" : request.operation.kind === "withdraw" ? "withdrawn" : "invalidated",
    executionAvailable: false,
  },
  source: {
    commandId: `artifact-dependency-command:${request.commandId}`,
    eventId: id(28 + request.expectedRevision),
    eventSequence: 30 + request.expectedRevision,
    revision: request.expectedRevision + 1
  },
  duplicate: false,
});
export const overview = (saved: DependencyReceipt | null = null): DependencyOverview => ({
  projectId: id(1),
  projectRevision: 1,
  executionAvailable: false,
  edges: [{
    scope: structuredClone(scope),
    producerTitle: "Build API",
    consumerTitle: "Build client",
    producerWorkspaceId: id(24),
    consumerJobId: null,
    captureSelectionRevision: 1,
    status: {
      receipt: saved,
      selectedInputCurrent: saved?.record.state === "selected",
      consumptionRequired: true,
      executionAvailable: false
    },
    consumption: null
  }],
});
export const artifacts = (): DependencyArtifactsView => ({
  scope: structuredClone(scope),
  workspaceId: id(24),
  items: [2, 1].map(n => ({
    pin: artifact(n),
    jobId: id(23),
    workspaceId: id(24),
    fileCount: 2,
    rawBytes: 30,
    lifecycleSettled: true
  })),
  nextBeforeRevision: null,
  executionAvailable: false
});
export const preparation = (): PrepareDependencyRequest => ({
  scope: structuredClone(scope),
  selected: receipt().record.selection,
  preparation: {
    commandId: id(31),
    selection: structuredClone(scope.selection),
    approvedPlanRevision: 1,
    approvedPlanHash: scope.approvedPlanHash,
    assignmentId: scope.consumerAssignmentId,
    assignmentGeneration: 1,
    expectedCaptureSelectionRevision: 1,
    expectedRevision: 0
  },
});
export const owner = (request = preparation()): DependencyOwnerView => ({
  request: structuredClone(request),
  owner: {
    revision: 1,
    job: {
      revision: 1,
      jobId: id(32),
      request: structuredClone(request.preparation),
      projectId: id(1),
      teamId: id(2),
      captureId: id(25),
      snapshotId: "b".repeat(64),
      captureDigest: "b".repeat(64),
      workspaceId: id(33),
      volumeId: id(34),
      volumeSizeMib: 4096,
      stage: "journaled",
      status: "pending",
      executionEligible: false,
      originatingCore: id(27),
      originatingGeneration: 1
    },
    phase: "preparing",
    live: true,
    cancellationRequested: false,
    error: null,
  },
  consumption: null,
  acknowledgementPending: false,
  retryAvailable: false,
  terminalUncertainty: false,
  executionAvailable: false,
});

export const readyOwner = (): DependencyOwnerView => {
  const view = owner();
  view.owner.revision = 8;
  view.owner.job.revision = 7;
  view.owner.job.stage = "prepared";
  view.owner.job.status = "prepared";
  view.owner.phase = "ready";
  view.consumption = {
    jobId: view.owner.job.jobId,
    workspaceId: view.owner.job.workspaceId,
    revision: 5,
    phase: "prepared",
    originalCaptureId: view.owner.job.captureId,
    originalSnapshotId: view.owner.job.snapshotId,
    actualSnapshotId: view.request.selected.artifact.snapshotId,
    actualCaptureDigest: view.request.selected.artifact.captureDigest,
    historyOnly: false,
    source: null,
    executionAvailable: false,
  };
  return view;
};
