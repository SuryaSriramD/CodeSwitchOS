import { describe, it, expect } from "vitest";
import {
  validateSkillInspection,
  validateSkillPage,
  validateSkillPreview,
  validateSkillReceipt,
  validateSkillSave,
} from "./skills-hub-validation";
import {
  approved,
  content,
  flags,
  hash,
  id,
  inspection,
  page,
  preview,
  projectId,
  receipt,
  reference,
  scope,
  sealInspection,
  target,
} from "./skills-hub-test-fixtures";
const list = { scope, expectedRegistryRevision: null, after: 0, limit: 16 };
const req = { scope, reference, target, expectedRegistryRevision: 1 };
describe("Skills strict responses", () => {
  it("preserves Unicode paths and modes without claiming filesystem compatibility", () => {
    const v = preview();
    v.files[0].mode = 384;
    expect(
      validateSkillPreview(v, scope, hash(content)).files[0],
    ).toMatchObject({ path: "café/雪.md", mode: 384 });
  });
  it("rejects extra fields, invalid flags, unknown classes, stale scope and raw byte drift", () => {
    for (const bad of [
      { ...preview(), extra: true },
      { ...preview(), effectiveEnabled: true },
      { ...preview(), projectRevision: 8 },
      { ...preview(), rawBytes: 6 },
      {
        ...preview(),
        files: [{ ...preview().files[0], class: "nativeReady" }],
      },
    ])
      expect(() => validateSkillPreview(bad, scope, hash(content))).toThrow();
  });
  it("rejects aliases, missing entrypoints and file-as-parent conflicts", () => {
    const v = preview();
    for (const files of [
      [...v.files, { ...v.files[0], path: "CAFé/雪.md" }],
      [{ ...v.files[0], path: "other.md" }],
      [...v.files, { ...v.files[0], path: "café" }],
    ].map((files) => ({ ...v, files, rawBytes: files.length * 5 })))
      expect(() => validateSkillPreview(files, scope, hash(content))).toThrow();
  });
  it("requires exact bounded page length and cursor and rejects rollback", () => {
    expect(validateSkillPage(page(true), list)).toEqual(page(true));
    for (const bad of [
      { ...page(true), items: [] },
      { ...page(true), nextAfter: 1 },
      { ...page(true), total: 129 },
      page(),
    ])
      expect(() => validateSkillPage(bad, list, page(true))).toThrow();
  });
  it("rejects relabelled import source and changed immutable summaries", () => {
    const p = page(true);
    expect(() =>
      validateSkillPage(
        {
          ...p,
          items: [
            {
              ...p.items[0],
              importSource: { ...p.items[0].importSource, commandId: id(4) },
            },
          ],
        },
        list,
      ),
    ).toThrow();
    expect(() =>
      validateSkillPage(
        { ...p, registryRevision: 2, items: [{ ...p.items[0], rawBytes: 6 }] },
        list,
        p,
      ),
    ).toThrow();
  });
  it("rejects approval generation regression, reuse and same-revision disappearance", () => {
    const before = {
      ...page(true),
      registryRevision: 2,
      approvals: [approved(2)],
    };
    for (const after of [
      { ...before, approvals: [approved(1)] },
      {
        ...before,
        registryRevision: 3,
        approvals: [{ ...approved(2), generation: 3 }],
      },
      { ...before, approvals: [] },
    ])
      expect(() => validateSkillPage(after, list, before)).toThrow();
  });
  it("binds receipts to original typed mutation and exact source revision", () => {
    const mutation = {
      kind: "import" as const,
      request: {
        commandId: id(8),
        scope,
        expectedRegistryRevision: 0,
        previewId: id(2),
        inputHash: hash(content),
        reference,
      },
    };
    const r = receipt(mutation);
    expect(validateSkillReceipt(r, mutation)).toEqual(r);
    for (const bad of [
      { ...r, source: { ...r.source, revision: 2 } },
      {
        ...r,
        mutation: {
          ...mutation,
          request: { ...mutation.request, inputHash: "0".repeat(64) },
        },
      },
      { ...r, projectId: id(9) },
    ])
      expect(() => validateSkillReceipt(bad, mutation)).toThrow();
  });
  it("validates exact semantic inspection hash independent of freshness", async () => {
    const v = inspection();
    expect(await validateSkillInspection(v, req)).toEqual(v);
    const newer = { ...v, registryRevision: 2 };
    expect(
      await validateSkillInspection(newer, {
        ...req,
        expectedRegistryRevision: 2,
      }),
    ).toEqual(newer);
    await expect(
      validateSkillInspection(
        { ...v, facts: [{ ...v.facts[0], detail: "changed" }] },
        req,
      ),
    ).rejects.toThrow();
  });
  it("rejects unknown blocker/fact and inconsistent native claims even with a recomputed hash", async () => {
    for (const v of [
      { ...inspection(), blockers: ["ready"] },
      { ...inspection(), facts: [{ ...inspection().facts[0], code: "ready" }] },
      { ...inspection(), compatibility: "nativeTargetUnavailable" as const },
      { ...inspection(), effectiveEnabled: true },
    ])
      await expect(
        validateSkillInspection(
          sealInspection(v as ReturnType<typeof inspection>),
          req,
        ),
      ).rejects.toThrow();
  });
  it("binds original save receipts to request, scope, version and exact stage shape", () => {
    const r = { saveRequestId: id(55), scope, reference, expectedRegistryRevision: 1 };
    const receipt = { request: r, stage: "saved", fileName: "my skill.json", contentHash: "f".repeat(64), fileCount: 1, rawBytes: 5, contentBytes: 400, writtenBytes: 400, receiptRevision: 3, ...flags };
    const v = { request: r, receipt, activity: "none" };
    expect(validateSkillSave(v, r).receipt?.fileName).toBe("my skill.json");
    const cancelled = { ...v, receipt: { ...receipt, stage: "cancelled", fileName: null, writtenBytes: 0, receiptRevision: 2 } };
    expect(validateSkillSave(cancelled, r).receipt?.stage).toBe("cancelled");
    for (const bad of [
      { ...v, request: { ...r, saveRequestId: id(56) } },
      { ...v, receipt: { ...receipt, fileName: "bad\\name.json" } },
      { ...v, receipt: { ...receipt, stage: "cancelled" } },
      { ...v, receipt: { ...receipt, contentBytes: 401 } },
      { ...v, receipt: { ...receipt, request: { ...r, expectedRegistryRevision: 2 } } },
    ]) expect(() => validateSkillSave(bad, r)).toThrow();
  });
});
