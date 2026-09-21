import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";
import type { InboxRecipient, DependencyOverview, ProductionPlanView, TeamInboxRecipients, WorkerInputTurnView, WorkerTurnView } from "@codeswitchos/shared";
import planWire from "./__fixtures__/supervisor-review-selection.json";
import inputWire from "./__fixtures__/worker-input-wire.json";
import dependencyWire from "./fixtures/dependency-native-wire.json";
import brokerWire from "./__fixtures__/supervisor-dispatch-broker.json";
import { validateSupervisorRequests } from "./supervisor-dispatch-validation";
import {
  inputMatchesWorker, recipientKey, supervisorRequestMatchesPlan, validateWorkspaceDependencies,
  validateWorkspaceInputs, validateWorkspacePlan, validateWorkspaceRecipients, validateWorkspaceWorkers, workerMatchesPlan,
} from "./native-team-workspace-validation";

const plan = () => structuredClone(planWire.plan) as ProductionPlanView;
const input = () => structuredClone(inputWire.cases.find(c => c.name === "waiting")!.turn) as WorkerInputTurnView;
// Synthetic joined display projection. It does not claim a qualified or native worker.
function worker(p = plan()): WorkerTurnView {
  const t = p.team!, a = t.approved!.assignments[0], i = input();
  return { dispatchId: i.dispatchId, projectId: p.projectId!, runId: i.runId, actionId: i.actionId,
    teamId: t.teamId, assignmentId: a.id, assignmentGeneration: a.generation, approvedPlanRevision: t.approved!.revision,
    approvedPlanHash: t.approved!.contentHash, workspaceId: "10000000-0000-4000-8000-000000000001",
    contextManifestHash: "0".repeat(64), contextInputHash: "0".repeat(64), nativeSessionId: "synthetic-display-session",
    title: a.title, provider: "codex", accountLabel: null, runtimeVersion: "synthetic-display-fixture",
    reviewDigest: "0".repeat(64), frameDigest: "0".repeat(64), inputPreview: "", inputBytes: 0,
    inputTruncated: false, inputRedacted: false, chargeExposure: "unknown",
    chargeDisclosure: "Synthetic display fixture; charge status unknown.", expiresAtMs: 1_800_000_000_000,
    revision: 1, phase: "running", live: true, confirmAvailable: false, stopAvailable: true, confirmations: [], stops: [], error: null };
}
function recipients(p = plan()): TeamInboxRecipients {
  const t = p.team!, approved = t.approved!, s = structuredClone(planWire.page.recipient) as InboxRecipient;
  return { teamId: t.teamId, teamRevision: t.revision, recipients: [s, ...approved.assignments.map(a => ({ ...s,
    role: "worker" as const, agentId: a.workerId, generation: a.generation, assignmentId: a.id,
    parentAgentId: t.supervisorId, parentGeneration: t.supervisorGeneration }))] };
}
function dependencyPlan() {
  const d = dependencyWire.overview as DependencyOverview, scope = d.edges[0].scope, p = plan(), t = p.team!, a = t.approved!;
  p.projectId = d.projectId; p.selection!.projectId = d.projectId; p.selection!.teamId = scope.selection.expectedTeamId;
  p.selection!.revision = scope.selection.expectedSelectionRevision; t.projectId = d.projectId; t.teamId = scope.selection.expectedTeamId;
  t.revision = scope.expectedTeamRevision; a.revision = scope.approvedPlanRevision; a.contentHash = scope.approvedPlanHash;
  a.assignments[0].title = d.edges[0].producerTitle; a.assignments[1].title = d.edges[0].consumerTitle;
  a.assignments[0].id = scope.producerAssignmentId; a.assignments[0].generation = scope.producerAssignmentGeneration;
  a.assignments[1].id = scope.consumerAssignmentId; a.assignments[1].generation = scope.consumerAssignmentGeneration;
  a.assignments[1].dependsOn = [scope.producerAssignmentId];
  return p;
}

