import type {
  SkillApproval,
  SkillDependency,
  SkillFileView,
  SkillInspection,
  SkillInspectionRequest,
  SkillListRequest,
  SkillMutation,
  SkillPreview,
  SkillReceipt,
  SkillRegistryPage,
  SkillSaveRequest,
  SkillSaveView,
  SkillScope,
  SkillSidecar,
  SkillSource,
  SkillSummary,
  SkillTarget,
  SkillVersionRef,
} from "@codeswitchos/shared";
import { skillSha256 } from "./skills-hub-file";
const fail = (): never => {
  throw new Error(
    "The Skills response is invalid or stale. Refresh the original project; saved results remain unchanged.",
  );
};
const bytes = (s: string) => new TextEncoder().encode(s).length;
const obj = (v: unknown, keys: string): Record<string, unknown> => {
  if (!v || typeof v !== "object" || Array.isArray(v)) return fail();
  const o = v as Record<string, unknown>;
  const ks = keys.split(" ");
  if (
    Object.keys(o).length !== ks.length ||
    ks.some((k) => !Object.hasOwn(o, k))
  )
    return fail();
  return o;
};
const str = (v: unknown, max: number, empty = false): string =>
  typeof v === "string" &&
  bytes(v) <= max &&
  (empty || v.length > 0) &&
  !/[\u0000-\u001f\u007f-\u009f]/u.test(v)
    ? v
    : fail();
const label = (v: unknown, max: number, empty = false) => {
  const s = str(v, max, empty);
  if (s.trim() !== s) fail();
  return s;
};
const num = (v: unknown, max = Number.MAX_SAFE_INTEGER, min = 0): number =>
  typeof v === "number" && Number.isSafeInteger(v) && v >= min && v <= max
    ? v
    : fail();
const bool = (v: unknown): boolean => (typeof v === "boolean" ? v : fail());
const uuid = (v: unknown): string =>
  typeof v === "string" &&
  /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(v) &&
  v !== "00000000-0000-0000-0000-000000000000"
    ? v
    : fail();
const hash = (v: unknown): string =>
  typeof v === "string" && /^[0-9a-f]{64}$/.test(v) ? v : fail();
const choose = <T extends string>(v: unknown, values: readonly T[]): T =>
  typeof v === "string" && values.includes(v as T) ? (v as T) : fail();
const arr = <T>(v: unknown, max: number, read: (x: unknown) => T): T[] =>
  Array.isArray(v) && v.length <= max ? v.map(read) : fail();
