import { describe, expect, it } from "vitest";
import type { ProjectCheckMutationRequest } from "@codeswitchos/shared";
import { validateCheckCatalog, validateCheckDefinition, validateCheckHistory, validateCheckReceipt } from "./project-check-validation";
import { catalog, checkId, definition, history, id, project, receipt, version } from "./project-checks.test-fixtures";

describe("bounded check definitions", () => {
  it("preserves literal argument spaces and empties, with no environment values or extra fields", () => {
    const input = Object.assign(definition(), { environment: { SECRET: "never retained" }, raw: "untrusted" });
    const clean = validateCheckDefinition(input); expect(clean).toEqual(definition()); expect(clean.args.at(-1)).toBe("");
  });
  it.each(["title bytes", "purpose bytes", "program trim", "control argument", "argument count", "argument bytes", "total bytes", "absolute cwd", "parent cwd", "empty component", "timeout", "environment value", "duplicate environment", "environment count", "network"])("rejects %s", kind => {
    const d = definition();
    switch (kind) {
      case "title bytes": d.title = "界".repeat(41); break;
      case "purpose bytes": d.purpose = "x".repeat(2001); break;
      case "program trim": d.program = " pnpm"; break;
      case "control argument": d.args = ["line\nnext"]; break;
      case "argument count": d.args = Array(65).fill(""); break;
      case "argument bytes": d.args = ["x".repeat(1025)]; break;
      case "total bytes": d.args = Array(10).fill("x".repeat(900)); break;
      case "absolute cwd": d.relativeCwd = "/project"; break;
      case "parent cwd": d.relativeCwd = "src/../other"; break;
      case "empty component": d.relativeCwd = "src//test"; break;
      case "timeout": d.timeoutMs = 3_600_001; break;
      case "environment value": d.requiredEnvironmentNames = ["CI=true"]; break;
      case "duplicate environment": d.requiredEnvironmentNames = ["CI", "CI"]; break;
      case "environment count": d.requiredEnvironmentNames = Array.from({ length: 33 }, (_, n) => `NAME_${n}`); break;
      case "network": Object.assign(d, { network: "allowed" }); break;
    }
    expect(() => validateCheckDefinition(d)).toThrow();
  });
});
describe("catalog authority display consistency", () => {
  it.each(["empty", "draft", "approved", "disabled", "revoked"] as const)("accepts %s as metadata with execution disabled", status => {
    const value = catalog(status); expect(validateCheckCatalog(value, project, 7, null)).toEqual(value);
  });
  it.each(["actor", "approval hash", "source command", "source revision", "approval event", "limit", "duplicate head", "missing approval", "orphan approval", "unknown status", "execution"])("rejects inconsistent %s", kind => {
    const raw = catalog("approved"); const head = raw.checks[0];
    switch (kind) {
      case "actor": Object.assign(head.version.proposedBy, { actor: "supervisor" }); break;
      case "approval hash": head.approval!.definitionHash = "f".repeat(64); break;
      case "source command": head.version.source.commandId = id(1001); break;
      case "source revision": head.version.source.revision = 99; break;
      case "approval event": head.approval!.source.eventSequence = head.version.source.eventSequence; break;
      case "limit": Object.assign(raw.limits, { checks: 33 }); break;
      case "duplicate head": raw.checks.push(structuredClone(head)); break;
      case "missing approval": head.approval = null; break;
      case "orphan approval": head.status = "draft"; break;
      case "unknown status": Object.assign(head, { status: "validated" }); break;
      case "execution": Object.assign(raw, { executionAvailable: true }); break;
    }
    expect(() => validateCheckCatalog(raw, project, 7, null)).toThrow();
  });
  it("rejects reused approval source with edited generation and accepts a fresh reapproval", () => {
    const old = catalog("approved"); const next = structuredClone(old); next.catalogRevision = 4;
    next.checks[0].authorizationGeneration = 4; next.checks[0].approval!.authorizationGeneration = 4;
    expect(() => validateCheckCatalog(next, project, 7, old)).toThrow();
    next.checks[0].approval!.source = { commandId: `project-check:${id(1004)}`, eventId: id(2004), eventSequence: 40, revision: 4 };
    expect(validateCheckCatalog(next, project, 7, old).checks[0].status).toBe("approved");
  });
  it("rejects deletion, version rollback and reapproval of a revoked version", () => {
    const old = catalog("revoked"); const next = catalog("approved"); next.catalogRevision = 5; next.checks[0].authorizationGeneration = 5; next.checks[0].approval!.authorizationGeneration = 5;
    expect(() => validateCheckCatalog(next, project, 7, old)).toThrow();
    expect(() => validateCheckCatalog(catalog("empty"), project, 7, catalog())).toThrow();
    expect(() => validateCheckCatalog(catalog(), project, 7, catalog("draft", 2))).toThrow();
  });
});
describe("exact mutation receipts and complete bounded history", () => {
  const request = (): ProjectCheckMutationRequest => ({ commandId: id(9), expectedProjectId: project, expectedProjectRevision: 7, expectedCatalogRevision: 1,
    operation: { kind: "approve", checkId, definitionRevision: 1, definitionHash: version().hash } });
  it.each(["command", "project", "check", "hash", "definition revision", "catalog revision", "generation", "operation", "source", "status"])("rejects foreign receipt %s", kind => {
    const input = request(); const raw = receipt(input);
    switch (kind) {
      case "command": raw.commandId = id(99); break;
      case "project": raw.projectId = id(99); break;
      case "check": raw.checkId = id(99); break;
      case "hash": raw.definitionHash = "f".repeat(64); break;
      case "definition revision": raw.definitionRevision = 2; break;
      case "catalog revision": raw.catalogRevision = 3; break;
      case "generation": raw.authorizationGeneration = 3; break;
      case "operation": raw.operation = "disable"; break;
      case "source": raw.source.commandId = `project-check:${id(99)}`; break;
      case "status": raw.status = "disabled"; break;
    }
    expect(() => validateCheckReceipt(raw, input, 1)).toThrow();
  });
  it("keeps duplicate receipts historical and strips arbitrary payloads", () => {
    const input = request(); const raw = Object.assign(receipt(input), { duplicate: true, paths: ["/private"] });
    const clean = validateCheckReceipt(raw, input, 1); expect(clean.duplicate).toBe(true); expect(clean).not.toHaveProperty("paths");
  });
  it.each(["empty", "missing first", "missing middle", "short page", "wrong cursor", "false final", "reordered", "revocation rollback", "foreign project"])("rejects history %s", kind => {
    const pinned = catalog("revoked", 20).checks[0]; const raw = history(21, 20); raw.items[0].revoked = true;
    switch (kind) {
      case "empty": raw.items = []; break;
      case "missing first": raw.items.shift(); break;
      case "missing middle": raw.items.splice(5, 1); break;
      case "short page": raw.items.pop(); break;
      case "wrong cursor": raw.nextBeforeRevision = 3; break;
      case "false final": raw.nextBeforeRevision = null; break;
      case "reordered": raw.items.reverse(); break;
      case "revocation rollback": raw.items[0].revoked = false; break;
      case "foreign project": raw.projectId = id(99); break;
    }
    expect(() => validateCheckHistory(raw, { projectId: project, checkId, beforeRevision: 21, limit: 16 }, pinned)).toThrow();
  });
  it("accepts current=false and new revocation as later history observations, without granting approval", () => {
    const raw = history(); raw.items[0].current = false; raw.items[0].revoked = true;
    expect(validateCheckHistory(raw, { projectId: project, checkId, beforeRevision: 2, limit: 16 }, catalog().checks[0]).items[0].revoked).toBe(true);
  });
});
