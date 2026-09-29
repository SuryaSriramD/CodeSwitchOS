import { useEffect, useRef, useState } from "react";
import type { CoordinatorApi, ManagedRootKind, OfflineRecoveryRequest, OfflineSummary, RestoredDirectoryCursor, RestoredDirectoryPage, RestoredGeneration } from "@codeswitchos/shared";

const labels: Record<ManagedRootKind, string> = { workspaces: "Managed working copies", "peer-integrations": "Combined agent results", "learning-evaluations": "Learning evaluations" };
const kinds = Object.keys(labels) as ManagedRootKind[];
const bytes = (value: number) => `${value.toLocaleString()} bytes`;
const safePart = (value: unknown): value is string => typeof value === "string" && !!value && value.length <= 1024 && ![".", ".."].includes(value) && !/[\\/\x00-\x1f\x7f]/.test(value);
const childPath = (directory: string, name: string) => directory ? `${directory}/${name}` : name;
type Preview = Awaited<ReturnType<NonNullable<CoordinatorApi["readRestoredFile"]>>>;
const record = (value: unknown): value is Record<string, unknown> => !!value && typeof value === "object" && !Array.isArray(value);
const bounded = (value: unknown): value is string => typeof value === "string" && value.length > 0 && value.length <= 4096;
const absolute = (value: unknown): value is string => bounded(value) && value.startsWith("/") && !value.includes("\0");
const rootKind = (value: unknown): value is ManagedRootKind => kinds.includes(value as ManagedRootKind);
export function validRestoredGeneration(value: unknown): value is RestoredGeneration {
  if (!record(value) || typeof value.id !== "string" || !/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(value.id) || !absolute(value.directory) || typeof value.active !== "boolean" || typeof value.managedWorkspaces !== "boolean") return false;
  if (!Array.isArray(value.copies) || value.copies.length > 256 || value.copies.some(copy => !record(copy) || !bounded(copy.workingCopyId) || !bounded(copy.projectId) || !absolute(copy.savedRoot) || (copy.restoredRoot !== null && !absolute(copy.restoredRoot)))) return false;
  if (!Array.isArray(value.rootMappings) || value.rootMappings.length > 195 || value.rootMappings.some(mapping => !record(mapping) || !rootKind(mapping.kind) || !absolute(mapping.sourcePrefix) || !absolute(mapping.restoredPrefix))) return false;
  if (!Array.isArray(value.artifacts) || value.artifacts.length > 4096 || value.artifacts.some(artifact => !record(artifact) || !rootKind(artifact.kind) || artifact.inspectionOnly !== true || !absolute(artifact.savedRoot) || (artifact.restoredRoot !== null && !absolute(artifact.restoredRoot)) || (artifact.recordId !== null && !bounded(artifact.recordId)) || (artifact.projectId !== null && !bounded(artifact.projectId)))) return false;
  return true;
}

export function ManagedRootSummary({ value }: { value: OfflineSummary }) {
  if (!value.managedRoots?.length) return <p>{value.managedWorkspaceContentsIncluded ? "Private managed working copies are included." : "This package has no managed working-copy archive."}</p>;
  return <section aria-label="Managed data in this backup">
    <p>Managed data included in backup format {value.formatVersion ?? "unknown"}:</p>
    <ul>{value.managedRoots.map(root => <li key={root.kind}>
      {labels[root.kind]}: {root.included ? <>included{(value.formatVersion ?? 0) >= 3 && <> · {root.entryCount.toLocaleString()} entries · {bytes(root.plaintextBytes)}</>}</> : "not present in the source"}
    </li>)}</ul>
  </section>;
}

/** Authenticated inspection capabilities are retained natively by request ID.
 * No source/restored absolute path is ever sent back as filesystem authority. */