function unique<T>(v: T[], key: (x: T) => string = stable): T[] {
  if (new Set(v.map(key)).size !== v.length) fail();
  return v;
}
function inert(v: Record<string, unknown>) {
  if (v.effectiveEnabled !== false || v.executionAvailable !== false) fail();
  return {
    effectiveEnabled: false as const,
    executionAvailable: false as const,
  };
}
export function stable(v: unknown): string {
  if (v === null || typeof v !== "object") return JSON.stringify(v);
  if (Array.isArray(v)) return `[${v.map(stable).join(",")}]`;
  return `{${Object.keys(v)
    .sort()
    .map(
      (k) =>
        `${JSON.stringify(k)}:${stable((v as Record<string, unknown>)[k])}`,
    )
    .join(",")}}`;
}
export const same = (a: unknown, b: unknown) => stable(a) === stable(b);
export function skillRef(v: unknown): SkillVersionRef {
  const o = obj(v, "namespace name version bundleHash");
  return {
    namespace: label(o.namespace, 128),
    name: label(o.name, 128),
    version: label(o.version, 128),
    bundleHash: hash(o.bundleHash),
  };
}
function target(v: unknown): SkillTarget {
  const o = obj(v, "provider role");
  return {
    provider: choose(o.provider, ["claude", "codex"]),
    role: choose(o.role, ["supervisor", "worker"]),
  };
}
function scope(v: unknown): SkillScope {
  const o = obj(v, "expectedProjectId expectedProjectRevision");
  return {
    expectedProjectId: uuid(o.expectedProjectId),
    expectedProjectRevision: num(
      o.expectedProjectRevision,
      Number.MAX_SAFE_INTEGER,
      1,
    ),
  };
}
function comparePath(a: string, b: string): number {
  const x = new TextEncoder().encode(a),
    y = new TextEncoder().encode(b);
  for (let i = 0; i < Math.min(x.length, y.length); i++) {
    if (x[i] !== y[i]) return x[i] - y[i];
  }
  return x.length - y.length;
}
function path(v: unknown): string {
  const s = str(v, 512);
  if (
    s.includes("\\") ||
    /^[a-zA-Z]:\//.test(s) ||
    s.split("/").length > 32 ||
    s.split("/").some((c) => c === "" || c === "." || c === "..")
  )
    fail();
  return s;
}
function dependency(v: unknown): SkillDependency {
  if (!v || typeof v !== "object") return fail();
  const kind = (v as { kind: unknown }).kind;
  if (kind === "skill") {
    const o = obj(v, "kind reference");
    return { kind, reference: skillRef(o.reference) };
  }
  if (kind === "tool") {
    const o = obj(v, "kind name constraint");
    return {
      kind,
      name: label(o.name, 128),
      constraint: label(o.constraint, 256),
    };
  }
  if (kind === "runtime") {
    const o = obj(v, "kind provider constraint");
    return {
      kind,
      provider: choose(o.provider, ["claude", "codex"]),
      constraint: label(o.constraint, 256),
    };
  }
  if (kind === "authenticatedMcp") {
    const o = obj(v, "kind server capabilities");
    const capabilities = unique(arr(o.capabilities, 32, (x) => label(x, 128)));
    if (!capabilities.length) fail();
    return { kind, server: label(o.server, 256), capabilities };
  }
  return fail();
}
export function validateSkillSidecar(v: unknown, reference?: SkillVersionRef): SkillSidecar {
  const o = obj(
    v,
    "namespace name version origin license entrypoints dependencies declaredPermissions nativeOnly overlayBase",
  );
  const s: SkillSidecar = {
    namespace: label(o.namespace, 128),
    name: label(o.name, 128),
    version: label(o.version, 128),
    origin: label(o.origin, 1024, true),
    license: label(o.license, 1024, true),
    entrypoints: unique(arr(o.entrypoints, 16, path)),
    dependencies: unique(arr(o.dependencies, 32, dependency)),
    declaredPermissions: arr(o.declaredPermissions, 32, (x) => label(x, 512)),
    nativeOnly:
      o.nativeOnly === null ? null : choose(o.nativeOnly, ["claude", "codex"] as const),
    overlayBase: o.overlayBase === null ? null : skillRef(o.overlayBase),
  };
  if (
    (reference !== undefined && (s.namespace !== reference.namespace ||
    s.name !== reference.name ||
    s.version !== reference.version)) ||
    !s.entrypoints.length ||
    bytes(JSON.stringify(s)) > 16384
  )
    fail();
  return s;
}
function source(
  v: unknown,
  project: string,
  maxRevision: number,
  command?: string,
): SkillSource {
  const o = obj(v, "commandId eventId eventSequence revision");
  const prefix = `skill-registry:${project}:`;
  const key = str(o.commandId, 128);
  if (!key.startsWith(prefix)) fail();
  const id = uuid(key.slice(prefix.length));
  if (command && id !== command) fail();
  return {
    commandId: key,
    eventId: uuid(o.eventId),
    eventSequence: num(o.eventSequence, Number.MAX_SAFE_INTEGER, 1),
    revision: num(o.revision, maxRevision, 1),
  };
}
export function validateSkillManifest(value: unknown): SkillFileView[] {
  const manifest = arr(value, 1024, (x) => {
    const f = obj(x, "path class mode bytes sha256");
    const mode = num(f.mode, 511);
    return {
      path: path(f.path),
      class: choose(f.class, [
        "instruction",
        "script",
        "reference",
        "asset",
        "providerMetadata",
        "other",
      ]),
      mode,
      bytes: num(f.bytes, 8 * 1024 * 1024),
      sha256: hash(f.sha256),
    } as SkillFileView;
  });
  unique(manifest, (x) => x.path.replace(/[A-Z]/g, (c) => c.toLowerCase()));
  const paths = manifest.map((f) => f.path);
  const folded = paths.map((p) => p.replace(/[A-Z]/g, (c) => c.toLowerCase()));
  if (folded.some((p) => folded.some((q) => q !== p && p.startsWith(`${q}/`))))
    fail();
  if (
    !manifest.length ||
    manifest.some(
      (f, i) =>
        paths.some((p) => p !== f.path && f.path.startsWith(`${p}/`)) ||
        (i > 0 && comparePath(manifest[i - 1].path, f.path) >= 0),
    )
  )
    fail();
  return manifest;
}
export function validateSkillPreview(
  v: unknown,
  expected: SkillScope,
  inputHash: string,
): SkillPreview {
  const o = obj(
    v,
    "projectId projectRevision previewId inputHash reference sidecar files rawBytes quarantine effectiveEnabled executionAvailable",
  );
  const reference = skillRef(o.reference);
  const manifest = validateSkillManifest(o.files);
  const s = validateSkillSidecar(o.sidecar, reference);
  if (
    !manifest.some((f) => f.class === "instruction") ||
    s.entrypoints.some(
      (p) =>
        !manifest.some(
          (f) =>
            f.path === p && (f.class === "instruction" || f.class === "script"),
        ),
    )
  )
    fail();
  const rawBytes = num(o.rawBytes, 16 * 1024 * 1024);
  if (
    manifest.reduce((n, f) => n + f.bytes, 0) !== rawBytes ||
    o.projectId !== expected.expectedProjectId ||
    o.projectRevision !== expected.expectedProjectRevision ||
    o.inputHash !== inputHash ||
    o.quarantine !== true
  )
    fail();
  return {
    projectId: uuid(o.projectId),
    projectRevision: num(o.projectRevision),
    previewId: uuid(o.previewId),
    inputHash: hash(o.inputHash),
    reference,
    sidecar: s,
    files: manifest,
    rawBytes,
    quarantine: true,
    ...inert(o),
  };
}
function summary(v: unknown, p: string, r: number): SkillSummary {
  const o = obj(
    v,
    "reference sidecar fileCount rawBytes importSource quarantine effectiveEnabled executionAvailable",
  );
  const reference = skillRef(o.reference);
  if (o.quarantine !== true) fail();
  return {
    reference,
    sidecar: validateSkillSidecar(o.sidecar, reference),
    fileCount: num(o.fileCount, 1024, 1),
    rawBytes: num(o.rawBytes, 16 * 1024 * 1024),
    importSource: source(o.importSource, p, r),
    quarantine: true,
    ...inert(o),
  };
}
function approval(v: unknown): SkillApproval {
  const o = obj(
    v,
    "reference target desiredEnabled inspectionDigest generation commandId coreInstance coreGeneration effectiveEnabled executionAvailable",
  );
  return {
    reference: skillRef(o.reference),
    target: target(o.target),
    desiredEnabled: bool(o.desiredEnabled),
    inspectionDigest: hash(o.inspectionDigest),
    generation: num(o.generation, Number.MAX_SAFE_INTEGER, 1),
    commandId: uuid(o.commandId),
    coreInstance: uuid(o.coreInstance),
    coreGeneration: num(o.coreGeneration, Number.MAX_SAFE_INTEGER, 1),
    ...inert(o),
  };
}
export function approvalKey(
  a: Pick<SkillApproval, "reference" | "target">,
): string {
  return stable([a.reference.namespace, a.reference.name, a.target]);
}
export function validateSkillPage(
  v: unknown,
  request: SkillListRequest,
  previous: SkillRegistryPage | null = null,
): SkillRegistryPage {
  const o = obj(
    v,
    "projectId registryRevision total items approvals nextAfter effectiveEnabled executionAvailable",
  );
  const projectId = uuid(o.projectId),
    registryRevision = num(o.registryRevision),
    total = num(o.total, 128);
  if (
    projectId !== request.scope.expectedProjectId ||
    (request.expectedRegistryRevision !== null &&
      registryRevision !== request.expectedRegistryRevision) ||
    (previous?.projectId === projectId &&
      registryRevision < previous.registryRevision) ||
    request.after > total ||
    (registryRevision === 0) !== (total === 0)
  )
    fail();
  const items = unique(
    arr(o.items, 16, (x) => summary(x, projectId, registryRevision)),
    (x) => x.reference.bundleHash,
  );
  unique(items, (x) => x.importSource.commandId);
  unique(items, (x) => x.importSource.eventId);
  unique(items, (x) => String(x.importSource.eventSequence));
  if (total > registryRevision) fail();
  if (
    items.length !== Math.min(request.limit, total - request.after) ||
    items.some(
      (x, i) =>
        i > 0 && items[i - 1].reference.bundleHash >= x.reference.bundleHash,
    )
  )
    fail();
  const nextAfter = o.nextAfter === null ? null : num(o.nextAfter, 128);
  if (
    nextAfter !==
    (request.after + items.length < total ? request.after + items.length : null)
  )
    fail();
  const approvals = unique(arr(o.approvals, 64, approval), approvalKey);
  if (
    approvals.some(
      (a) =>
        a.generation > registryRevision ||
        !items.some((i) => same(i.reference, a.reference)),
    )
  )
    fail();
  if (previous?.projectId === projectId) {
    if (total < previous.total) fail();
    if (registryRevision === previous.registryRevision) {
      const repeated = items.map((i) => i.reference.bundleHash);
      const oldApprovals = previous.approvals.filter((a) =>
        repeated.includes(a.reference.bundleHash),
      );
      const previouslyLoaded = previous.items.map(
        (i) => i.reference.bundleHash,
      );
      const newApprovals = approvals.filter((a) =>
        previouslyLoaded.includes(a.reference.bundleHash),
      );
      if (
        oldApprovals.length !== newApprovals.length ||
        oldApprovals.some((a) => !newApprovals.some((b) => same(a, b)))
      )
        fail();
    }
    for (const item of items) {
      const old = previous.items.find(
        (i) => i.reference.bundleHash === item.reference.bundleHash,
      );
      if (old && !same(old, item)) fail();
    }
    for (const a of approvals) {
      const old = previous.approvals.find(
        (x) => approvalKey(x) === approvalKey(a),
      );
      if (
        old &&
        (a.generation < old.generation ||
          (a.generation === old.generation && !same(old, a)) ||
          (a.generation > old.generation && a.commandId === old.commandId))
      )
        fail();
    }
    if (
      registryRevision === previous.registryRevision &&
      total !== previous.total
    )
      fail();
  }
  return {
    projectId,
    registryRevision,
    total,
    items,
    approvals,
    nextAfter,
    ...inert(o),
  };
}
function mutation(v: unknown): SkillMutation {
  if (!v || typeof v !== "object") return fail();
  const o = obj(v, "kind request");
  if (o.kind === "import") {
    const r = obj(
      o.request,
      "commandId scope expectedRegistryRevision previewId inputHash reference",
    );
    return {
      kind: "import",
      request: {
        commandId: uuid(r.commandId),
        scope: scope(r.scope),
        expectedRegistryRevision: num(r.expectedRegistryRevision),
        previewId: uuid(r.previewId),
        inputHash: hash(r.inputHash),
        reference: skillRef(r.reference),
      },
    };
  }
  if (o.kind === "scopeApproval") {
    const r = obj(
      o.request,
      "commandId scope expectedRegistryRevision reference target inspectionDigest desiredEnabled",
    );
    return {
      kind: "scopeApproval",
      request: {
        commandId: uuid(r.commandId),
        scope: scope(r.scope),
        expectedRegistryRevision: num(r.expectedRegistryRevision),
        reference: skillRef(r.reference),
        target: target(r.target),
        inspectionDigest: hash(r.inspectionDigest),
        desiredEnabled: bool(r.desiredEnabled),
      },
    };
  }
  return fail();
}
export function validateSkillReceipt(
  v: unknown,
  expected: SkillMutation,
): SkillReceipt {
  const o = obj(
    v,
    "projectId commandId registryRevision mutation source coreInstance coreGeneration duplicate effectiveEnabled executionAvailable",
  );
  const m = mutation(o.mutation),
    r = m.request;
  const projectId = uuid(o.projectId),
    commandId = uuid(o.commandId),
    registryRevision = num(o.registryRevision, Number.MAX_SAFE_INTEGER, 1);
  if (
    !same(m, expected) ||
    projectId !== r.scope.expectedProjectId ||
    commandId !== r.commandId ||
    registryRevision !== r.expectedRegistryRevision + 1
  )
    fail();
  const s = source(o.source, projectId, registryRevision, commandId);
  if (s.revision !== registryRevision) fail();
  return {
    projectId,
    commandId,
    registryRevision,
    mutation: m,
    source: s,
    coreInstance: uuid(o.coreInstance),
    coreGeneration: num(o.coreGeneration, Number.MAX_SAFE_INTEGER, 1),
    duplicate: bool(o.duplicate),
    ...inert(o),
  };
}
const blockerCodes = [
  "inspectionFactLimit",
  "missingExactDependency",
  "dependencyCycle",
  "dependencyDepthLimit",
  "dependencyNodeLimit",
  "pathPortabilityUnverified",
  "nativeMaterializationUnverified",
  "providerMetadataUninterpreted",
  "scriptPrerequisitesUnverified",
  "nativeTargetUnavailable",
  "permissionsUnverified",
  "toolDependencyUnverified",
  "runtimeDependencyUnverified",
  "authenticatedMcpUnverified",
  "dependencyEdgeLimit",
  "nativeInvocationUnverified",
] as const;
const factCodes = [
  ...blockerCodes,
  "authenticatedImportManifest",
  "originAndLicense",
  "nativeOnly",
  "permissions",
  "exactSkillDependency",
  "toolDependency",
  "runtimeDependency",
  "authenticatedMcpDependency",
  "overlayBase",
] as const;
export async function validateSkillInspection(
  v: unknown,
  request: SkillInspectionRequest,
): Promise<SkillInspection> {
  const o = obj(
    v,
    "reference target registryRevision facts resolvedDependencies blockers graphNodes graphEdges compatibility inspectionDigest effectiveEnabled executionAvailable",
  );
  const reference = skillRef(o.reference),
    t = target(o.target),
    registryRevision = num(o.registryRevision, Number.MAX_SAFE_INTEGER, 1);
  if (
    !same(reference, request.reference) ||
    !same(t, request.target) ||
    registryRevision !== request.expectedRegistryRevision
  )
    fail();
  const facts = arr(o.facts, 1024, (x) => {
    const f = obj(x, "basis code bundleHash detail");
    return {
      basis: choose(f.basis, ["declared", "inspected", "unverified"]),
      code: choose(f.code, factCodes),
      bundleHash: hash(f.bundleHash),
      detail: str(f.detail, 16384, true),
    };
  });
  const resolvedDependencies = unique(
    arr(o.resolvedDependencies, 63, skillRef),
    (x) => x.bundleHash,
  );
  if (
    resolvedDependencies.some(
      (r, i) =>
        r.bundleHash === reference.bundleHash ||
        (i > 0 && resolvedDependencies[i - 1].bundleHash >= r.bundleHash),
    )
  )
    fail();
  const blockers = unique(
    arr(o.blockers, blockerCodes.length, (x) => choose(x, blockerCodes)),
  );
  if (
    !blockers.includes("nativeInvocationUnverified") ||
    !blockers.includes("nativeMaterializationUnverified") ||
    blockers.some((x, i) => i > 0 && blockers[i - 1] >= x)
  )
    fail();
  const graphNodes = num(o.graphNodes, 64, 1),
    graphEdges = num(o.graphEdges, 256),
    compatibility = choose(o.compatibility, [
      "unverified",
      "nativeTargetUnavailable",
    ]);
  if (
    graphNodes !== resolvedDependencies.length + 1 ||
    (compatibility === "nativeTargetUnavailable") !==
      blockers.includes("nativeTargetUnavailable")
  )
    fail();
  const flags = inert(o),
    inspectionDigest = hash(o.inspectionDigest);
  const semantic = [
    reference,
    t,
    facts,
    resolvedDependencies,
    blockers,
    graphNodes,
    graphEdges,
    compatibility,
    false,
    false,
  ];
  if (
    (await skillSha256(
      `CodeSwitchOS/skill-static-inspection/v1\0${JSON.stringify(semantic)}`,
    )) !== inspectionDigest
  )
    fail();
  return {
    reference,
    target: t,
    registryRevision,
    facts,
    resolvedDependencies,
    blockers,
    graphNodes,
    graphEdges,
    compatibility,
    inspectionDigest,
    ...flags,
  };
}
function saveRequest(v: unknown): SkillSaveRequest {
  const o = obj(v, "saveRequestId scope reference expectedRegistryRevision");
  const scope = obj(o.scope, "expectedProjectId expectedProjectRevision");
  return {
    saveRequestId: uuid(o.saveRequestId),
    scope: { expectedProjectId: uuid(scope.expectedProjectId), expectedProjectRevision: num(scope.expectedProjectRevision, Number.MAX_SAFE_INTEGER, 1) },
    reference: skillRef(o.reference),
    expectedRegistryRevision: num(o.expectedRegistryRevision, Number.MAX_SAFE_INTEGER, 1),
  };
}
export function validateSkillSave(v: unknown, request: SkillSaveRequest): SkillSaveView {
  const o = obj(v, "request receipt activity");
  const original = saveRequest(o.request);
  if (!same(original, request)) fail();
  const activity = choose(o.activity, ["preparing", "chooser", "writing", "recoveryRequired", "none"]);
  if (o.receipt === null) return { request: original, receipt: null, activity };
  const r = obj(o.receipt, "request stage contentHash fileCount rawBytes contentBytes fileName writtenBytes receiptRevision effectiveEnabled executionAvailable");
  const source = saveRequest(r.request);
  if (!same(source, request)) fail();
  const stage = choose(r.stage, ["prepared", "writeClaimed", "cancelled", "saved", "recoveryRequired"]);
  const contentBytes = num(r.contentBytes, 24 * 1024 * 1024, 1);
  const writtenBytes = num(r.writtenBytes, contentBytes);
  const receiptRevision = num(r.receiptRevision, 3, 1);
  const fileName = r.fileName === null ? null : str(r.fileName, 256);
  if (fileName !== null && (fileName === "." || fileName === ".." || fileName.includes("/") || fileName.includes("\\"))) fail();
  const valid = stage === "prepared" ? receiptRevision === 1 && fileName === null && writtenBytes === 0
    : stage === "cancelled" ? receiptRevision === 2 && fileName === null && writtenBytes === 0
    : stage === "writeClaimed" ? receiptRevision === 2 && fileName !== null && writtenBytes === 0
    : stage === "saved" ? receiptRevision === 3 && fileName !== null && writtenBytes === contentBytes
    : receiptRevision === 3 && fileName !== null;
  if (!valid) fail();
  return { request: original, activity, receipt: {
    request: source, stage, contentHash: hash(r.contentHash), fileCount: num(r.fileCount, 1024, 1),
    rawBytes: num(r.rawBytes, 16 * 1024 * 1024), contentBytes, fileName, writtenBytes, receiptRevision, ...inert(r),
  } };
}
