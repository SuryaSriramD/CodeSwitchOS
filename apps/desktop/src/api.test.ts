import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { webcrypto } from "node:crypto";
import type { SimulationCommandView, SimulationRequest } from "@codeswitchos/shared";
import { createCoordinatorApi } from "./api";
import { simulationOwner, simulationRequestDigest } from "./simulation-command-owner";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn(), isTauri: vi.fn() }));

beforeEach(() => {
  vi.stubGlobal("crypto", webcrypto);
  vi.mocked(invoke).mockReset();
  vi.mocked(isTauri).mockReturnValue(true);
});
afterEach(() => vi.unstubAllGlobals());

describe("native IPC boundary", () => {
  it("marshals tool scope reads changes and recovery with only the exact request wrapper", async () => {
    const api = createCoordinatorApi(); vi.mocked(invoke).mockRejectedValue("original scope unavailable");
    const identity = { jobId: "job", projectId: "project", conversationId: "conversation", teamId: "team", workspaceId: "workspace",
      captureId: "capture", snapshotId: "snapshot-digest", captureDigest: "capture-digest", assignmentId: "assignment", assignmentGeneration: 1,
      approvedPlanRevision: 2, approvedPlanHash: "plan-digest", provider: "codex" as const, originalJobDigest: "original-digest" };
    const request = { commandId: "original-command", binding: { identity, observedJobRevision: 3, projectRevision: 1, selectionRevision: 1,
      teamRevision: 4, accountBindingId: null, accountGeneration: null, admissionPolicyRevision: null, digest: "binding-digest" },
      expectedRevision: 0, operation: { kind: "set" as const, rules: { commands: { maxCommandBytes: 128 }, fileChanges: null } } };
    const context = { jobId: "job", expectedJobRevision: 3 }, history = { jobId: "job", after: "retained-cursor", limit: 8 };
    expect(invoke).not.toHaveBeenCalled();
    await expect(api.getWorkerToolScopeContext(context)).rejects.toEqual("original scope unavailable");
    await expect(api.setWorkerToolScope(request)).rejects.toEqual("original scope unavailable");
    await expect(api.getWorkerToolScopeReceipt(request)).rejects.toEqual("original scope unavailable");
    await expect(api.getWorkerToolScopeHistory(history)).rejects.toEqual("original scope unavailable");
    await expect(api.getWorkerToolScopeStatus(request)).rejects.toEqual("original scope unavailable");
    expect(vi.mocked(invoke).mock.calls).toEqual([
      ["get_worker_tool_scope_context", { request: context }], ["set_worker_tool_scope", { request }],
      ["get_worker_tool_scope_receipt", { request }], ["get_worker_tool_scope_history", { request: history }],
      ["get_worker_tool_scope_status", { request }],
    ]);
    vi.mocked(isTauri).mockReturnValue(false); const browser = createCoordinatorApi();
    await expect(browser.getWorkerToolScopeContext(context)).rejects.toThrow(/native desktop/);
    await expect(browser.setWorkerToolScope(request)).rejects.toThrow(/native desktop/);
    await expect(browser.getWorkerToolScopeReceipt(request)).rejects.toThrow(/native desktop/);
    await expect(browser.getWorkerToolScopeHistory(history)).rejects.toThrow(/native desktop/);
    await expect(browser.getWorkerToolScopeStatus(request)).rejects.toThrow(/native desktop/);
    expect(invoke).toHaveBeenCalledTimes(5);
  });
  it("marshals recovery assessments and exact cancellation without renderer authority", async () => {
    vi.mocked(invoke).mockRejectedValue("scope changed");
    const api=createCoordinatorApi();
    const read={expectedProjectId:"project",expectedProjectRevision:4,cursor:null};
    const request={scope:{projectId:"project",projectRevision:4,selectionRevision:1,teamId:"team",teamRevision:4,supervisorGeneration:1,approvedPlanRevision:1,approvedPlanHash:"hash",coreInstance:"core",coreGeneration:2},jobId:"job",jobRevision:2,assignmentId:"assignment",assignmentGeneration:1,operationId:"operation",operationRevision:1,lifecycleRevision:7};
    await expect(api.getWorkspaceRecovery(read)).rejects.toEqual("scope changed");
    await expect(api.getWorkspaceRecoveryReceipt(request)).rejects.toEqual("scope changed");
    await expect(api.cancelUnstartedWorkspace(request)).rejects.toEqual("scope changed");
    expect(vi.mocked(invoke).mock.calls).toEqual([["get_workspace_recovery",{request:read}],["get_workspace_recovery_receipt",{request}],["cancel_unstarted_workspace",{request}]]);
    vi.mocked(isTauri).mockReturnValue(false);const demo=createCoordinatorApi();
    await expect(demo.getWorkspaceRecovery(read)).rejects.toThrow(/native desktop/);
    await expect(demo.getWorkspaceRecoveryReceipt(request)).rejects.toThrow(/native desktop/);
    await expect(demo.cancelUnstartedWorkspace(request)).rejects.toThrow(/native desktop/);
    expect(invoke).toHaveBeenCalledTimes(3);
  });
  it("reads original-project diffs using selection and entry identities, never renderer paths", async () => {
    vi.mocked(invoke).mockRejectedValue("project changed"); const api = createCoordinatorApi();
    const list = { expectedProjectId: "project", expectedProjectRevision: 3 };
    const file = { ...list, inspectionDigest: "a".repeat(64), entryId: "b".repeat(64) };
    expect(invoke).not.toHaveBeenCalled();
    await expect(api.getProjectDiff(list)).rejects.toEqual("project changed");
    await expect(api.getProjectFileDiff(file)).rejects.toEqual("project changed");
    expect(invoke).toHaveBeenNthCalledWith(1, "get_project_diff", { request: list });
    expect(invoke).toHaveBeenNthCalledWith(2, "get_project_file_diff", { request: file });
    vi.mocked(isTauri).mockReturnValue(false);
    await expect(createCoordinatorApi().getProjectDiff(list)).rejects.toThrow(/native desktop/);
    await expect(createCoordinatorApi().getProjectFileDiff(file)).rejects.toThrow(/native desktop/);
    expect(invoke).toHaveBeenCalledTimes(2);
  });
  it("reads background context status without starting work or falling back to a demo owner", async () => {
    const api = createCoordinatorApi();
    expect(invoke).not.toHaveBeenCalled();
    vi.mocked(invoke).mockRejectedValue("owner unavailable");
    await expect(api.getTeamInboxIngestionStatus()).rejects.toEqual("owner unavailable");
    expect(invoke).toHaveBeenCalledExactlyOnceWith("get_team_inbox_ingestion_status");
    vi.mocked(isTauri).mockReturnValue(false);
    await expect(createCoordinatorApi().getTeamInboxIngestionStatus()).rejects.toThrow(/native desktop/);
    expect(invoke).toHaveBeenCalledOnce();
  });
  it("keeps production context reads explicit and preserves native failures without demo authority", async () => {
    const api = createCoordinatorApi();
    expect(invoke).not.toHaveBeenCalled();
    const recipient = { projectId: "project", conversationId: "conversation", teamId: "team", approvedPlanRevision: 3,
      approvedPlanHash: "plan-hash", role: "worker" as const, agentId: "worker", generation: 2, assignmentId: "assignment",
      parentAgentId: "supervisor", parentGeneration: 1 };
    const preview = { recipient, expectedTeamRevision: 5, after: null, limit: 16, maxBytes: 32768, excludedEventIds: [] };
    const evidence = { recipient, expectedTeamRevision: 5, sequence: 8, updateId: "exact-update" };
    vi.mocked(invoke).mockRejectedValue("source scope changed");
    await expect(api.previewTeamContext(preview)).rejects.toEqual("source scope changed");
    await expect(api.readTeamEvidence(evidence)).rejects.toEqual("source scope changed");
    expect(vi.mocked(invoke).mock.calls).toEqual([
      ["preview_team_context", { request: preview }],
      ["read_team_evidence", { request: evidence }],
    ]);
    vi.mocked(isTauri).mockReturnValue(false);
    const browser = createCoordinatorApi();
    await expect(browser.previewTeamContext(preview)).rejects.toThrow(/native desktop/);
    await expect(browser.readTeamEvidence(evidence)).rejects.toThrow(/native desktop/);
    expect(invoke).toHaveBeenCalledTimes(2);
  });
  it("uses typed bounded inbox operations without inventing author or delivery authority", async () => {
    vi.mocked(invoke).mockResolvedValue({});
    const api = createCoordinatorApi();
    const reconcile = { teamId: "team", maxEvents: 16 };
    const recipient = { projectId: "project", conversationId: "conversation", teamId: "team", approvedPlanRevision: 3,
      approvedPlanHash: "plan-hash", role: "worker" as const, agentId: "worker", generation: 2, assignmentId: "assignment",
      parentAgentId: "supervisor", parentGeneration: 1 };
    const query = { recipient, after: "opaque-cursor", limit: 16 };
    expect(invoke).not.toHaveBeenCalled();
    await api.reconcileTeamInbox(reconcile);
    await api.getTeamInboxRecipients("team");
    await api.getTeamInbox(query);
    expect(invoke).toHaveBeenNthCalledWith(1, "reconcile_team_inbox", { request: reconcile });
    expect(invoke).toHaveBeenNthCalledWith(2, "get_team_inbox_recipients", { teamId: "team" });
    expect(invoke).toHaveBeenNthCalledWith(3, "get_team_inbox", { request: query });
    expect(reconcile).not.toHaveProperty("author");
    expect(query).not.toHaveProperty("includedThrough");
    vi.mocked(isTauri).mockReturnValue(false);
    const demo = createCoordinatorApi();
    await expect(demo.reconcileTeamInbox(reconcile)).rejects.toThrow(/native desktop/);
    await expect(demo.getTeamInboxRecipients("team")).rejects.toThrow(/native desktop/);
    await expect(demo.getTeamInbox(query)).rejects.toThrow(/native desktop/);
    expect(invoke).toHaveBeenCalledTimes(3);
  });
  it("inspects the native Codex installation only when explicitly requested without input authority", async () => {
    vi.mocked(invoke).mockResolvedValue({ executionEligible: false, credentialPrecedenceVerified: false });
    const api = createCoordinatorApi();
    expect(invoke).not.toHaveBeenCalled();
    const request = { commandId: "inspection-once" };
    await expect(api.inspectCodexRuntime(request)).resolves.toEqual({ executionEligible: false, credentialPrecedenceVerified: false });
    await api.inspectCodexRuntime(request);
    await api.getRuntimeInspection(request);
    await api.getRuntimeInspectionHistory({ beforeSequence: 17, limit: 16 });
    expect(invoke).toHaveBeenNthCalledWith(1, "inspect_codex_runtime", { request });
    expect(invoke).toHaveBeenNthCalledWith(2, "inspect_codex_runtime", { request });
    expect(invoke).toHaveBeenNthCalledWith(3, "get_runtime_inspection", { request });
    expect(invoke).toHaveBeenNthCalledWith(4, "get_runtime_inspection_history", { request: { beforeSequence: 17, limit: 16 } });
    vi.mocked(isTauri).mockReturnValue(false);
    await expect(createCoordinatorApi().inspectCodexRuntime(request)).rejects.toThrow(/native desktop/);
    await expect(createCoordinatorApi().getRuntimeInspection(request)).rejects.toThrow(/native desktop/);
    await expect(createCoordinatorApi().getRuntimeInspectionHistory({ beforeSequence: null, limit: 16 })).rejects.toThrow(/native desktop/);
    expect(invoke).toHaveBeenCalledTimes(4);
  });
  it("reads bounded worker history without supplying actors or execution requests", async () => {
    vi.mocked(invoke).mockResolvedValue({ items: [], nextCursor: null });
    const api = createCoordinatorApi();
    const request = { projectId: "project-a", after: "opaque-core-bound-cursor", limit: 16 };
    await api.getWorkerHistory(request);
    expect(invoke).toHaveBeenCalledExactlyOnceWith("get_worker_history", { request });
    expect(request).not.toHaveProperty("actor");
    expect(request).not.toHaveProperty("commandId");
    expect(request).not.toHaveProperty("live");
  });
  it("does not replace failed worker history with demo or executable records", async () => {
    vi.mocked(invoke).mockRejectedValue("history unavailable");
    const api = createCoordinatorApi();
    await expect(api.getWorkerHistory({ projectId: null, after: null, limit: 16 })).rejects.toEqual("history unavailable");
    expect(invoke).toHaveBeenCalledOnce();
    vi.mocked(isTauri).mockReturnValue(false);
    await expect(createCoordinatorApi().getWorkerHistory({ projectId: null, after: null, limit: 16 })).rejects.toThrow(/native desktop/);
    expect(invoke).toHaveBeenCalledOnce();
  });
  it("keeps worker preparation and confirmation separate with exact retry identities", async () => {
    vi.mocked(invoke).mockResolvedValue({});
    const api = createCoordinatorApi();
    const prepare = { jobId: "workspace", expectedJobRevision: 7, commandId: "prepare-once" };
    const confirm = { dispatchId: "dispatch", expectedRevision: 1, reviewDigest: "a".repeat(64), commandId: "confirm-once", acknowledgeChargeExposure: true };
    const stop = { dispatchId: "dispatch", expectedRevision: 3, commandId: "stop-once" };
    await api.getWorkerLaunches();
    await api.prepareWorkerTurn(prepare);
    await api.getWorkerTurns();
    await api.confirmWorkerTurn(confirm);
    await api.confirmWorkerTurn(confirm);
    await api.stopWorkerTurn(stop);
    expect(invoke).toHaveBeenNthCalledWith(1, "get_worker_launches");
    expect(invoke).toHaveBeenNthCalledWith(2, "prepare_worker_turn", { request: prepare });
    expect(invoke).toHaveBeenNthCalledWith(3, "get_worker_turns");
    expect(invoke).toHaveBeenNthCalledWith(4, "confirm_worker_turn", { request: confirm });
    expect(invoke).toHaveBeenNthCalledWith(5, "confirm_worker_turn", { request: confirm });
    expect(invoke).toHaveBeenNthCalledWith(6, "stop_worker_turn", { request: stop });
    expect(prepare).not.toHaveProperty("profile");
    expect(confirm).not.toHaveProperty("actor");
    expect(confirm).not.toHaveProperty("input");
  });
  it("routes workspace preparation and stop as exact typed intent without paths or authority", async () => {
    vi.mocked(invoke).mockResolvedValue({});
    const api = createCoordinatorApi();
    const request = { commandId: "same-workspace", selection: { expectedProjectId: "project", expectedSelectionRevision: 1, expectedTeamId: "team" },
      approvedPlanRevision: 1, approvedPlanHash: "a".repeat(64), assignmentId: "assignment", assignmentGeneration: 1,
      expectedCaptureSelectionRevision: 2, expectedRevision: 0 };
    const stop = { commandId: "same-stop", jobId: "job", expectedRevision: 3 };
    await api.getWorkspacePreparations();
    await api.prepareAssignmentWorkspace(request);
    await api.prepareAssignmentWorkspace(request);
    await api.cancelWorkspacePreparation(stop);
    expect(invoke).toHaveBeenNthCalledWith(1, "get_workspace_preparations");
    expect(invoke).toHaveBeenNthCalledWith(2, "prepare_assignment_workspace", { request });
    expect(invoke).toHaveBeenNthCalledWith(3, "prepare_assignment_workspace", { request });
    expect(invoke).toHaveBeenNthCalledWith(4, "cancel_workspace_preparation", { request: stop });
  });
  it("routes exact typed tool decisions and bounded read-only history without an actor", async () => {
    vi.mocked(invoke).mockResolvedValue({});
    const api = createCoordinatorApi();
    const request = { dispatchId: "dispatch", approvalId: "approval", expectedRevision: 3,
      identityDigest: "a".repeat(64), commandId: "same-decision", choice: "deny" as const };
    await api.getToolApprovals();
    await api.getToolApprovalHistory({ projectId: null, after: null, limit: 16 });
    await api.decideToolRequest(request);
    await api.decideToolRequest(request);
    expect(invoke).toHaveBeenNthCalledWith(1, "get_tool_approvals");
    expect(invoke).toHaveBeenNthCalledWith(2, "get_tool_approval_history", { request: { projectId: null, after: null, limit: 16 } });
    expect(invoke).toHaveBeenNthCalledWith(3, "decide_tool_request", { request });
    expect(invoke).toHaveBeenNthCalledWith(4, "decide_tool_request", { request });
    expect(request).not.toHaveProperty("actor");
    expect(request).not.toHaveProperty("command");
  });
  it("reads recovery and retries its core-owned command without accepting authority or a replacement ID", async () => {
    vi.mocked(invoke).mockResolvedValue({});
    const api = createCoordinatorApi();
    await api.getRecoveryStatus();
    await api.retryRecovery();
    expect(invoke).toHaveBeenNthCalledWith(1, "get_recovery_status");
    expect(invoke).toHaveBeenNthCalledWith(2, "retry_recovery");
  });
  it("sends snapshot capture with exact paths, project/selection guard and stable retry identity", async () => {
    vi.mocked(invoke).mockResolvedValue({});
    const api = createCoordinatorApi();
    const request = {
      commandId: "capture-once",
      expectedProjectId: "project-a",
      expectedSelectionRevision: 4,
      selectedPaths: ["src/changed.ts", " leading space.txt", "src/deleted.ts"],
    };
    await api.getProjectBaseline();
    await api.captureProjectBaseline(request);
    await api.captureProjectBaseline(request);
    expect(invoke).toHaveBeenNthCalledWith(1, "get_project_baseline");
    expect(invoke).toHaveBeenNthCalledWith(2, "capture_project_baseline", {
      request,
    });
    expect(invoke).toHaveBeenNthCalledWith(3, "capture_project_baseline", {
      request,
    });
    expect(request).not.toHaveProperty("actor");
    expect(request).not.toHaveProperty("rootPath");
    expect(request).not.toHaveProperty("limits");
  });
  it("sends production plan intent with stable command identity and exact approval without an actor", async () => {
    vi.mocked(invoke).mockResolvedValue({});
    const api = createCoordinatorApi();
    const request = {
      commandId: "same-request",
      selection: {
        expectedProjectId: "project",
        expectedSelectionRevision: 1,
        expectedTeamId: "team",
      },
      expectedRevision: 4,
      draftRevision: 2,
      contentHash: "a".repeat(64),
    };
    await api.getProductionPlan();
    await api.approveProductionPlan(request);
    await api.approveProductionPlan(request);
    expect(invoke).toHaveBeenNthCalledWith(1, "get_production_plan");
    expect(invoke).toHaveBeenNthCalledWith(2, "approve_production_plan", {
      request,
    });
    expect(invoke).toHaveBeenNthCalledWith(3, "approve_production_plan", {
      request,
    });
    expect(request).not.toHaveProperty("actor");
  });
  it("keeps context preview read-only and binds it to an exact project revision", async () => {
    vi.mocked(invoke).mockResolvedValue({});
    const request = {
      recipientId: "worker",
      expectedRevision: 7,
      maxBytes: 16384,
      excludedEventIds: ["event-1"],
    };
    await createCoordinatorApi().previewContext(request);
    expect(invoke).toHaveBeenCalledExactlyOnceWith("preview_context", {
      request,
    });
  });
  it("keeps connection inspection read-only and sends exact preview bindings on separate registry mutations", async () => {
    vi.mocked(invoke).mockResolvedValue({});
    const api = createCoordinatorApi();
    await api.getConnections();
    await api.inspectConnection("claude");
    await api.connectProvider(
      {
        provider: "claude",
        expectedFingerprint: "account-a",
        expectedRuntimeVersion: "2.fixture",
      },
      41,
    );
    await api.disconnectProvider("claude", 42);
    expect(invoke).toHaveBeenNthCalledWith(1, "get_connections");
    expect(invoke).toHaveBeenNthCalledWith(2, "inspect_connection", {
      provider: "claude",
    });
    expect(invoke).toHaveBeenNthCalledWith(3, "connect_provider", {
      provider: "claude",
      expectedFingerprint: "account-a",
      expectedRuntimeVersion: "2.fixture",
      expectedRevision: 41,
      commandId: expect.any(String),
    });
    expect(invoke).toHaveBeenNthCalledWith(4, "disconnect_provider", {
      provider: "claude",
      expectedRevision: 42,
      commandId: expect.any(String),
    });
    expect(
      vi
        .mocked(invoke)
        .mock.calls.some(([command]) => /logout|inference|login/.test(command)),
    ).toBe(false);
  });

  it("uses read-only startup status and an explicit background retry without requesting a snapshot", async () => {
    const status = { phase: "starting", attempt: 1, error: null };
    vi.mocked(invoke).mockResolvedValue(status);
    const api = createCoordinatorApi();
    expect(await api.getStartupStatus()).toEqual(status);
    expect(await api.retryStartup()).toEqual(status);
    expect(invoke).toHaveBeenNthCalledWith(1, "get_startup_status");
    expect(invoke).toHaveBeenNthCalledWith(2, "retry_startup");
    expect(invoke).toHaveBeenCalledTimes(2);
  });

  it("binds each user mutation to a revision and a distinct command identity", async () => {
    const replies = new Map<string, SimulationCommandView>();
    const requests: SimulationRequest[] = [];
    vi.mocked(invoke).mockImplementation(async (command, args) => {
      if (command === "submit_simulation_command") {
        const { request } = args as { request: SimulationRequest };
        expect(replies.has(request.commandId)).toBe(false);
        requests.push(structuredClone(request));
        const reply: SimulationCommandView = {
          requestId: request.commandId,
          requestDigest: await simulationRequestDigest(request),
          returned: true, joined: true, stopped: false, recoveryRequired: false,
          publication: crypto.randomUUID(), error: null,
          snapshot: {
            revision: request.expectedRevision + 1, mode: "simulation", storage: "encrypted",
            project: { id: "12345678-1234-4123-8123-123456789abc", name: "Project", rootPath: "/tmp/project", createdAt: "2026-10-13T00:00:00Z" },
            team: null, events: [], deliveries: [], capabilities: [],
          },
        };
        replies.set(request.commandId, reply);
        return reply;
      }
      const { commandId, publication } = args as { commandId: string; publication?: string };
      const reply = replies.get(commandId);
      if (!reply) throw Error("Original simulation command is not admitted.");
      if (command === "simulation_command_status") return reply;
      if (command === "acknowledge_simulation_command") {
        expect(publication).toBe(reply.publication);
        return;
      }
      throw Error(`Unexpected simulation command: ${command}`);
    });
    const api = createCoordinatorApi();
    const owner = simulationOwner(api);
    expect((await api.confirmPlan(17)).revision).toBe(18);
    await owner.acknowledge();
    expect(vi.mocked(invoke).mock.calls.some(([command]) => command === "acknowledge_simulation_command")).toBe(false);
    await expect(api.advanceSimulation(18)).rejects.toThrow(/original simulation command/);
    expect(requests).toHaveLength(1);
    owner.incorporate(owner.task!);
    await owner.acknowledge();
    expect(owner.retained).toBe(false);
    expect((await api.advanceSimulation(18)).revision).toBe(19);
    owner.incorporate(owner.task!);
    await owner.acknowledge();
    expect(owner.retained).toBe(false);
    expect(requests).toEqual([
      { commandId: expect.any(String), expectedRevision: 17, operation: { type: "confirmPlan" } },
      { commandId: expect.any(String), expectedRevision: 18, operation: { type: "advanceSimulation" } },
    ]);
    expect(requests[0].commandId).not.toBe(requests[1].commandId);
    expect(vi.mocked(invoke).mock.calls.filter(([command]) => command === "submit_simulation_command"))
      .toEqual(requests.map(request => ["submit_simulation_command", { request }]));
    expect(vi.mocked(invoke).mock.calls.filter(([command]) => command === "acknowledge_simulation_command"))
      .toEqual(requests.map(request => ["acknowledge_simulation_command", { commandId: request.commandId, publication: replies.get(request.commandId)!.publication }]));
    expect(vi.mocked(invoke).mock.calls.every(([command]) => ["submit_simulation_command", "simulation_command_status", "acknowledge_simulation_command"].includes(command))).toBe(true);
  });

  it("propagates native failure and never silently switches to browser fixtures", async () => {
    vi.mocked(invoke).mockRejectedValue("Encrypted database unavailable");
    const api = createCoordinatorApi();
    expect(api.transport).toBe("native");
    await expect(api.getSnapshot()).rejects.toEqual(
      "Encrypted database unavailable",
    );
    expect(api.transport).toBe("native");
  });
});

describe("native cold maintenance composition", () => {
  it("always provides the actual native offline methods without opening storage", async () => {
    vi.mocked(isTauri).mockReturnValue(true); vi.mocked(invoke).mockResolvedValue({ phase: "maintenance" });
    const api = createCoordinatorApi();
    expect(typeof api.enterOfflineBackup).toBe("function"); expect(typeof api.getOfflineBackupStatus).toBe("function");
    expect(typeof api.startOfflineBackupOperation).toBe("function"); expect(typeof api.stopOfflineBackupOperation).toBe("function"); expect(typeof api.leaveOfflineBackup).toBe("function");
    await api.enterOfflineBackup!(); expect(invoke).toHaveBeenCalledWith("enter_offline_backup");
    expect(vi.mocked(invoke).mock.calls.some(([command]) => command === "retry_startup")).toBe(false);
  });
});
