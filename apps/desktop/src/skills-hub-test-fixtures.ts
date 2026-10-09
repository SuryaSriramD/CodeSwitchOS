import type { SkillSaveRequest, SkillSaveView } from "@codeswitchos/shared";
import { createLearningApi } from "./learning-api";
import { createHash } from "node:crypto";
import { vi } from "vitest";
import type {
  SkillApproval,
  SkillDirectorySelection,
  SkillDirectoryPreviewRequest,
  SkillInspection,
  SkillInspectionRequest,
  SkillMutation,
  SkillPreview,
  SkillPreviewRequest,
  SkillReceipt,
  SkillRegistryPage,
  SkillSidecar,
  SkillSummary,
  SkillTarget,
  SkillVersionRef,
} from "@codeswitchos/shared";
export const id = (n: number) =>
  `20000000-0000-4000-8000-${String(n).padStart(12, "0")}`;
export const hash = (s: string) => createHash("sha256").update(s).digest("hex");
export const projectId = id(1),
  projectRevision = 7,
  scope = {
    expectedProjectId: projectId,
    expectedProjectRevision: projectRevision,
  };
export const flags = {
  effectiveEnabled: false as const,
  executionAvailable: false as const,
};
export const reference: SkillVersionRef = {
  namespace: "fixture",
  name: "complete",
  version: "1",
  bundleHash: "a".repeat(64),
};
export const target: SkillTarget = { provider: "codex", role: "worker" };
export const sidecar: SkillSidecar = {
  namespace: "fixture",
  name: "complete",
  version: "1",
  origin: "Local fixture",
  license: "MIT",
  entrypoints: ["café/雪.md"],
  dependencies: [
    { kind: "authenticatedMcp", server: "fixture", capabilities: ["read"] },
  ],
  declaredPermissions: [],
  nativeOnly: null,
  overlayBase: null,
};
export const content = JSON.stringify({
  format: "codeswitchos.skill.v1",
  sidecar,
  files: [
    {
      path: "café/雪.md",
      class: "instruction",
      mode: 420,
      dataBase64: "aGVsbG8=",
    },
  ],
});
export const preview = (
  r: SkillPreviewRequest = { scope, content },
): SkillPreview => ({
  projectId: r.scope.expectedProjectId,
  projectRevision: r.scope.expectedProjectRevision,
  previewId: id(2),
  inputHash: hash(r.content),
  reference,
  sidecar,
  files: [
    {
      path: "café/雪.md",
      class: "instruction",
      mode: 420,
      bytes: 5,
      sha256: hash("hello"),
    },
  ],
  rawBytes: 5,
  quarantine: true,
  ...flags,
});
export const source = (revision = 1, command = id(3)) => ({
  commandId: `skill-registry:${projectId}:${command}`,
  eventId: id(4),
  eventSequence: 10 + revision,
  revision,
});
export const summary: SkillSummary = {
  reference,
  sidecar,
  fileCount: 1,
  rawBytes: 5,
  importSource: source(),
  quarantine: true,
  ...flags,
};
export const page = (populated = false): SkillRegistryPage => ({
  projectId,
  registryRevision: populated ? 1 : 0,
  total: populated ? 1 : 0,
  items: populated ? [summary] : [],
  approvals: [],
  nextAfter: null,
  ...flags,
});
export const receipt = (mutation: SkillMutation): SkillReceipt => ({
  projectId: mutation.request.scope.expectedProjectId,
  commandId: mutation.request.commandId,
  registryRevision: mutation.request.expectedRegistryRevision + 1,
  mutation,
  source: {
    ...source(
      mutation.request.expectedRegistryRevision + 1,
      mutation.request.commandId,
    ),
    commandId: `skill-registry:${mutation.request.scope.expectedProjectId}:${mutation.request.commandId}`,
  },
  coreInstance: id(5),
  coreGeneration: 1,
  duplicate: false,
  ...flags,
});
export const approved = (generation = 1): SkillApproval => ({
  reference,
  target,
  desiredEnabled: true,
  inspectionDigest: "b".repeat(64),
  generation,
  commandId: id(30 + generation),
  coreInstance: id(5),
  coreGeneration: 1,
  ...flags,
});
export function inspection(
  request: SkillInspectionRequest = {
    scope,
    reference,
    target,
    expectedRegistryRevision: 1,
  },
): SkillInspection {
  const v: SkillInspection = {
    reference: request.reference,
    target: request.target,
    registryRevision: request.expectedRegistryRevision,
    facts: [
      {
        basis: "unverified",
        code: "nativeInvocationUnverified",
        bundleHash: request.reference.bundleHash,
        detail: "No native invocation",
      },
    ],
    resolvedDependencies: [],
    blockers: ["nativeInvocationUnverified", "nativeMaterializationUnverified"],
    graphNodes: 1,
    graphEdges: 0,
    compatibility: "unverified",
    inspectionDigest: "",
    ...flags,
  };
  return sealInspection(v);
}
export function sealInspection(v: SkillInspection): SkillInspection {
  return {
    ...v,
    inspectionDigest: hash(
      `CodeSwitchOS/skill-static-inspection/v1\0${JSON.stringify([v.reference, v.target, v.facts, v.resolvedDependencies, v.blockers, v.graphNodes, v.graphEdges, v.compatibility, false, false])}`,
    ),
  };
}
export function apiFixture() {
  return {
    ...createLearningApi(null),
    transport: "native" as const,
    previewSkillBundle: vi.fn(async (r: SkillPreviewRequest) => preview(r)),
    importSkillBundle: vi.fn(
      async (r: Extract<SkillMutation, { kind: "import" }>["request"]) =>
        receipt({ kind: "import", request: r }),
    ),
    getSkills: vi.fn().mockResolvedValue(page()),
    inspectSkill: vi.fn(async (r: SkillInspectionRequest) => inspection(r)),
    changeSkillScope: vi.fn(
      async (r: Extract<SkillMutation, { kind: "scopeApproval" }>["request"]) =>
        receipt({ kind: "scopeApproval", request: r }),
    ),
    getSkillReceipt: vi.fn().mockResolvedValue(null),
    saveSkillBundle: vi.fn(async (request: SkillSaveRequest) => saveView(request)),
    getSkillSaveHistory: vi.fn(async (request: import("@codeswitchos/shared").SkillSaveHistoryRequest): Promise<import("@codeswitchos/shared").SkillSaveHistoryPage> => ({projectId:request.projectId,throughSequence:"0",nextCursor:null,entries:[],complete:false,executionAvailable:false})),
    inspectSkillSaveHistory: vi.fn(async (_request: SkillSaveRequest): Promise<import("@codeswitchos/shared").SkillSaveReceipt | null> => null),
    inspectSkillBundleSave: vi.fn(async (request: SkillSaveRequest): Promise<SkillSaveView> => ({ request, receipt: null, activity: "none" })),
  };
}
export function selectedFile(text = content): File {
  const b = new TextEncoder().encode(text);
  return {
    name: "skill.json",
    size: b.byteLength,
    arrayBuffer: vi.fn(async () => b.buffer),
  } as unknown as File;
}
export function deferred<T>() {
  let resolve!: (v: T) => void, reject!: (v: unknown) => void;
  const promise = new Promise<T>((yes, no) => {
    resolve = yes;
    reject = no;
  });
  return { promise, resolve, reject };
}

