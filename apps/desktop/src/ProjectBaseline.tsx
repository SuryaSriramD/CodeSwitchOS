import { useCallback, useEffect, useRef, useState } from "react";
import { Database, RefreshCw, TriangleAlert } from "lucide-react";
import type {
  CaptureProjectBaselineRequest,
  CoordinatorApi,
  ProjectBaselineView,
} from "@codeswitchos/shared";

type Scope = {
  projectId: string | null;
  active: boolean;
  reading: boolean;
  timer?: ReturnType<typeof setTimeout>;
};
const message = (cause: unknown) =>
  cause instanceof Error
    ? cause.message
    : typeof cause === "string"
      ? cause
      : "Project snapshot could not complete. Refresh its saved selection before retrying.";
const pathsFrom = (text: string) =>
  text.split(/\r?\n/).filter((path) => path.length > 0);

/** Selection metadata only: this component never reads archive contents or enables execution. */
export function ProjectBaseline({
  api,
  projectId,
}: {
  api: CoordinatorApi;
  projectId: string | null;
}) {
  const [view, setView] = useState<ProjectBaselineView | null>(null);
  const viewRef = useRef<ProjectBaselineView | null>(null);
  const [paths, setPaths] = useState("");
  const pathsEdited = useRef(false);
  const [loading, setLoading] = useState(true);
  const [busy, setBusy] = useState(false);
  const busyRef = useRef(false);
  const [readError, setReadError] = useState<string | null>(null);
  const [captureError, setCaptureError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [retry, setRetry] = useState<CaptureProjectBaselineRequest | null>(
    null,
  );
  const projectRef = useRef(projectId);
  projectRef.current = projectId;
  const scopeRef = useRef<Scope>({ projectId, active: false, reading: false });

  const current = useCallback(
    (scope: Scope) =>
      scope.active &&
      scopeRef.current === scope &&
      projectRef.current === scope.projectId,
    [],
  );

  const accept = useCallback(
    (next: ProjectBaselineView, scope: Scope) => {
      if (!current(scope)) return false;
      if (next.projectId !== scope.projectId)
        throw new Error(
          "The registered current project changed. Refresh the workspace before capturing a snapshot.",
        );
      const previous = viewRef.current;
      if (previous?.projectId === next.projectId) {
        if (previous.selectionRevision > next.selectionRevision) return false;
        if (
          previous.selectionRevision === next.selectionRevision &&
          previous.selected?.captureId !== next.selected?.captureId
        )
          throw new Error(
            "Saved snapshot identity changed without a new selection revision. Refresh the workspace.",
          );
      }
      viewRef.current = next;
      setView(next);
      const status = next.captureStatus;
      if (status && status.phase !== "running") clearTimeout(scope.timer);
      if (
        status?.phase === "retryRequired" &&
        status.request?.expectedProjectId === scope.projectId
      ) {
        setRetry(status.request);
        setCaptureError(
          (previous) =>
            previous ??
            "An earlier capture needs reconciliation. Retry its original request to resolve the saved publication.",
        );
        if (!pathsEdited.current)
          setPaths(status.request.selectedPaths.join("\n"));
      } else if (
        status?.phase === "idle" ||
        (status?.request?.expectedProjectId !== scope.projectId &&
          status?.phase === "retryRequired")
      ) {
        setRetry(null);
      }
      return true;
    },
    [current],
  );

  const refresh = useCallback(
    async (scope = scopeRef.current): Promise<void> => {
      if (
        api.transport !== "native" ||
        !scope.projectId ||
        !current(scope) ||
        scope.reading
      )
        return;
      clearTimeout(scope.timer);
      scope.reading = true;
      setLoading(true);
      try {
        const next = await api.getProjectBaseline();
        accept(next, scope);
        if (current(scope)) {
          setReadError(null);
          if (viewRef.current?.captureStatus?.phase === "running") {
            scope.timer = setTimeout(() => void refresh(scope), 500);
          }
        }
      } catch (cause) {
        if (current(scope)) setReadError(message(cause));
      } finally {
        scope.reading = false;
        if (current(scope)) setLoading(false);
      }
    },
    [api, accept, current],
  );

  useEffect(() => {
    const scope: Scope = { projectId, active: true, reading: false };
    scopeRef.current = scope;
    viewRef.current = null;
    setView(null);
    setPaths("");
    pathsEdited.current = false;
    setRetry(null);
    setReadError(null);
    setCaptureError(null);
    setNotice(null);
    setBusy(false);
    busyRef.current = false;
    setLoading(api.transport === "native" && Boolean(projectId));
    void refresh(scope);
    return () => {
      scope.active = false;
      clearTimeout(scope.timer);
    };
  }, [api, projectId, refresh]);

  const capture = async (
    request: CaptureProjectBaselineRequest,
    reconcilePrevious = false,
  ) => {
    const scope = scopeRef.current;
    const pending = viewRef.current?.captureStatus;
    const exactPrevious =
      reconcilePrevious &&
      pending?.phase === "retryRequired" &&
      pending.request === request;
    if (
      busyRef.current ||
      !current(scope) ||
      (request.expectedProjectId !== scope.projectId && !exactPrevious)
    )
      return;
    busyRef.current = true;
    setBusy(true);
    setNotice(null);
    try {
      const next = await api.captureProjectBaseline(request);
      if (!current(scope)) return;
      const updated = accept(next, scope);
      if (next.captureStatus?.phase !== "retryRequired") {
        setCaptureError(null);
        setRetry(null);
      }
      setNotice(
        updated
          ? "Project snapshot saved. Execution remains unavailable."
          : "This capture completed earlier. The newer saved snapshot selection is retained.",
      );
    } catch (cause) {
      if (!current(scope)) return;
      setCaptureError(
        reconcilePrevious
          ? `The previous snapshot was not selected for this project. ${message(cause)}`
          : message(cause),
      );
      if (!reconcilePrevious) setRetry(request);
      // A read can reveal an already committed capture after an uncertain reply.
      // Preserve both the entered text and the exact request for explicit retry.
      await refresh(scope);
    } finally {
      if (current(scope)) {
        busyRef.current = false;
        setBusy(false);
      }
    }
  };

  if (api.transport !== "native")
    return (
      <section className="card project-baseline" aria-label="Project snapshot">
        <h2>
          <Database size={19} /> Project snapshot
        </h2>
        <p>
          Encrypted project snapshots require the native desktop app. Browser
          preview cannot capture repository files.
        </p>
      </section>
    );

  const saved = view?.projectId === projectId ? view : null;
  const selected = saved?.selected;
  const status = saved?.captureStatus;
  const foreignPending =
    status?.phase === "retryRequired" &&
    status.request &&
    status.request.expectedProjectId !== projectId
      ? status.request
      : null;
  const running = status?.phase === "running";
  const disabled = busy || loading || running;
  const pendingCapture = status?.phase === "retryRequired" || running;
  return (
    <section className="card project-baseline" aria-label="Project snapshot">
      <div className="section-header">
        <h2>
          <Database size={19} /> Project snapshot
        </h2>
        {projectId && (
          <button
            type="button"
            className="button secondary"
            disabled={busy || loading}
            onClick={() => void refresh()}
          >
            <RefreshCw size={14} /> Refresh saved snapshot
          </button>
        )}
      </div>
      <p>
        Save an encrypted baseline from committed HEAD plus only the current
        working paths you select below. Select changed or untracked files to
        include their current contents, or deleted tracked paths to include
        their removal. Leave the list empty for committed HEAD only.
      </p>
      <p className="fine-print">
        Fixed capture limits: 32 MiB per file, 256 MiB total, 50,000 files. A
        saved snapshot does not enable execution or establish current repository
        integrity; its archive must be authenticated before use.
      </p>
      {!projectId ? (
        <p>Register a project in Workspace before capturing its baseline.</p>
      ) : (
        <>
          {running && (
            <p className="connection-notice" role="status">
              A snapshot capture is running
              {status.request?.expectedProjectId !== projectId
                ? " for a previous project"
                : ""}
              . Waiting for its result; no additional capture has been started.
            </p>
          )}
          {foreignPending && (
            <div className="account-blocker" role="alert">
              <p>
                A previous project has an unresolved snapshot capture. Reconcile
                that exact request before starting another capture. This keeps
                the current project selected.
              </p>
              <details>
                <summary>Previous capture request</summary>
                <p>
                  Project <code>{foreignPending.expectedProjectId}</code> ·
                  command <code>{foreignPending.commandId}</code>
                </p>
                <PathList
                  paths={foreignPending.selectedPaths}
                  empty="Committed HEAD only"
                />
              </details>
              <button
                type="button"
                className="button secondary"
                disabled={disabled}
                onClick={() => void capture(foreignPending, true)}
              >
                Reconcile previous snapshot
              </button>
            </div>
          )}
          {readError && (
            <p role="alert" className="account-blocker">
              Snapshot selection could not load: {readError}
            </p>
          )}
          {captureError && (
            <div className="error-banner" role="alert">
              <TriangleAlert size={18} />
              <div>
                <strong>Snapshot capture could not complete</strong>
                <p>{captureError}</p>
                {retry && (
                  <>
                    <p>
                      Retry uses the original paths and request identity. Edits
                      below apply to a new capture.
                    </p>
                    <details>
                      <summary>Original capture request</summary>
                      <p>
                        Command <code>{retry.commandId}</code> · selection
                        revision {retry.expectedSelectionRevision}
                      </p>
                      <PathList
                        paths={retry.selectedPaths}
                        empty="Committed HEAD only"
                      />
                    </details>
                    <button
                      type="button"
                      className="button secondary"
                      disabled={disabled}
                      onClick={() => void capture(retry)}
                    >
                      Retry original capture
                    </button>
                  </>
                )}
              </div>
            </div>
          )}
          {notice && (
            <p className="connection-notice" role="status">
              {notice}
            </p>
          )}
          {loading && !saved ? (
            <p role="status">Opening saved snapshot…</p>
          ) : selected ? (
            <div className="project-baseline-saved">
              <h3>Saved snapshot</h3>
              <dl className="production-identities">
                <div>
                  <dt>Files</dt>
                  <dd>{selected.fileCount.toLocaleString()}</dd>
                </div>
                <div>
                  <dt>Raw bytes</dt>
                  <dd>{selected.rawBytes.toLocaleString()}</dd>
                </div>
                <div>
                  <dt>Source HEAD</dt>
                  <dd>
                    {selected.sourceHead ? (
                      <code>{selected.sourceHead}</code>
                    ) : (
                      "No committed HEAD"
                    )}
                  </dd>
                </div>
              </dl>
              <details>
                <summary>Snapshot identity and selected paths</summary>
                <dl className="production-identities">
                  <div>
                    <dt>Selection revision</dt>
                    <dd>{saved?.selectionRevision}</dd>
                  </div>
                  <div>
                    <dt>Capture ID</dt>
                    <dd>
                      <code>{selected.captureId}</code>
                    </dd>
                  </div>
                  <div>
                    <dt>Snapshot digest</dt>
                    <dd>
                      <code>{selected.snapshotId}</code>
                    </dd>
                  </div>
                  <div>
                    <dt>Capture digest</dt>
                    <dd>
                      <code>{selected.captureDigest}</code>
                    </dd>
                  </div>
                </dl>
                <h4>Selected working paths</h4>
                <PathList
                  paths={selected.selectedPaths}
                  empty="None — committed HEAD only"
                />
              </details>
            </div>
          ) : saved ? (
            <p>No project snapshot is selected.</p>
          ) : null}
          <form
            onSubmit={(event) => {
              event.preventDefault();
              if (!saved || !projectId || disabled || pendingCapture) return;
              void capture({
                commandId: crypto.randomUUID(),
                expectedProjectId: projectId,
                expectedSelectionRevision: saved.selectionRevision,
                selectedPaths: pathsFrom(paths),
              });
            }}
          >
            <label>
              Selected working paths
              <textarea
                value={paths}
                maxLength={65536}
                disabled={busy}
                onChange={(event) => {
                  pathsEdited.current = true;
                  setPaths(event.target.value);
                }}
                placeholder={"src/changed.ts\nsrc/new.ts\nsrc/deleted.ts"}
                aria-describedby="project-baseline-path-help"
              />
            </label>
            <p id="project-baseline-path-help" className="fine-print">
              One exact repository-relative file path per line. Blank lines are
              ignored; spaces are preserved. Paths are validated by the native
              app.
            </p>
            <button
              type="submit"
              className="button primary"
              disabled={disabled || !saved || pendingCapture}
            >
              {busy ? "Capturing snapshot…" : "Capture project snapshot"}
            </button>
          </form>
        </>
      )}
    </section>
  );
}

function PathList({ paths, empty }: { paths: string[]; empty: string }) {
  return paths.length ? (
    <ul className="project-baseline-paths">
      {paths.map((path, index) => (
        <li key={`${index}:${path}`}>
          <code>{path}</code>
        </li>
      ))}
    </ul>
  ) : (
    <p>{empty}</p>
  );
}