export function RestoredArtifacts({ api, request, generation, disabled, onBusy }: {
  api: CoordinatorApi; request: OfflineRecoveryRequest; generation: RestoredGeneration; disabled: boolean; onBusy(value: boolean): void;
}) {
  const roots = kinds.filter(kind => generation.rootMappings.some(mapping => mapping.kind === kind));
  const [kind, setKind] = useState<ManagedRootKind | null>(roots[0] ?? null), [path, setPath] = useState("");
  const [page, setPage] = useState<RestoredDirectoryPage | null>(null), [loading, setLoading] = useState(false);
  const [preview, setPreview] = useState<Preview | null>(null), [previewLoading, setPreviewLoading] = useState(false);
  const [activeReads, setActiveReads] = useState(0);
  const [error, setError] = useState<string | null>(null), [previewError, setPreviewError] = useState<string | null>(null);
  const [visibleArtifacts, setVisibleArtifacts] = useState(24);
  const listing = useRef(0), reading = useRef(0), live = useRef(true), blocked = useRef(disabled); blocked.current = disabled;
  const busyCallback = useRef(onBusy); busyCallback.current = onBusy;
  const available = !!api.listRestoredDirectory && !!api.readRestoredFile;
  useEffect(() => { live.current = true; return () => { live.current = false; listing.current++; reading.current++; busyCallback.current(false); }; }, []);
  useEffect(() => { onBusy(activeReads > 0); }, [activeReads, onBusy]);

  async function load(nextKind: ManagedRootKind, nextPath: string, cursor?: RestoredDirectoryCursor | null, previous?: RestoredDirectoryPage) {
    if (!api.listRestoredDirectory || blocked.current) return;
    const attempt = ++listing.current; setLoading(true); setError(null); setActiveReads(value => value + 1);
    try {
      const result = await api.listRestoredDirectory({ sessionId: request.sessionId, requestId: request.requestId, kind: nextKind, relativePath: nextPath, ...(cursor ? { cursor } : {}) });
      if (!live.current || attempt !== listing.current) return;
      const next = result.page;
      if (result.sessionId !== request.sessionId || result.requestId !== request.requestId || result.generationId !== generation.id || !next || next.kind !== nextKind || next.relativePath !== nextPath || !Array.isArray(next.entries) || next.entries.length > 200) throw Error("Recovered directory response did not match this inspection. Refresh the folder.");
      if (next.entries.some(entry => !safePart(entry.name) || entry.relativePath !== childPath(nextPath, entry.name) || !["file", "directory", "symlink"].includes(entry.kind) || !Number.isSafeInteger(entry.bytes) || entry.bytes < 0)) throw Error("Recovered directory contains an invalid entry. Refresh the folder.");
      if (next.nextCursor !== null && (!record(next.nextCursor) || !bounded(next.nextCursor.directoryToken) || !safePart(next.nextCursor.afterName) || next.nextCursor.afterName !== next.entries.at(-1)?.name)) throw Error("Recovered directory cursor could not be verified. Refresh the folder.");
      const entries = [...(previous?.entries ?? []), ...next.entries];
      if (new Set(entries.map(entry => entry.relativePath)).size !== entries.length || (cursor && next.nextCursor && (next.nextCursor.directoryToken !== cursor.directoryToken || next.nextCursor.afterName === cursor.afterName))) throw Error("Recovered directory pages changed. Refresh the folder before loading more.");
      setPage({ ...next, entries });
    } catch (reason) { if (live.current && attempt === listing.current) setError(String(reason)); }
    finally { if (live.current) { setActiveReads(value => value - 1); if (attempt === listing.current) setLoading(false); } }
  }
  useEffect(() => { if (kind && !disabled) void load(kind, path); }, [kind, path, disabled]);
  function navigate(nextKind: ManagedRootKind, nextPath: string) {
    listing.current++; reading.current++; setLoading(false); setPreviewLoading(false); setPreview(null); setPreviewError(null); setPage(null); setError(null);
    if (nextKind === kind && nextPath === path) void load(nextKind, nextPath);
    else { setKind(nextKind); setPath(nextPath); }
  }
  async function openFile(relativePath: string) {
    if (!kind || disabled || !api.readRestoredFile) return;
    const attempt = ++reading.current, selectedKind = kind; setPreview(null); setPreviewError(null); setPreviewLoading(true); setActiveReads(value => value + 1);
    try {
      const result = await api.readRestoredFile({ sessionId: request.sessionId, requestId: request.requestId, kind: selectedKind, relativePath });
      if (!live.current || attempt !== reading.current) return;
      if (result.sessionId !== request.sessionId || result.requestId !== request.requestId || result.generationId !== generation.id || result.kind !== selectedKind || result.relativePath !== relativePath || !Number.isSafeInteger(result.bytes) || result.bytes < 0 || result.bytes > 32 * 1024 || typeof result.binary !== "boolean" || (result.binary ? result.content !== null : typeof result.content !== "string" || result.content.length > 32 * 1024 || new TextEncoder().encode(result.content).byteLength !== result.bytes)) throw Error("Recovered file response did not match this inspection or exceeded the preview limit.");
      setPreview(result);
    } catch (reason) { if (live.current && attempt === reading.current) setPreviewError(String(reason)); }
    finally { if (live.current) { setActiveReads(value => value - 1); if (attempt === reading.current) setPreviewLoading(false); } }
  }
  function artifactPath(artifact: RestoredGeneration["artifacts"][number]) {
    if (!artifact.inspectionOnly || !artifact.restoredRoot) return null;
    const mapping = generation.rootMappings.find(mapping => mapping.kind === artifact.kind && (artifact.restoredRoot === mapping.restoredPrefix || artifact.restoredRoot!.startsWith(`${mapping.restoredPrefix}/`)));
    if (!mapping) return null;
    const relative = artifact.restoredRoot.slice(mapping.restoredPrefix.length).replace(/^\//, "");
    return relative.split("/").filter(Boolean).every(safePart) ? relative : null;
  }

  return <section aria-label="Recovered files" className="restored-artifacts">
    <h4>Recovered files</h4>
    <p>Browse this verified restored generation. Previews are read-only; saved tasks and agent results remain inactive.</p>
    <details><summary>Recovered results and original locations</summary>
      <ul>{generation.artifacts.slice(0, visibleArtifacts).map((artifact, index) => {
        const relative = artifactPath(artifact);
        return <li key={`${artifact.kind}:${artifact.recordId}:${artifact.savedRoot}:${index}`}>
          <strong>{labels[artifact.kind]}</strong> · {artifact.recordId ?? "All files, including unassociated results"}
          {artifact.projectId && <> · Project {artifact.projectId}</>}
          <div>Original location: <code>{artifact.savedRoot}</code></div>
          {relative !== null ? <button className="button" disabled={disabled || !available} onClick={() => navigate(artifact.kind, relative)}>Browse recovered files</button> : <span>Original location is unavailable in this generation.</span>}
        </li>;
      })}</ul>
      {visibleArtifacts < generation.artifacts.length && <button className="button" onClick={() => setVisibleArtifacts(value => value + 24)}>Show more recovered results</button>}
    </details>
    {!available ? <p role="status">File inspection is unavailable in this application build.</p> : roots.length ? <>
      <label>Recovered folder <select aria-label="Recovered folder" value={kind ?? ""} disabled={disabled} onChange={event => navigate(event.target.value as ManagedRootKind, "")}>
        {roots.map(root => <option key={root} value={root}>{labels[root]}</option>)}
      </select></label>
      <div className="button-row">
        <button className="button" disabled={disabled || !path} onClick={() => kind && navigate(kind, path.split("/").slice(0, -1).join("/"))}>Parent folder</button>
        <button className="button" disabled={disabled || loading} onClick={() => kind && navigate(kind, path)}>Refresh recovered folder</button>
      </div>
      <p>Folder: <code>{path || "/"}</code></p>
      {loading && <p role="status">Reading recovered folder…</p>}
      {error && <p role="alert">{error}</p>}
      {page && <ul aria-label="Recovered directory entries">{page.entries.map(entry => <li key={entry.relativePath}>
        {entry.kind === "symlink" ? <span>{entry.name} · Symbolic link (not followed)</span> : <button className="button" disabled={disabled} onClick={() => entry.kind === "directory" ? kind && navigate(kind, entry.relativePath) : void openFile(entry.relativePath)}>
          {entry.name}{entry.kind === "directory" ? "/" : ""}
        </button>}
        {entry.kind === "file" && <span> · {bytes(entry.bytes)}</span>}
      </li>)}</ul>}
      {page && !page.entries.length && <p>This recovered folder is empty.</p>}
      {page?.nextCursor && <button className="button" disabled={disabled || loading || !!error} onClick={() => kind && void load(kind, path, page.nextCursor, page)}>Load more recovered files</button>}
      {previewLoading && <p role="status">Reading file preview…</p>}
      {previewError && <p role="alert">{previewError}</p>}
      {preview && <section aria-label="Read-only recovered file preview">
        <h5>{preview.relativePath}</h5><p>{bytes(preview.bytes)} · Read-only</p>
        {preview.binary ? <p>This binary file has no text preview.</p> : <pre tabIndex={0} style={{ maxHeight: 320, overflow: "auto", whiteSpace: "pre-wrap", overflowWrap: "anywhere" }}>{preview.content}</pre>}
      </section>}
      <p>Text previews support files up to 32 KiB. Files are never opened in the editor or executed.</p>
    </> : <p>This generation has no included managed folders to browse.</p>}
  </section>;
}