describe("native team workspace display validation", () => {
  it("consumes the original encrypted-service plan and retains its declared assignments unchanged", () => {
    const p = plan(); expect(validateWorkspacePlan(p, p.projectId!)).toEqual(planWire.plan);
    expect(p.team!.approved!.assignments.map(a => a.title)).toEqual(["Server café", "Client 雪"]);
    expect(planWire.syntheticRuntimeEvidence).toBe(true);
  });
  it("consumes the unchanged real Rust input envelope with its synthetic-owner provenance", () => {
    const bytes = readFileSync(resolve(process.cwd(), "src/__fixtures__/worker-input-wire.json"));
    expect(createHash("sha256").update(bytes).digest("hex")).toBe("3b01216263afff1381cce2db983fd0760d29512f5607d6969e9876a74caa8be9");
    expect(inputWire.provenance.productionQualified).toBe(false);
    const value = input(); expect(validateWorkspaceInputs([value])).toEqual([value]);
    expect(value.requests[0].nativeIdentity!.requestId).toEqual({ kind: "number", value: "9007199254740993" });
  });
  it("keeps actual empty-registration broker history blocked without inferring a live supervisor", () => {
    const rows = validateSupervisorRequests(brokerWire.requests);
    expect(rows[0].phase).toBe("eligibilityBlocked"); expect(rows[0].live).toBe(false);
    expect(supervisorRequestMatchesPlan(rows[0], plan())).toBe(false);
  });
  it("consumes actual dependency bytes under a synthetic matching scope without restoring a historical owner", () => {
    const value = dependencyWire.overview as DependencyOverview;
    expect(validateWorkspaceDependencies(value, dependencyPlan(), value.projectRevision)).toEqual(value);
    expect(value.edges[0].status.receipt!.record.state).toBe("selected");
    expect(value.edges[0].consumption!.historyOnly).toBe(true);
    expect(value.edges[0].consumption!.actualSnapshotId).toBe(value.edges[0].status.receipt!.record.selection.artifact.snapshotId);
    expect(value.edges[0].consumption!.executionAvailable).toBe(false);
  });
  it("rejects an unchanged selection revision with a changed conversation", () => {
    const p = plan(), altered = plan(); altered.selection!.conversationId = "10000000-0000-4000-8000-000000000001";
    expect(() => validateWorkspacePlan(altered, p.projectId!, p)).toThrow();
  });
  it("rejects a same-revision team whose declared task changes", () => {
    const p = plan(), altered = plan(); altered.team!.objective = "forged";
    expect(() => validateWorkspacePlan(altered, p.projectId!, p)).toThrow();
  });
  it("rejects missing selected state instead of treating it as no conversation", () => {
    const p = plan(); delete (p as Partial<ProductionPlanView>).selection;
    expect(() => validateWorkspacePlan(p, plan().projectId!)).toThrow();
  });
  it("accepts a durable reservation without inventing a registered team", () => {
    const p = plan(); p.team = null; expect(validateWorkspacePlan(p, p.projectId!).team).toBeNull();
  });
  it("rejects mismatched project and plan identity before displaying metadata", () => {
    const p = plan(); p.team!.conversationId = "10000000-0000-4000-8000-000000000001";
    expect(() => validateWorkspacePlan(p, p.projectId!)).toThrow();
    expect(() => validateWorkspacePlan(plan(), "10000000-0000-4000-8000-000000000001")).toThrow();
  });
  it("requires the exact current recipient roster including worker and parent generations", () => {
    const p = plan(), r = recipients(p); expect(validateWorkspaceRecipients(r, p)).toEqual(r);
    r.recipients[1].parentGeneration!++; expect(() => validateWorkspaceRecipients(r, p)).toThrow();
  });
  it("rejects missing and duplicate recipients rather than synthesizing worker coverage", () => {
    const r = recipients(); r.recipients.pop(); expect(() => validateWorkspaceRecipients(r, plan())).toThrow();
    const d = recipients(); d.recipients[1] = d.recipients[0]; expect(() => validateWorkspaceRecipients(d, plan())).toThrow();
  });
  it("keeps recipient identity distinct across conversation and approved-plan changes", () => {
    const r = recipients().recipients[0];
    expect(recipientKey(r)).not.toBe(recipientKey({ ...r, conversationId: "other" }));
    expect(recipientKey(r)).not.toBe(recipientKey({ ...r, approvedPlanHash: "b".repeat(64) }));
  });
  it("joins live workers only to the exact team plan assignment and generation", () => {
    const p = plan(), w = worker(p); expect(workerMatchesPlan(w, p)).toBe(true);
    for (const changed of [{ teamId: "other" }, { approvedPlanHash: "b".repeat(64) }, { assignmentGeneration: 2 }, { projectId: "other" }, { approvedPlanRevision: 99 }]) {
      expect(workerMatchesPlan({ ...w, ...changed }, p)).toBe(false);
    }
  });
  it("rejects worker revision regression and changed original dispatch bindings", () => {
    const w = worker(); validateWorkspaceWorkers([w]);
    expect(() => validateWorkspaceWorkers([{ ...w, revision: 1 }], [{ ...w, revision: 2 }])).toThrow();
    expect(() => validateWorkspaceWorkers([{ ...w, runId: "10000000-0000-4000-8000-000000000002" }], [w])).toThrow();
  });
  it("does not associate a question with another run or action even when dispatch matches", () => {
    const i = input(), w = { ...worker(), projectId: i.projectId };
    expect(inputMatchesWorker(i, w)).toBe(true);
    expect(inputMatchesWorker({ ...i, actionId: "other" }, w)).toBe(false);
    expect(inputMatchesWorker({ ...i, runId: "other" }, w)).toBe(false);
  });
  it("rejects dependency rows from an older selected conversation or generation", () => {
    const p = dependencyPlan(), d = structuredClone(dependencyWire.overview) as DependencyOverview;
    p.selection!.revision++; expect(() => validateWorkspaceDependencies(d, p, d.projectRevision)).toThrow();
    const other = dependencyPlan(); other.team!.approved!.assignments[1].generation++;
    expect(() => validateWorkspaceDependencies(d, other, d.projectRevision)).toThrow();
  });
  it("rejects missing dependency edges instead of claiming no declared blockers", () => {
    const d = { ...dependencyWire.overview, edges: [] } as DependencyOverview;
    expect(() => validateWorkspaceDependencies(d, dependencyPlan(), d.projectRevision)).toThrow();
  });
  it("rejects oversized live collections and malformed observed phases", () => {
    expect(() => validateWorkspaceWorkers(Array.from({ length: 65 }, () => worker()))).toThrow();
    expect(() => validateWorkspaceWorkers([{ ...worker(), phase: "validated" } as unknown as WorkerTurnView])).toThrow();
  });
});