// Synthetic directory DTOs for frontend behavior only; actual native wire is a separate fixture.
export function directorySelection(): SkillDirectorySelection {
  const files: SkillDirectorySelection["files"] = [
    { path: ".hidden", class: "other", mode: 384, bytes: 6, sha256: hash("hidden") },
    { path: "SKILL.md", class: "instruction", mode: 420, bytes: 12, sha256: hash("Instructions") },
    { path: "agents/provider.yaml", class: "providerMetadata", mode: 420, bytes: 8, sha256: hash("metadata") },
    { path: "assets/image.bin", class: "asset", mode: 416, bytes: 3, sha256: createHash("sha256").update(new Uint8Array([0, 128, 255])).digest("hex") },
    { path: "references/café-雪.md", class: "reference", mode: 420, bytes: 9, sha256: hash("reference") },
    { path: "scripts/run.sh", class: "script", mode: 488, bytes: 4, sha256: hash("echo") },
  ];
  return { projectId, projectRevision, captureId: id(70), captureDigest: hash("synthetic captured tree"), files, rawBytes: files.reduce((sum, file) => sum + file.bytes, 0), nonAtomic: true, ...flags };
}
export function directorySidecar(): SkillSidecar {
  return { namespace: "fixture", name: "directory", version: "1", origin: "User-selected fixture", license: "MIT", entrypoints: ["SKILL.md"], dependencies: [{ kind: "runtime", provider: "codex", constraint: "unverified" }], declaredPermissions: ["read selected inputs"], nativeOnly: null, overlayBase: null };
}
export function directoryPreview(request: SkillDirectoryPreviewRequest): SkillPreview {
  const selection = directorySelection();
  return { projectId: request.scope.expectedProjectId, projectRevision: request.scope.expectedProjectRevision, previewId: id(71), inputHash: hash(JSON.stringify(request)), reference: { namespace: request.sidecar.namespace, name: request.sidecar.name, version: request.sidecar.version, bundleHash: hash("synthetic complete directory bundle") }, sidecar: request.sidecar, files: selection.files.map((file, index) => ({ ...file, class: request.classes[index].class })), rawBytes: selection.rawBytes, quarantine: true, ...flags };
}
export function directoryApiFixture() {
  return { ...apiFixture(), chooseSkillDirectory: vi.fn().mockResolvedValue(directorySelection()), previewSkillDirectory: vi.fn(async (request: SkillDirectoryPreviewRequest) => directoryPreview(request)) };
}

export function saveView(request: SkillSaveRequest, stage: "saved" | "cancelled" = "saved", fileName = "chosen-skill.json"): SkillSaveView {
  return { request, activity: "none", receipt: {
    request, stage, contentHash: "f".repeat(64), fileCount: 1, rawBytes: 5,
    contentBytes: 400, writtenBytes: stage === "saved" ? 400 : 0,
    fileName: stage === "saved" ? fileName : null, receiptRevision: stage === "saved" ? 3 : 2, ...flags,
  } };
}
