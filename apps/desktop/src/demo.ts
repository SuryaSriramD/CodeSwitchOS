import { createFileEvidenceApi } from "./file-evidence-api";
import { createChatExportApi } from "./chat-export-api";
import { createSourceControlApi } from "./source-control-api";
import { createOfflineBackupApi } from "./offline-backup-api";
import { createWorkerInputApi } from "./worker-input-api";
import { createProjectConversationsApi } from "./project-conversations-api";
import { createSupervisorDispatchApi } from "./supervisor-dispatch-api";
import { createIntegrationCandidatesApi } from "./integration-candidates-api";
import { createDependencyInputsApi } from "./dependency-inputs-api";
import { createSkillsHubApi } from "./skills-hub-api";
import { createNativeExperimentApi } from "./native-experiment-api";
import type {
  Agent,
  AppSnapshot,
  ConnectionObservation,
  ConnectionRegistry,
  CoordinatorApi,
  EvidenceEvent,
  Provider,
  TeamSession,
} from "@codeswitchos/shared";

/** Browser-only fixture. It never persists, reads a repository, or calls a provider. */
export function createDemoApi(): CoordinatorApi {
  const connections: ConnectionRegistry = { revision: 0, connections: [] };
  const fixtureAccount = (provider: Provider): ConnectionObservation => ({
    provider,
    installed: true,
    version: "fixture-1",
    authentication: "authenticated",
    authMode: "subscription",
    accountFingerprint: `preview-${provider}-subscription`,
    accountLabel: `Example ${provider === "claude" ? "Claude" : "Codex"} account (fixture)`,
    observedAt: new Date().toISOString(),
    billingSource: "unknown",
    credentialPrecedenceVerified: false,
    executionEligible: false,
    detail:
      "Synthetic browser fixture. No local account was inspected and no native login, logout, inference, or history import was attempted.",
  });
  const assertRegistryRevision = (revision: number) => {
    if (revision !== connections.revision)
      throw new Error(
        "Connection registry changed. Refresh connections and check the account again.",
      );
  };
  const snapshot: AppSnapshot = {
    revision: 0,
    mode: "simulation",
    storage: "memory",
    project: null,
    team: null,
    events: [],
    deliveries: [],
    capabilities: [
      {
        id: "simulation",
        name: "Supervisor coordination simulation",
        status: "available",
        detail:
          "Explore plan approval, evidence, peer updates, stop, and supervisor recovery with deterministic fixtures.",
      },
      {
        id: "native-execution",
        name: "Native provider execution",
        status: "unavailable",
        detail:
          "Real execution requires qualified adapters, authentication, billing provenance, and enforced permission boundaries.",
      },
      {
        id: "storage",
        name: "Encrypted project persistence",
        status: "unavailable",
        detail:
          "Browser preview uses memory only. Reloading this page clears all preview data.",
      },
      {
        id: "integration",
        name: "Apply combined changes",
        status: "unavailable",
        detail:
          "Exact artifact integration and journaled adoption are not available in this simulation. No project files are changed.",
      },
      {
        id: "skills",
        name: "Skills Hub and approved learning",
        status: "unavailable",
        detail:
          "Bundle quarantine, evaluation, version approval, and rollback are planned capabilities.",
      },
      {
        id: "continuity",
        name: "Verified provider handoff",
        status: "unavailable",
        detail:
          "Cross-provider checkpoint verification and native resume have not been qualified in this preview.",
      },
    ],
  };

  const copy = () => structuredClone(snapshot);
  const assertRevision = (revision: number) => {
    if (revision !== snapshot.revision)
      throw new Error(
        "This view is out of date. Refresh the workspace before trying again.",
      );
  };
  const team = (): TeamSession => {
    if (!snapshot.team) throw new Error("Create and confirm a plan first.");
    return snapshot.team;
  };
  const commit = () => {
    snapshot.revision += 1;
    return copy();
  };
  const record = (
    actor: Agent | null,
    kind: EvidenceEvent["kind"],
    title: string,
    detail: string,
    requiredContext = false,
  ) => {
    const sequence = snapshot.events.length + 1;
    const event: EvidenceEvent = {
      id: `preview-event-${sequence}`,
      sequence,
      timestamp: new Date().toISOString(),
      actorId: actor?.id ?? "core",
      actorName: actor?.name ?? "Coordinator",
      kind,
      title,
      detail,
      simulation: true,
      teamId: snapshot.team?.id ?? null,
      conversationId: snapshot.team ? `simulation:${snapshot.team.id}` : null,
      sourceRevision: snapshot.revision + 1,
      requiredContext,
    };
    snapshot.events.push(event);
    return event;
  };
  const makeAgent = (
    id: string,
    name: string,
    role: Agent["role"],
    provider: Provider,
  ): Agent => ({
    id,
    name,
    role,
    provider,
    status: "idle",
    generation: 1,
    currentTask:
      role === "supervisor"
        ? "Waiting for your plan approval"
        : "Assignment proposed; execution not admitted",
    contextWatermark: snapshot.events.length,
  });

  return {
    transport: "browser-preview",
    ...createSourceControlApi(null),
    ...createOfflineBackupApi(async () => { throw new Error("Offline backup and recovery require the native application and an existing application key."); }),
    ...createNativeExperimentApi(null),
    ...createProjectHistoryApi(null),
    ...createChatArchiveApi(null),
    ...createNativeProcessEvidenceApi(null),
    ...createNativeCheckEvidenceApi(null),
    ...createFileEvidenceApi(null),
    ...createChatExportApi(null),
    ...createSkillsHubApi(null),
    ...createDependencyInputsApi(null),
    ...createIntegrationCandidatesApi(null),
    ...createWorkerInputApi(null),
    ...createProjectConversationsApi(null),
    ...createSupervisorDispatchApi(null),
    async getProjectCheckCatalog() { throw new Error("Project check catalog is unavailable in browser preview."); },
    async changeProjectCheckCatalog() { throw new Error("Project check approval is unavailable in browser preview."); },
    async getProjectCheckReceipt() { throw new Error("Project check receipts are unavailable in browser preview."); },
    async getProjectCheckHistory() { throw new Error("Project check history is unavailable in browser preview."); },
    async inspectExperimentSigning() { throw new Error("Signing inspection is unavailable in browser preview."); },
    async getExperimentWorkspace() { throw new Error("Experiment workspace history is unavailable in browser preview."); },
    async getQualificationExperiments() { throw new Error("Qualification experiment status is unavailable in browser preview."); },
    async startManagedRuntimeProbe() { throw new Error("Managed runtime probes are unavailable in browser preview."); },
    async stopManagedRuntimeProbe() { throw new Error("Managed runtime probes are unavailable in browser preview."); },
    async getManagedRuntimeProbe() { throw new Error("Managed runtime probes are unavailable in browser preview."); },
    async getWorkspaceRecovery() { throw new Error("Workspace recovery requires the native desktop app."); },
    async getWorkspaceRecoveryReceipt() { throw new Error("Workspace recovery requires the native desktop app."); },
    async cancelUnstartedWorkspace() { throw new Error("Workspace recovery requires the native desktop app."); },
    async chooseLocalProjectFolder() { throw new Error("Choosing a local project folder requires the native desktop app."); },
    async getProjectCatalog() { throw new Error("Saved local projects require the native desktop app."); },
    async openLocalProject() { throw new Error("Saved local projects require the native desktop app."); },
    async getProjectOpenReceipt() { throw new Error("Saved local projects require the native desktop app."); },
    async getProjectEvidence(request) {
      if (snapshot.project?.id !== request.expectedProjectId || snapshot.revision !== request.expectedProjectRevision) throw new Error("Project selection changed.");
      const query = request.query.trim().toLocaleLowerCase();
      return { projectId: request.expectedProjectId, projectRevision: request.expectedProjectRevision, events: structuredClone(snapshot.events.filter(event => `${event.title} ${event.detail} ${event.actorName}`.toLocaleLowerCase().includes(query)).slice(0, 100)) };
    },
    async getProjectDiff() { throw new Error("Project diff requires the native desktop app."); },
    async getProjectFileDiff() { throw new Error("Project diff requires the native desktop app."); },
    async getProductionPlan() {
      throw new Error(
        "Production plan records require the native desktop application. Browser preview does not create plan authority.",
      );
    },
    async createProductionTeam() {
      throw new Error(
        "Production plan records require the native desktop application.",
      );
    },
    async finishProductionTeam() {
      throw new Error(
        "Production plan records require the native desktop application.",
      );
    },
    async saveProductionDraft() {
      throw new Error(
        "Production plan records require the native desktop application.",
      );
    },
    async approveProductionPlan() {
      throw new Error(
        "Production plan records require the native desktop application.",
      );
    },
    async previewContext() {
      throw new Error(
        "Context compilation requires the native Rust application. No browser package was substituted.",
      );
    },
    externalCredentials: null,
    githubPublicationCredentials: null,
    githubPublicationConsent: null,
    externalConsent: null,
    externalBroker: null,
    externalHistory: null,
    githubPublication: null,
    githubIssueTasks: null,
    githubPublicationWorkflow: null,
    async getConnections() {
      return structuredClone(connections);
    },
    async inspectCodexRuntime() {
      throw new Error("Runtime inspection requires the native desktop app.");
    },
    async getRuntimeInspection() {
      throw new Error("Saved runtime inspection requires the native desktop app.");
    },
    async getRuntimeInspectionHistory() {
      throw new Error("Saved runtime inspection history requires the native desktop app.");
    },
    async reconcileTeamInbox() {
      throw new Error("Shared team evidence requires the native desktop app.");
    },
    async getTeamInboxRecipients() {
      throw new Error("Shared team recipients require the native desktop app.");
    },
    async getTeamInbox() {
      throw new Error("Shared team inboxes require the native desktop app.");
    },
    async previewTeamContext() {
      throw new Error("Production context preview requires the native desktop app.");
    },
    async getTeamInboxIngestionStatus() {
      throw new Error("Production context sync requires the native desktop app.");
    },
    async readTeamEvidence() {
      throw new Error("Production evidence retrieval requires the native desktop app.");
    },
    async inspectConnection(provider) {
      return fixtureAccount(provider);
    },
    async connectProvider(input, revision) {
      assertRegistryRevision(revision);
      const observed = fixtureAccount(input.provider);
      if (
        input.expectedFingerprint !== observed.accountFingerprint ||
        input.expectedRuntimeVersion !== observed.version
      )
        throw new Error(
          "The account or runtime changed since preview. Check the account again before connecting.",
        );
      const previous = connections.connections.find(
        (connection) => connection.provider === input.provider,
      );
      connections.connections = connections.connections.filter(
        (connection) => connection.provider !== input.provider,
      );
      connections.connections.push({
        id: previous?.id ?? `preview-connection-${input.provider}`,
        provider: input.provider,
        accountFingerprint: input.expectedFingerprint,
        accountLabel: observed.accountLabel,
        authMode: observed.authMode,
        version: input.expectedRuntimeVersion,
        connectedAt: observed.observedAt,
        lastObservedAt: observed.observedAt,
        status: "connected",
        generation: (previous?.generation ?? 0) + 1,
        executionEligible: false,
        detail:
          "Sample app binding only. Browser data is memory-only; provider execution remains unavailable.",
      });
      connections.revision += 1;
      return structuredClone(connections);
    },
    async disconnectProvider(provider, revision) {
      assertRegistryRevision(revision);
      const connection = connections.connections.find(
        (entry) => entry.provider === provider,
      );
      if (!connection || connection.status !== "connected")
        throw new Error("No active app binding exists for this provider.");
      connection.status = "disconnected";
      connection.generation += 1;
      connection.detail =
        "Sample app binding disconnected. No official provider logout was performed.";
      connections.revision += 1;
      return structuredClone(connections);
    },
    async getSnapshot() {
      return copy();
    },
    async getStartupStatus() {
      return { phase: "ready", attempt: 0, error: null };
    },
    async retryStartup() {
      return { phase: "ready", attempt: 0, error: null };
    },
    async cancelStartup() {
      throw new Error("Startup cancellation requires the native desktop app.");
    },
    async getSupervisorInstructions() {
      throw new Error("Supervisor history is unavailable in browser preview.");
    },
    async getWorkerQualification() {
      throw new Error("Native qualification history is unavailable in browser preview.");
    },
    async getWorkerLaunches() {
      throw new Error("Native worker preparation requires the desktop app.");
    },
    async getWorkerToolScopeContext() { throw new Error("Worker tool scopes require the native desktop app."); },
    async setWorkerToolScope() { throw new Error("Worker tool scopes require the native desktop app."); },
    async getWorkerToolScopeReceipt() { throw new Error("Worker tool scopes require the native desktop app."); },
    async getWorkerToolScopeHistory() { throw new Error("Worker tool scopes require the native desktop app."); },
    async getWorkerToolScopeStatus() { throw new Error("Worker tool scopes require the native desktop app."); },
    async prepareWorkerTurn() {
      throw new Error("Native worker preparation requires the desktop app.");
    },
    async getWorkerTurns() {
      throw new Error("Native turn confirmation requires the desktop app.");
    },
    async getWorkerHistory() {
      throw new Error("Saved worker history requires the native desktop app.");
    },
    async confirmWorkerTurn() {
      throw new Error("Native turn confirmation requires the desktop app.");
    },
    async stopWorkerTurn() {
      throw new Error("Native turn cancellation requires the desktop app.");
    },
    async getToolApprovals() {
      throw new Error("Tool decisions require the native desktop app.");
    },
    async getToolApprovalHistory() {
      throw new Error("Tool history requires the native desktop app.");
    },
    async decideToolRequest() {
      throw new Error("Tool decisions require the native desktop app.");
    },
    async getRecoveryStatus() {
      throw new Error("Saved history recovery requires the native desktop app.");
    },
    async getWorkspacePreparations() {
      throw new Error("Managed workspaces require the native desktop app.");
    },
    async prepareAssignmentWorkspace() {
      throw new Error("Managed workspaces require the native desktop app.");
    },
    async cancelWorkspacePreparation() {
      throw new Error("Managed workspaces require the native desktop app.");
    },
    async retryRecovery() {
      throw new Error("Saved history recovery requires the native desktop app.");
    },
    async getProjectBaseline() {
      throw new Error(
        "Encrypted project snapshots require the native desktop app.",
      );
    },
    async captureProjectBaseline() {
      throw new Error(
        "Encrypted project snapshots require the native desktop app.",
      );
    },
    async createProject(input, revision) {
      assertRevision(revision);
      if (!input.name.trim() || !input.rootPath.trim().startsWith("/"))
        throw new Error("Enter a project name and an absolute local path.");
      if (snapshot.project)
        throw new Error(
          "This preview supports one project. Reload to start a different one.",
        );
      snapshot.project = {
        id: "preview-project",
        name: input.name.trim(),
        rootPath: input.rootPath.trim(),
        createdAt: new Date().toISOString(),
      };
      record(
        null,
        "system",
        "Simulation project opened",
        "This browser preview holds state in memory. No repository files were read or changed.",
      );
      return commit();
    },
    async proposeDemoPlan(input, revision) {
      assertRevision(revision);
      if (!snapshot.project)
        throw new Error("Create a project before drafting a plan.");
      if (!input.objective.trim())
        throw new Error("Describe the objective first.");
      if (
        snapshot.team &&
        !["draft", "stopped", "completed"].includes(snapshot.team.status)
      )
        throw new Error("Stop the current team before drafting another plan.");
      const previousGeneration = snapshot.team?.supervisor.generation ?? 0;
      const supervisor = makeAgent(
        "supervisor",
        "Supervisor",
        "supervisor",
        input.supervisorProvider,
      );
      supervisor.status = "planning";
      supervisor.generation = previousGeneration + 1;
      const workers = [
        makeAgent("worker-a", "Worker A", "worker", input.workerProviders[0]),
        makeAgent("worker-b", "Worker B", "worker", input.workerProviders[1]),
      ];
      snapshot.team = {
        id: `preview-team-${snapshot.revision + 1}`,
        status: "draft",
        objective: input.objective.trim(),
        supervisor,
        workers,
        simulationStep: 0,
        plan: {
          revision: snapshot.revision + 1,
          status: "draft",
          assignments: [
            {
              id: "assignment-a",
              title: "Define the service contract",
              scope: [
                "Service interface and behavior",
                "Contract artifact and focused tests",
              ],
              acceptanceChecks: [
                "Contract behavior matches the objective",
                "Interface changes have focused coverage",
              ],
              dependsOn: [],
              workerId: "worker-a",
            },
            {
              id: "assignment-b",
              title: "Build the client experience",
              scope: [
                "Client flow and states",
                "Consume the approved service contract",
              ],
              acceptanceChecks: [
                "Client handles success and error states",
                "Client uses the exact contract version",
              ],
              dependsOn: ["assignment-a"],
              workerId: "worker-b",
            },
          ],
        },
      };
      snapshot.deliveries = [];
      record(
        supervisor,
        "declared",
        "A two-worker plan is ready for review",
        "Fixed simulation assignments illustrate separate scopes and a dependency. No model analyzed the objective. Worker execution waits for your confirmation.",
      );
      return commit();
    },
    async confirmPlan(revision) {
      assertRevision(revision);
      const current = team();
      if (current.plan.status !== "draft" || current.status !== "draft")
        throw new Error("Only the current draft can be confirmed.");
      current.plan.status = "approved";
      current.status = "running";
      current.supervisor.status = "working";
      current.supervisor.currentTask =
        "Collecting worker evidence and tracking shared dependencies";
      current.workers.forEach((worker, index) => {
        worker.assignmentId = current.plan.assignments[index].id;
        worker.status = "working";
        worker.currentTask = current.plan.assignments[index].title;
      });
      record(
        null,
        "system",
        "Plan confirmed; simulated assignments admitted",
        `Plan revision ${current.plan.revision} was confirmed by the user. No provider processes or repository mutations were started.`,
      );
      return commit();
    },
    async advanceSimulation(revision) {
      assertRevision(revision);
      const current = team();
      if (current.status !== "running")
        throw new Error(
          "Confirm the plan and keep the team running to advance the simulation.",
        );
      current.simulationStep += 1;
      const [a, b] = current.workers;
      if (current.simulationStep === 1) {
        current.workers.forEach((worker) =>
          record(
            worker,
            "declared",
            worker.currentTask,
            "The fixture worker declares its intended work. A declaration is not observed execution or a validated result.",
          ),
        );
      } else if (current.simulationStep === 2) {
        const event = record(
          a,
          "observed",
          "Service contract artifact published",
          "Fixture artifact contract-v2 adds an explicit authentication error. Publication alone does not install code in another worker workspace.",
          true,
        );
        a.currentTask = "Checking service behavior against contract-v2";
        b.status = "blocked";
        b.currentTask = "Waiting for exact contract-v2 materialization";
        for (const target of [current.supervisor, b]) {
          snapshot.deliveries.push({
            id: `delivery-${event.sequence}-${target.id}`,
            sourceAgentId: a.id,
            targetAgentId: target.id,
            sourceEventId: event.id,
            watermark: event.sequence,
            status: "queued",
            summary:
              "Service contract-v2 requires authentication error handling. Context delivery does not install code.",
          });
        }
        record(
          null,
          "system",
          "Required dependency marked stale",
          "The fixture consumer is blocked immediately without waiting for a supervisor turn. Neither queued recipient has received the update yet.",
          true,
        );
      } else if (current.simulationStep === 3) {
        snapshot.deliveries.forEach((delivery) => {
          delivery.status = "included";
          const recipient = [current.supervisor, ...current.workers].find(
            (agent) => agent.id === delivery.targetAgentId,
          );
          if (recipient)
            recipient.contextWatermark = Math.max(
              recipient.contextWatermark,
              delivery.watermark,
            );
        });
        record(
          current.supervisor,
          "declared",
          "Consumer waits at a safe boundary",
          "The supervisor fixture has received the context and requests the pinned dependency version. The consumer remains blocked until code materialization is recorded separately.",
        );
      } else if (current.simulationStep === 4) {
        snapshot.deliveries.forEach((delivery) => {
          delivery.status = "acknowledged";
        });
        b.status = "working";
        b.currentTask = "Building the client against pinned contract-v2";
        record(
          null,
          "observed",
          "Dependency version materialized in fixture",
          "Simulation only: contract-v2 is now recorded as the client input. No physical workspace or code artifact was created. Receipt acknowledgment does not prove understanding.",
          true,
        );
      } else {
        [a, b].forEach((worker) => {
          worker.status = "completed";
          worker.currentTask = "Fixture result collected";
        });
        record(
          null,
          "validated",
          "Simulated acceptance checks passed",
          "Deterministic fixture output demonstrates the validated evidence label. No real tests or provider execution occurred.",
        );
        current.supervisor.contextWatermark = snapshot.events.length;
        current.status = "completed";
        current.supervisor.status = "completed";
        current.supervisor.currentTask =
          "Simulation complete; no project changes to apply";
        record(
          current.supervisor,
          "declared",
          "Team simulation complete",
          "The fixture demonstrated approval, bounded assignments, evidence, and peer receipts. Real execution, integration, and adoption remain unavailable.",
        );
      }
      return commit();
    },
    async stopTeam(revision) {
      assertRevision(revision);
      const current = team();
      if (["stopped", "completed"].includes(current.status))
        throw new Error("The team is already stopped or complete.");
      current.status = "stopped";
      [current.supervisor, ...current.workers].forEach((agent) => {
        agent.generation += 1;
        agent.status = "stopped";
        agent.currentTask = "Stopped by user; evidence retained";
      });
      record(
        null,
        "system",
        "Team stopped; prior generations fenced",
        "Simulation admission is closed. Retained evidence is visible; restart does not automatically restart workers.",
      );
      return commit();
    },
    async restartSupervisor(revision) {
      assertRevision(revision);
      const current = team();
      if (!["running", "paused"].includes(current.status))
        throw new Error("Recover a supervisor only while a team is active.");
      current.supervisor.generation += 1;
      current.supervisor.contextWatermark = snapshot.events.length;
      current.supervisor.status = "working";
      current.status = "running";
      current.supervisor.currentTask =
        "Reconstructed from the retained plan and evidence";
      record(
        null,
        "system",
        "Supervisor recovered under a fresh generation",
        "The fixture restores context without repeating previous instructions. Existing worker state and retained evidence are preserved.",
      );
      return commit();
    },
    async searchEvidence(query) {
      const search = query.trim().toLocaleLowerCase();
      return structuredClone(
        snapshot.events.filter((event) =>
          `${event.title} ${event.detail} ${event.actorName}`
            .toLocaleLowerCase()
            .includes(search),
        ),
      );
    },
    async providerReadiness() {
      return (["claude", "codex"] as const).map((provider) => ({
        provider,
        installed: false,
        version: null,
        authentication: "unchecked",
        executionEligible: false,
        detail:
          "Browser preview cannot inspect installed runtimes. Open the desktop application for local readiness checks. No authentication or inference was attempted.",
      }));
    },
  };
}
import { createProjectHistoryApi } from "./project-history-api";
import { createChatArchiveApi } from "./chat-archive-api";
import { createNativeProcessEvidenceApi } from "./native-process-evidence-api";
import { createNativeCheckEvidenceApi } from "./native-check-evidence-api";
