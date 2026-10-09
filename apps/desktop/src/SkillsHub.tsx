import { SkillSaveHistory } from "./SkillSaveHistory";
import { SkillDirectoryImport, useSkillDirectoryBusy } from "./SkillDirectoryImport";
import { LearningProposals } from "./LearningProposals";
import { useEffect, useReducer, useRef, useState } from "react";
import { FileUp, RefreshCw } from "lucide-react";
import type {
  SkillInspection,
  SkillMutation,
  SkillScope,
  SkillSummary,
  SkillTarget,
  SkillVersionRef,
} from "@codeswitchos/shared";
import {
  notifySkills,
  skillsMessage,
  skillsOwner,
  type SkillsApi,
} from "./skills-hub-owner";
import { readSkillFile, skillSha256 } from "./skills-hub-file";
import {
  approvalKey,
  same,
  validateSkillInspection,
  validateSkillPage,
  validateSkillPreview,
  validateSkillReceipt,
  validateSkillSave,
} from "./skills-hub-validation";
import "./SkillsHub.css";
export function SkillsHub({
  api,
  projectId,
  projectRevision,
  projectName,
}: {
  api: SkillsApi;
  projectId: string | null;
  projectRevision: number;
  projectName: string;
}) {
  const owner = skillsOwner(api);
  const directoryBusy = useSkillDirectoryBusy();
  const chooser = useRef<{
    scope: SkillScope;
    key: string;
    api: SkillsApi;
    epoch: number;
  } | null>(null);
  const fileInput = useRef<HTMLInputElement>(null);
  const [, render] = useReducer((n) => n + 1, 0);
  const key = `${projectId}:${projectRevision}`;
  const live = useRef({ key, api, active: true, serial: 0 });
  live.current.key = key;
  live.current.api = api;
  const [reading, setReading] = useState(false),
    [selected, setSelected] = useState<string | null>(null),
    [target, setTarget] = useState<SkillTarget>({
      provider: "codex",
      role: "conversation",
    }),
    [inspection, setInspection] = useState<SkillInspection | null>(null),
    [error, setError] = useState<string | null>(null);
  useEffect(() => {
    const input = fileInput.current;
    const cancel = () => {
      chooser.current = null;
    };
    input?.addEventListener("cancel", cancel);
    return () => {
      input?.removeEventListener("cancel", cancel);
    };
  }, []);
  useEffect(() => {
    owner.listeners.add(render);
    return () => {
      owner.listeners.delete(render);
    };
  }, [owner]);
  useEffect(() => {
    live.current.active = true;
    live.current.serial++;
    owner.epoch++;
    if (owner.catalog) owner.catalog.fresh = false;
    setReading(false);
    setSelected(null);
    setInspection(null);
    setError(null);
    return () => {
      live.current.active = false;
      live.current.serial++;
      owner.epoch++;
      if (owner.catalog) owner.catalog.fresh = false;
    };
  }, [owner, key, api.transport]);
  const native = api.transport === "native",
    scope: SkillScope | null = projectId
      ? {
          expectedProjectId: projectId,
          expectedProjectRevision: projectRevision,
        }
      : null;
  const page = owner.catalog?.key === key ? owner.catalog.view : null;
  const fresh = !!page && !!owner.catalog?.fresh;
  const preview = owner.preview?.key === key ? owner.preview : null;
  const item =
    page?.items.find((i) => i.reference.bundleHash === selected) ?? null;
  const currentApproval = item
    ? (page?.approvals.find(
        (a) =>
          approvalKey(a) === approvalKey({ reference: item.reference, target }),
      ) ?? null)
    : null;
  const selectedApproval =
    currentApproval && item && same(currentApproval.reference, item.reference)
      ? currentApproval
      : null;
  const currentInspection =
    inspection &&
    item &&
    same(inspection.reference, item.reference) &&
    same(inspection.target, target) &&
    inspection.registryRevision === page?.registryRevision
      ? inspection
      : null;
  const busy = reading || owner.running || owner.checking || directoryBusy;
  const freshAction = native && scope && fresh && !busy && !owner.pending;
  function ticket() {
    const serial = ++live.current.serial;
    const k = key,
      a = api,
      epoch = owner.epoch;
    return () =>
      live.current.active &&
      live.current.key === k &&
      live.current.api === a &&
      live.current.api.transport === "native" &&
      live.current.serial === serial &&
      owner.epoch === epoch;
  }
  async function refresh(more = false) {
    if (!native || !scope || busy) return;
    const old = page;
    const request = {
      scope,
      expectedRegistryRevision: more && old ? old.registryRevision : null,
      after: more && old ? (old.nextAfter ?? 0) : 0,
      limit: 16,
    };
    const valid = ticket();
    if (owner.catalog) owner.catalog.fresh = false;
    setReading(true);
    setError(null);
    try {
      const result = await api.getSkills(request);
      if (!valid()) return;
      const v = validateSkillPage(result, request, old);
      let combined = v;
      if (more && old) {
        if (
          !old.nextAfter ||
          v.items.some((i) =>
            old.items.some(
              (p) => p.reference.bundleHash === i.reference.bundleHash,
            ),
          ) ||
          (old.items.at(-1)?.reference.bundleHash ?? "") >=
            (v.items[0]?.reference.bundleHash ?? "")
        )
          throw new Error(
            "The Skills page sequence changed. Refresh saved skills.",
          );
        combined = {
          ...v,
          items: [...old.items, ...v.items],
          approvals: [...old.approvals, ...v.approvals],
        };
      }
      owner.catalog = { key, view: combined, fresh: true };
      setInspection(null);
      notifySkills(owner);
    } catch (e) {
      if (valid()) setError(skillsMessage(e));
    } finally {
      if (valid()) setReading(false);
    }
  }
  async function pick(file: File, origin: NonNullable<typeof chooser.current>) {
    if (!native || !scope || busy || owner.pending) return;
    if (
      origin.api !== api ||
      origin.key !== key ||
      origin.epoch !== owner.epoch ||
      !same(origin.scope, scope)
    ) {
      setError(
        "The project changed while the chooser was open. Choose the bundle again for the intended project.",
      );
      return;
    }
    const originalScope = origin.scope,
      originalKey = origin.key;
    const valid = ticket();
    setReading(true);
    setError(null);
    try {
      const content = await readSkillFile(file);
      if (!valid()) return;
      const inputHash = await skillSha256(content);
      if (!valid()) return;
      const response = await api.previewSkillBundle({
        scope: originalScope,
        content,
      });
      if (!valid()) return;
      const view = validateSkillPreview(response, originalScope, inputHash);
      owner.preview = { key: originalKey, view, fileName: file.name };
      notifySkills(owner);
    } catch (e) {
      if (valid()) setError(skillsMessage(e));
    } finally {
      if (valid()) setReading(false);
    }
  }
  async function mutate(m: SkillMutation, retry = false) {
    if (
      !native ||
      owner.running ||
      owner.checking ||
      !scope ||
      !same(scope, m.request.scope) ||
      (retry ? owner.pending?.mutation !== m : !!owner.pending)
    )
      return;
    if (!retry) owner.pending = { mutation: m, projectName, absent: false };
    const original = owner.pending!;
    original.absent = false;
    owner.running = true;
    owner.error = null;
    owner.epoch++;
    live.current.serial++;
    setReading(false);
    if (owner.catalog) owner.catalog.fresh = false;
    notifySkills(owner);
    try {
      const result =
        m.kind === "import"
          ? await api.importSkillBundle(m.request)
          : await api.changeSkillScope(m.request);
      const receipt = validateSkillReceipt(result, m);
      owner.last = { receipt, projectName: original.projectName };
      owner.pending = null;
      if (m.kind === "import") owner.preview = null;
    } catch (e) {
      owner.error = skillsMessage(e);
    } finally {
      owner.running = false;
      notifySkills(owner);
    }
  }
  function importPreview() {
    if (!freshAction || !scope || !preview || !page) return;
    void mutate({
      kind: "import",
      request: {
        commandId: crypto.randomUUID(),
        scope,
        expectedRegistryRevision: page.registryRevision,
        previewId: preview.view.previewId,
        inputHash: preview.view.inputHash,
        reference: preview.view.reference,
      },
    });
  }
  async function inspect() {
    if (!freshAction || !scope || !item || !page) return;
    const request = {
      scope,
      reference: item.reference,
      target,
      expectedRegistryRevision: page.registryRevision,
    };
    const valid = ticket();
    setReading(true);
    setError(null);
    try {
      const result = await api.inspectSkill(request);
      if (!valid()) return;
      const v = await validateSkillInspection(result, request);
      if (valid()) setInspection(v);
    } catch (e) {
      if (valid()) setError(skillsMessage(e));
    } finally {
      if (valid()) setReading(false);
    }
  }
  function change(desiredEnabled: boolean) {
    if (!freshAction || !scope || !page || !item) return;
    const digest = desiredEnabled
      ? currentInspection?.inspectionDigest
      : selectedApproval?.inspectionDigest;
    if (!digest || (desiredEnabled && page.nextAfter !== null)) return;
    void mutate({
      kind: "scopeApproval",
      request: {
        commandId: crypto.randomUUID(),
        scope,
        expectedRegistryRevision: page.registryRevision,
        reference: item.reference,
        target,
        inspectionDigest: digest,
        desiredEnabled,
      },
    });
  }
  async function recover() {
    const original = owner.pending;
    if (!native || !original || owner.running || owner.checking) return;
    owner.checking = true;
    owner.error = null;
    notifySkills(owner);
    try {
      const m = original.mutation;
      const result = await api.getSkillReceipt({
        projectId: m.request.scope.expectedProjectId,
        commandId: m.request.commandId,
        mutation: m,
      });
      if (result === null) {
        original.absent = true;
      } else {
        const receipt = validateSkillReceipt(result, m);
        owner.last = { receipt, projectName: original.projectName };
        owner.pending = null;
        if (m.kind === "import") owner.preview = null;
      }
      owner.epoch++;
      live.current.serial++;
      setReading(false);
      if (owner.catalog) owner.catalog.fresh = false;
    } catch (e) {
      owner.error = skillsMessage(e);
    } finally {
      owner.checking = false;
      notifySkills(owner);
    }
  }
  function retire() {
    const p = owner.pending;
    if (!p?.absent || owner.running || owner.checking) return;
    owner.retired = {
      commandId: p.mutation.request.commandId,
      projectId: p.mutation.request.scope.expectedProjectId,
      projectName: p.projectName,
    };
    owner.pending = null;
    owner.preview = null;
    owner.epoch++;
    live.current.serial++;
    if (owner.catalog) owner.catalog.fresh = false;
    notifySkills(owner);
  }
  function acceptSave(original: NonNullable<typeof owner.saving>, value: unknown) {
    if (owner.saving !== original) return;
    const view = validateSkillSave(value, original.request);
    const prior = original.view?.receipt;
    if (prior && (!view.receipt || view.receipt.receiptRevision < prior.receiptRevision)) return;
    if (prior && view.receipt && (
      view.receipt.contentHash !== prior.contentHash || view.receipt.fileCount !== prior.fileCount ||
      view.receipt.rawBytes !== prior.rawBytes || view.receipt.contentBytes !== prior.contentBytes ||
      (prior.fileName !== null && view.receipt.fileName !== prior.fileName) ||
      (view.receipt.receiptRevision === prior.receiptRevision && !same(view.receipt, prior))
    )) throw new Error("The original save receipt changed. No file write was repeated.");
    original.view = view;
    if (view.receipt?.stage === "saved" || view.receipt?.stage === "cancelled") {
      owner.saved = { view, projectName: original.projectName };
      owner.saving = null;
    }
  }
  async function save() {
    if (!freshAction || !scope || !item || !page || owner.saving) return;
    const original = {
      request: { saveRequestId: crypto.randomUUID(), scope, reference: item.reference, expectedRegistryRevision: page.registryRevision },
      projectName, running: true, checking: false, view: null,
    };
    owner.saving = original;
    owner.error = null;
    notifySkills(owner);
    try { acceptSave(original, await api.saveSkillBundle(original.request)); }
    catch (e) { if (owner.saving === original) owner.error = skillsMessage(e); }
    finally { original.running = false; notifySkills(owner); }
  }
  async function recoverSave() {
    const original = owner.saving;
    if (!native || !original || original.checking) return;
    original.checking = true;
    owner.error = null;
    notifySkills(owner);
    try { acceptSave(original, await api.inspectSkillBundleSave(original.request)); }
    catch (e) { if (owner.saving === original) owner.error = skillsMessage(e); }
    finally { original.checking = false; notifySkills(owner); }
  }
  function chooseItem(i: SkillSummary) {
    live.current.serial++;
    setReading(false);
    setSelected(i.reference.bundleHash);
    setInspection(null);
  }
  return (
    <section className="skills-hub" aria-label="Skills Hub registry">
      <div className="skills-intro">
        <p>Add a skill, review its instructions, then choose it in your conversation.</p>
        <button
          className="skills-refresh"
          disabled={!native || !scope || busy}
          onClick={() => void refresh()}
        >
          <RefreshCw size={14} aria-hidden />
          Refresh saved skills
        </button>
      </div>
      {!native && (
        <p role="status">
          Skills Hub requires the native desktop app. Browser preview does not
          import or approve bundles.
        </p>
      )}
      {!projectId && (
        <p>Select a saved project to inspect its Skills registry.</p>
      )}
      <div className="skills-import-grid">
      <section className="skills-bundle-import" aria-label="Import portable skill bundle">
        <span className="skills-card-icon" aria-hidden><FileUp size={20} /></span>
        <h3>Import a skill bundle</h3>
        <p>Open a portable JSON bundle to preview its instructions and files.</p>
        <label>
          Choose portable skill bundle
          <input
            ref={fileInput}
            type="file"
            accept=".json,application/json"
            disabled={!native || !scope || busy || !!owner.pending}
            onClick={(e) => {
              if (!native || !scope || busy || owner.pending) {
                e.preventDefault();
                return;
              }
              chooser.current = {
                scope: { ...scope },
                key,
                api,
                epoch: owner.epoch,
              };
            }}
            onChange={(e) => {
              const f = e.currentTarget.files?.[0],
                origin = chooser.current;
              chooser.current = null;
              e.currentTarget.value = "";
              if (f && origin) void pick(f, origin);
              else if (f)
                setError(
                  "Open the chooser again for the intended project before selecting a bundle.",
                );
            }}
          />
        </label>
        <details>
          <summary>Supported files and limits</summary>
          <p>Import preserves instructions, scripts, references, assets and provider metadata. Nothing is executed. Portable JSON: at most 24 MiB; decoded files: 16 MiB total.</p>
        </details>
      </section>
      <SkillDirectoryImport api={api} scope={scope} disabled={busy || Boolean(owner.pending)}
        onPreview={(view, original) => {
          if (!native || !scope || !live.current.active || live.current.key !== key || live.current.api !== api || original.api !== api || !same(original.scope, scope) || owner.epoch !== original.epoch || owner.pending || owner.running || owner.checking || owner.preview !== original.previousPreview) return false;
          live.current.serial++;
          owner.preview = { key, view, fileName: "Selected directory (derived portable bundle)" };
          notifySkills(owner);
          return true;
        }}
        onInvalidatePreview={previewId => {
          if (owner.pending || owner.running || owner.checking || owner.preview?.view.previewId !== previewId) return;
          owner.preview = null;
          notifySkills(owner);
        }}
      />
      </div>
      <details className="skills-approval-help">
        <summary>How skill approval works</summary>
        <p>Approve an exact Skill version for Conversations and a provider, then select it explicitly in the chat composer. Approved instructions and text references guide that turn. This approval does not enable scripts, MCP servers, or additional tool permissions.</p>
      </details>
      {(error || owner.error) && <p role="alert">{error ?? owner.error}</p>}
      {owner.pending && (
        <aside className="skills-retained">
          <h3>Original command awaiting confirmation</h3>
          <p>
            {owner.pending.projectName} ·{" "}
            {owner.pending.mutation.request.scope.expectedProjectId}
          </p>
          <code>{owner.pending.mutation.request.commandId}</code>
          <p>
            {owner.pending.mutation.kind === "import"
              ? "Import complete bundle"
              : "Change desired scope"}{" "}
            · {owner.pending.mutation.request.reference.name} ·{" "}
            {owner.pending.mutation.request.reference.bundleHash}
          </p>
          <button
            disabled={!native || owner.running || owner.checking}
            onClick={() => void recover()}
          >
            Check original receipt
          </button>
          <button
            disabled={
              !native ||
              owner.running ||
              owner.checking ||
              !scope ||
              !same(scope, owner.pending.mutation.request.scope)
            }
            onClick={() => void mutate(owner.pending!.mutation, true)}
          >
            Retry exact original command
          </button>
          {owner.pending.absent && (
            <>
              <p>
                The original synchronous attempt has ended and no saved receipt
                was found. Retiring it does not report an import or approval.
              </p>
              <button onClick={retire}>Retire absent command</button>
            </>
          )}
        </aside>
      )}
      {owner.last && (
        <p role="status">
          Saved{" "}
          {owner.last.receipt.mutation.kind === "import"
            ? "import"
            : "desired scope"}{" "}
          for {owner.last.projectName} · registry revision{" "}
          {owner.last.receipt.registryRevision} · command{" "}
          {owner.last.receipt.commandId}. Refresh saved skills before another
          change.
        </p>
      )}
      {owner.retired && (
        <p>
          Retired absent command {owner.retired.commandId} from{" "}
          {owner.retired.projectName}; no success claimed.
        </p>
      )}
      {preview && (
        <section aria-label="Bundle preview">
          <h3>Quarantined preview — {preview.fileName}</h3>
          <Ref reference={preview.view.reference} />
          <p>
            {preview.view.files.length} files · {preview.view.rawBytes} decoded
            bytes · exact input SHA-256 {preview.view.inputHash}
          </p>
          <Sidecar summary={preview.view.sidecar} />
          <details>
            <summary>Complete file manifest</summary>
            <ul>
              {preview.view.files.map((f) => (
                <li key={f.path}>
                  <code>{f.path}</code> · {f.class} · mode{" "}
                  {f.mode.toString(8).padStart(3, "0")} · {f.bytes} bytes ·
                  SHA-256 {f.sha256}
                </li>
              ))}
            </ul>
          </details>
          <button disabled={!freshAction} onClick={importPreview}>
            Import this complete bundle
          </button>
          <button
            disabled={!!owner.pending || owner.running}
            onClick={() => {
              owner.preview = null;
              notifySkills(owner);
            }}
          >
            Discard unused preview locally
          </button>
        </section>
      )}
      {page && (
        <section aria-label="Saved skills">
          <h3>
            {page.total} saved immutable versions · registry revision{" "}
            {page.registryRevision}
          </h3>
          {!fresh && (
            <p>
              Last authenticated saved list. Refresh before changing desired
              scope.
            </p>
          )}
          <ul>
            {page.items.map((i) => (
              <li key={i.reference.bundleHash}>
                <button
                  onClick={() => chooseItem(i)}
                  aria-pressed={selected === i.reference.bundleHash}
                >
                  {i.reference.namespace}/{i.reference.name}{" "}
                  {i.reference.version}
                </button>
                <code>{i.reference.bundleHash}</code>
                <span>
                  {i.fileCount} files · {i.rawBytes} bytes · quarantine
                </span>
              </li>
            ))}
          </ul>
          {page.nextAfter !== null && (
            <button
              disabled={!fresh || busy}
              onClick={() => void refresh(true)}
            >
              Load next saved versions
            </button>
          )}
        </section>
      )}
      {item && (
        <section aria-label="Selected skill version">
          <h3>Exact version review</h3>
          <Ref reference={item.reference} />
          <Sidecar summary={item.sidecar} />
          <p>
            Original import: {item.importSource.commandId} · event{" "}
            {item.importSource.eventId}
          </p>
          <label>
            Target provider
            <select
              value={target.provider}
              onChange={(e) => {
                live.current.serial++;
                setReading(false);
                setInspection(null);
                setTarget({
                  ...target,
                  provider: e.target.value as SkillTarget["provider"],
                });
              }}
            >
              <option value="codex">Codex</option>
              <option value="claude">Claude Code</option>
            </select>
          </label>
          <label>
            Target role
            <select
              value={target.role}
              onChange={(e) => {
                live.current.serial++;
                setReading(false);
                setInspection(null);
                setTarget({
                  ...target,
                  role: e.target.value as SkillTarget["role"],
                });
              }}
            >
              <option value="conversation">Conversations</option>
              <option value="worker">Worker (legacy scope)</option>
              <option value="supervisor">Supervisor</option>
            </select>
          </label>
          {currentApproval && (
            <p>
              Saved scope command {currentApproval.commandId} · generation{" "}
              {currentApproval.generation} · exact desired hash{" "}
              {currentApproval.reference.bundleHash}
            </p>
          )}
          <p>
            Desired state:{" "}
            {selectedApproval?.desiredEnabled
              ? "approved"
              : currentApproval?.desiredEnabled
                ? "another exact version is approved"
                : page?.nextAfter !== null
                  ? "not established until all saved pages are loaded"
                  : "disabled or not approved"}
            . Effective enablement: unavailable.
          </p>
          <button disabled={!freshAction} onClick={() => void inspect()}>
            Inspect declared dependencies
          </button>
          {currentInspection && (
            <div>
              <h4>
                {currentInspection.compatibility === "nativeTargetUnavailable"
                  ? "Declared native target differs"
                  : "Native compatibility unverified"}
              </h4>
              <p>Inspection digest: {currentInspection.inspectionDigest}</p>
              <h4>Outstanding checks</h4>
              <ul>
                {currentInspection.blockers.map((b) => (
                  <li key={b}>{b}</li>
                ))}
              </ul>
              <h4>Declared, inspected and unverified facts</h4>
              <ul>
                {currentInspection.facts.map((f, i) => (
                  <li key={i}>
                    <strong>{f.basis}</strong> · {f.code}: {f.detail}{" "}
                    <code>{f.bundleHash}</code>
                  </li>
                ))}
              </ul>
              <details>
                <summary>
                  Exact resolved dependency versions (
                  {currentInspection.resolvedDependencies.length})
                </summary>
                {currentInspection.resolvedDependencies.map((r) => (
                  <Ref key={r.bundleHash} reference={r} />
                ))}
              </details>
            </div>
          )}
          {page?.nextAfter !== null && (
            <p>
              Load all saved version pages before changing desired selection, so
              the current scoped version is visible.
            </p>
          )}
          <p>
            Approving this exact version replaces the desired version for{" "}
            {item.reference.namespace}/{item.reference.name}, {target.provider}/
            {target.role}. Choosing an older saved version explicitly rolls back
            desired selection. {target.role==="conversation"?"Conversation invocation checks the exact approval and dependencies again before sending instructions. Other runtime prerequisites remain unsupported.":"This legacy scope does not authorize conversation invocation."}
          </p>
          <button
            disabled={
              !freshAction || !currentInspection || page?.nextAfter !== null
            }
            onClick={() => change(true)}
          >
            Approve exact desired version
          </button>
          <button
            disabled={!freshAction || !selectedApproval?.desiredEnabled}
            onClick={() => change(false)}
          >
            Disable desired version
          </button>
          <button
            disabled={!freshAction || !!owner.saving}
            onClick={() => void save()}
          >
            Save complete portable bundle
          </button>
        </section>
      )}
      {owner.saving && (
        <section aria-label="Original Skills save">
          <p role="status">
            {owner.saving.running ? "Save is in progress" : "The original save needs a status check"} for {owner.saving.projectName}.
            {owner.saving.view?.receipt?.stage === "recoveryRequired" && " A file may remain at the chosen destination. It will not be rewritten automatically."}
            {owner.saving.view && !owner.saving.view.receipt && " No saved receipt is available. The original request will not reopen the chooser."}
          </p>
          <button disabled={!native || owner.saving.checking} onClick={() => void recoverSave()}>
            {owner.saving.checking ? "Checking original save…" : "Check original save"}
          </button>
        </section>
      )}
      {owner.saved?.view.receipt && (
        <p role="status">
          {owner.saved.view.receipt.stage === "saved"
            ? `Saved ${owner.saved.view.receipt.fileName} (${owner.saved.view.receipt.writtenBytes} bytes)`
            : "Save cancelled; no file created"}{" "}
          for {owner.saved.projectName} · {owner.saved.view.request.reference.bundleHash} · portable SHA-256{" "}
          {owner.saved.view.receipt.contentHash}. Export excludes approvals, authentication and compatibility claims.
        </p>
      )}
      <SkillSaveHistory api={api} projectId={projectId} projectRevision={projectRevision} />
      <LearningProposals api={api} projectId={projectId} projectRevision={projectRevision} projectName={projectName} />
    </section>
  );
}
function Ref({ reference: r }: { reference: SkillVersionRef }) {
  return (
    <p>
      {r.namespace}/{r.name} · {r.version}
      <br />
      <code>{r.bundleHash}</code>
    </p>
  );
}
function Sidecar({ summary: s }: { summary: SkillSummary["sidecar"] }) {
  return (
    <details>
      <summary>Declared metadata, entrypoints and dependencies</summary>
      <p>
        Origin: {s.origin || "not declared"} · License:{" "}
        {s.license || "not declared"} · Native only:{" "}
        {s.nativeOnly ?? "not declared"}
      </p>
      <pre>
        {JSON.stringify(
          {
            entrypoints: s.entrypoints,
            dependencies: s.dependencies,
            declaredPermissions: s.declaredPermissions,
            overlayBase: s.overlayBase,
          },
          null,
          2,
        )}
      </pre>
      <p>
        Metadata is a declaration, not authenticated author identity, granted
        permissions or verified native support.
      </p>
    </details>
  );
}
