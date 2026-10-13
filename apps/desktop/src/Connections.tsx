import { ProviderCurrentRefresh } from "./ProviderCurrentRefresh";
import { GithubPublicationCredential } from "./GithubPublicationCredential";
import { ExternalHistory } from "./ExternalHistory";
import { ExternalCredentialSetup } from "./ExternalCredentialSetup";
import { NativeExperimentControls } from "./NativeExperimentControls";
import { useCallback, useEffect, useRef, useState } from "react";
import {
  ArrowDown,
  Asterisk,
  Code2,
  Link2,
  LockKeyhole,
  RefreshCw,
  ShieldCheck,
  TriangleAlert,
  Unplug,
  UserRound,
} from "lucide-react";
import type {
  ConnectionObservation,
  ConnectionRegistry,
  ConnectionHistoryPage,
  CoordinatorApi,
  Provider,
  ProviderConnection,
  ProviderReadiness,
} from "@codeswitchos/shared";
import { RuntimeInspection } from "./RuntimeInspection";
import { ExperimentWorkspaceHistory } from "./ExperimentWorkspaceHistory";
import { SigningSetup } from "./SigningSetup";
import { QualificationExperiments } from "./QualificationExperiments";

const providerName = (provider: Provider) =>
  provider === "claude" ? "Claude Code" : "Codex";
const authModeLabel = (mode: ConnectionObservation["authMode"]) =>
  mode === "subscription"
    ? "Subscription (reported)"
    : mode === "apiOrCloud"
      ? "API or cloud credentials"
      : "Unknown";
const errorMessage = (error: unknown) =>
  error instanceof Error
    ? error.message
    : typeof error === "string"
      ? error
      : "The connection operation failed. Refresh saved bindings and check the account again.";

/** Account checks are always explicit; mounting this view reads app metadata only. */
export function Connections({
  api,
  readiness,
  error,
  onRefresh,
  browser,
}: {
  api: CoordinatorApi;
  readiness: ProviderReadiness[];
  error: string | null;
  onRefresh: () => void;
  browser: boolean;
}) {
  const [registry, setRegistry] = useState<ConnectionRegistry | null>(null);
  const [history, setHistory] = useState<ConnectionHistoryPage | null>(null);
  const [historyError, setHistoryError] = useState<string | null>(null);
  const [historyLoading, setHistoryLoading] = useState(false);
  const historyRead = api.getConnectionHistory;
  const historySource = useRef({ api, read: historyRead, transport: api.transport });
  const historyRequest = useRef<object | null>(null);
  if (historySource.current.api !== api || historySource.current.read !== historyRead || historySource.current.transport !== api.transport) {
    historySource.current = { api, read: historyRead, transport: api.transport };
    historyRequest.current = null;
  }
  useEffect(() => {
    setHistory(null);
    setHistoryError(null);
    setHistoryLoading(false);
    return () => { historyRequest.current = null; };
  }, [api, historyRead, api.transport]);
  const [registryLoading, setRegistryLoading] = useState(true);
  const [observations, setObservations] = useState<
    Partial<Record<Provider, ConnectionObservation>>
  >({});
  const [pending, setPending] = useState<string | null>(null);
  const pendingRef = useRef(false);
  const [failure, setFailure] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  const acceptRegistry = useCallback((next: ConnectionRegistry) => {
    setRegistry((previous) =>
      previous && previous.revision > next.revision ? previous : next,
    );
  }, []);

  const refreshRegistry = useCallback(async () => {
    setRegistryLoading(true);
    setFailure(null);
    try {
      acceptRegistry(await api.getConnections());
    } catch (cause) {
      setRegistry(null);
      setFailure(errorMessage(cause));
    } finally {
      setRegistryLoading(false);
    }
  }, [api, acceptRegistry]);

  useEffect(() => {
    void refreshRegistry();
  }, [refreshRegistry]);

  const inspectHistory = async (more = false) => {
    if (!historyRead || historyRequest.current) return;
    const request = more && history?.nextRevision != null && history.throughRevision != null
      ? { afterRevision: history.nextRevision, throughRevision: history.throughRevision } : {};
    const retained = { api, read: historyRead, request, transport: api.transport };
    historyRequest.current = retained;
    const current = () => historyRequest.current === retained
      && historySource.current.api === api && historySource.current.read === historyRead
      && api.getConnectionHistory === retained.read && api.transport === retained.transport;
    setHistoryLoading(true);
    setHistoryError(null);
    try {
      const page = await historyRead.call(api, request);
      if (!current()) return;
      if (page.historical !== true || page.entries.length > 8
        || (request.throughRevision != null && page.throughRevision !== request.throughRevision)
        || (request.afterRevision != null && page.entries.some(entry => entry.registry.revision <= request.afterRevision!))) {
        throw new Error("Historical provider records do not match the requested page.");
      }
      // Keep one bounded page; next-page reads never rebuild lifetime history.
      setHistory(page);
    } catch (cause) { if (current()) setHistoryError(errorMessage(cause)); }
    finally {
      if (current()) { historyRequest.current = null; setHistoryLoading(false); }
    }
  };

  const inspect = async (provider: Provider) => {
    if (pendingRef.current) return;
    pendingRef.current = true;
    setPending(`inspect-${provider}`);
    setFailure(null);
    setNotice(null);
    setObservations((previous) => ({ ...previous, [provider]: undefined }));
    try {
      const observation = await api.inspectConnection(provider);
      if (observation.provider !== provider)
        throw new Error(
          "Account observation does not match the selected provider. Check the account again.",
        );
      setObservations((previous) => ({ ...previous, [provider]: observation }));
    } catch (cause) {
      setFailure(errorMessage(cause));
    } finally {
      pendingRef.current = false;
      setPending(null);
    }
  };

  const mutate = async (
    provider: Provider,
    operation: "connect" | "disconnect",
  ) => {
    if (pendingRef.current || !registry) return;
    const observation = observations[provider];
    if (
      operation === "connect" &&
      (!observation || connectionBlocker(observation))
    )
      return;
    pendingRef.current = true;
    setPending(`${operation}-${provider}`);
    setFailure(null);
    setNotice(null);
    try {
      const result =
        operation === "connect"
          ? await api.connectProvider(
              {
                provider,
                expectedFingerprint: observation!.accountFingerprint!,
                expectedRuntimeVersion: observation!.version!,
              },
              registry.revision,
            )
          : await api.disconnectProvider(provider, registry.revision);
      acceptRegistry(result);
      setNotice(
        operation === "connect"
          ? `${providerName(provider)} ${browser ? "sample " : ""}app binding saved. Provider execution remains unavailable.`
          : `${providerName(provider)} app binding disconnected. The official runtime has not been logged out.`,
      );
    } catch (cause) {
      setFailure(errorMessage(cause));
      // Refresh stored metadata only; never automatically inspect a native account.
      try {
        acceptRegistry(await api.getConnections());
      } catch {
        /* Keep the original failure visible. */
      }
    } finally {
      setObservations((previous) => ({ ...previous, [provider]: undefined }));
      pendingRef.current = false;
      setPending(null);
    }
  };

  const disabled = registryLoading || pending !== null;
  return (
    <div className="connections-content">
      <ExternalCredentialSetup api={api} browser={browser} />
      <GithubPublicationCredential api={api} browser={browser} />
      <ExternalHistory api={api} browser={browser} />
      <header className="workspace-section-heading">
        <div>
          <h2>Provider accounts</h2>
          <p>
            {browser
              ? "Try connecting a sample account. This preview stays in memory and does not inspect your Mac."
              : "Choose the Claude Code and Codex accounts your team will use. Check an account, review its identity, then confirm the connection."}
          </p>
        </div>
        <div className="workspace-section-actions">
          <button
            className="button secondary"
            disabled={disabled}
            onClick={() => {
              onRefresh();
              void refreshRegistry();
            }}
          >
            <RefreshCw size={14} />
            Refresh saved bindings
          </button>
          <a className="button secondary" href="#runtime-diagnostics"><ArrowDown size={14} aria-hidden />Runtime diagnostics</a>
        </div>
      </header>
      {!browser && <ProviderCurrentRefresh api={api} onReady={refreshRegistry} />}
      {(failure || error) && (
        <div className="error-banner" role="alert">
          <TriangleAlert size={18} />
          <div>
            <strong>Connection action could not complete</strong>
            <p>{failure ?? error}</p>
            <p>
              Check the account again before confirming a new binding. Native
              failures never use sample accounts.
            </p>
          </div>
        </div>
      )}
      {notice && (
        <p className="connection-notice" role="status">
          <ShieldCheck size={16} />
          {notice}
        </p>
      )}
      {api.getConnectionHistory && !browser && (
        <section className="card" aria-label="Historical provider bindings">
          <h2>Historical provider bindings</h2>
          <p>Read-only original records remain available during recovery. They do not establish the current account, connection status or permission to run.</p>
          <button className="button secondary" disabled={historyLoading} onClick={() => void inspectHistory()}>Read preserved binding history</button>
          {historyError && <p role="alert">{historyError}</p>}
          {history && <>
            <ul>{history.entries.map(entry => <li key={entry.original}>
              <strong>Historical revision {entry.registry.revision}</strong> · Original {entry.original}
              <ul>{entry.registry.connections.map(connection => <li key={connection.id}>
                {providerName(connection.provider)} · Recorded {connection.status} · Account {connection.accountLabel ?? connection.accountFingerprint}
              </li>)}</ul>
              {entry.registry.connections.length === 0 && <p>No bindings in this original record.</p>}
            </li>)}</ul>
            {history.omissions.map((omission, i) => <p className="fine-print" key={i}>{omission}</p>)}
            {history.nextRevision != null && <button className="button secondary" disabled={historyLoading} onClick={() => void inspectHistory(true)}>Read next history page</button>}
          </>}
        </section>
      )}
      <div className="connection-grid">
        {(["claude", "codex"] as const).map((provider) => {
          const status = readiness.find((item) => item.provider === provider);
          const connection = registry?.connections.find(
            (item) => item.provider === provider,
          );
          const observation = observations[provider];
          const active = connection?.status === "connected";
          return (
            <article
              className="card connection-card"
              key={provider}
              aria-label={`${providerName(provider)} connection`}
            >
              <div className="connection-title">
                <span className={`provider-avatar ${provider}`}>
                  {provider === "claude" ? (
                    <Asterisk size={24} />
                  ) : (
                    <Code2 size={24} />
                  )}
                </span>
                <div>
                  <h2>{providerName(provider)}</h2>
                  <p>
                    {browser
                      ? "Sample account preview"
                      : "Official local runtime"}
                  </p>
                </div>
                <span className="badge">Execution unavailable</span>
              </div>
              <dl className="readiness-list connection-account-status">
                <div>
                  <dt>Installation</dt>
                  <dd>
                    {!status
                      ? "Checking…"
                      : browser
                        ? "Not inspected in browser"
                        : status.installed
                          ? (status.version ?? "Detected")
                          : "Not found"}
                  </dd>
                </div>
                <div>
                  <dt>App binding</dt>
                  <dd>
                    {registryLoading && !registry
                      ? "Loading…"
                      : !registry
                        ? "Unavailable"
                        : (connection?.status ?? "Not connected")}
                  </dd>
                </div>
                <div>
                  <dt>Authentication</dt>
                  <dd>{observation?.authentication ?? "unchecked"}</dd>
                </div>
                <div>
                  <dt>Model calls from account checks</dt>
                  <dd>0</dd>
                </div>
              </dl>
              {connection && (
                <SavedBinding connection={connection} browser={browser} />
              )}
              {!connection && (
                <p className="connection-detail">
                  {status?.detail ??
                    "Runtime discovery does not check the current account. Use the account check below to inspect it explicitly."}
                </p>
              )}
              <div className="connection-actions">
                <button
                  className="button secondary"
                  disabled={disabled || !registry}
                  onClick={() => void inspect(provider)}
                >
                  <UserRound size={14} />
                  {pending === `inspect-${provider}`
                    ? "Checking account…"
                    : browser
                      ? "Check sample account"
                      : "Check native account"}
                </button>
                {active && (
                  <button
                    className="button danger-subtle"
                    disabled={disabled}
                    onClick={() => void mutate(provider, "disconnect")}
                  >
                    <Unplug size={14} />
                    Disconnect app binding
                  </button>
                )}
              </div>
              {active && (
                <p className="fine-print">
                  Disconnect removes this app’s binding only. It does not log
                  out the official runtime or delete provider history.
                </p>
              )}
              {observation && (
                <AccountPreview
                  observation={observation}
                  existing={connection}
                  browser={browser}
                  disabled={disabled}
                  onConfirm={() => void mutate(provider, "connect")}
                />
              )}
              {provider === "codex" && <RuntimeInspection api={api} browser={browser} />}
            </article>
          );
        })}
      </div>
      <section className="card connection-policy">
        <LockKeyhole size={20} />
        <div>
          <h2>Connection metadata does not authorize execution</h2>
          <p>
            Account checks run only when requested. Saving a binding does not
            start an agent, import conversations, or change the official runtime's
            login. Reported subscription status does not verify billing source.
          </p>
          <p>
            To use another account, change it in the official runtime, check the
            native account here, then explicitly confirm its replacement
            preview.
          </p>
        </div>
      </section>
      {registry && (
        <p className="registry-revision">
          {browser ? "Sample" : "Local"} connection registry · revision{" "}
          {registry.revision}
        </p>
      )}
      <section id="runtime-diagnostics" className="advanced-tools-section" aria-labelledby="runtime-diagnostics-heading" tabIndex={-1}>
        <header className="workspace-section-heading">
          <div><h2 id="runtime-diagnostics-heading">Runtime diagnostics</h2>
            <p>Inspect signing, execution readiness, and recorded experiments. These controls are separate from your account connections.</p></div>
        </header>
        <SigningSetup api={api} browser={browser} />
        <NativeExperimentControls api={api} browser={browser} />
        <QualificationExperiments api={api} browser={browser} />
        <ExperimentWorkspaceHistory api={api} browser={browser} />
      </section>
    </div>
  );
}

function connectionBlocker(observation: ConnectionObservation): string | null {
  if (!observation.installed || !observation.version)
    return "A detected, versioned official runtime is required before an app binding can be saved.";
  if (observation.authentication !== "authenticated")
    return "The runtime has not reported an authenticated account. Sign in using the official runtime, then check again.";
  if (observation.authMode === "apiOrCloud")
    return "API or cloud credentials cannot be connected as a subscription account. Switch authentication in the official runtime and check again.";
  if (observation.authMode !== "subscription")
    return "The runtime has not identified subscription authentication. Account binding is unavailable until its mode is known.";
  if (!observation.accountFingerprint)
    return "The runtime has not provided a stable account identity. This app cannot bind an unidentified account.";
  return null;
}

function SavedBinding({
  connection,
  browser,
}: {
  connection: ProviderConnection;
  browser: boolean;
}) {
  return (
    <div className="saved-binding">
      <div className="saved-binding-heading">
        <Link2 size={14} />
        <strong>
          {connection.status === "connected"
            ? "Saved app binding"
            : "Previous app binding"}
        </strong>
        <code>g{connection.generation}</code>
      </div>
      <p>{connection.accountLabel ?? "Account label unavailable"}</p>
      <dl className="account-facts saved-account-metadata">
        <div>
          <dt>Runtime version</dt>
          <dd>{connection.version}</dd>
        </div>
        <div>
          <dt>Last observed</dt>
          <dd>
            <time dateTime={connection.lastObservedAt}>
              {formatTime(connection.lastObservedAt)}
            </time>
          </dd>
        </div>
        <div className="account-fingerprint">
          <dt>Account identity</dt>
          <dd><code>{connection.accountFingerprint}</code></dd>
        </div>
      </dl>
      <p className="fine-print">
        {browser
          ? "Fixture binding. No actual account is represented."
          : "Saved metadata; the current native account may have changed. Check it again before replacing the binding."}
      </p>
    </div>
  );
}

function AccountPreview({
  observation,
  existing,
  browser,
  disabled,
  onConfirm,
}: {
  observation: ConnectionObservation;
  existing?: ProviderConnection;
  browser: boolean;
  disabled: boolean;
  onConfirm: () => void;
}) {
  const blocker = connectionBlocker(observation);
  const replacement =
    existing?.status === "connected" &&
    existing.accountFingerprint !== observation.accountFingerprint;
  const sameBinding =
    existing?.status === "connected" &&
    existing.accountFingerprint === observation.accountFingerprint &&
    existing.version === observation.version;
  return (
    <section
      className="account-preview"
      aria-label={`${providerName(observation.provider)} account preview`}
    >
      <div className="section-header">
        <h3>{browser ? "Sample account preview" : "Native account preview"}</h3>
        <span className="badge amber">
          {replacement
            ? "Replacement requires confirmation"
            : "Read-only observation"}
        </span>
      </div>
      <p className="preview-account-label">
        {observation.accountLabel ?? "Account label unavailable"}
      </p>
      <dl className="account-facts">
        <div>
          <dt>Authentication</dt>
          <dd>{observation.authentication}</dd>
        </div>
        <div>
          <dt>Reported mode</dt>
          <dd>{authModeLabel(observation.authMode)}</dd>
        </div>
        <div>
          <dt>Account identity</dt>
          <dd>
            <code>{observation.accountFingerprint ?? "Unknown"}</code>
          </dd>
        </div>
        <div>
          <dt>Runtime version</dt>
          <dd>{observation.version ?? "Unknown"}</dd>
        </div>
        <div>
          <dt>Observed</dt>
          <dd>
            <time dateTime={observation.observedAt}>
              {formatTime(observation.observedAt)}
            </time>
          </dd>
        </div>
        <div>
          <dt>Billing source</dt>
          <dd>Unknown</dd>
        </div>
        <div>
          <dt>Credential precedence</dt>
          <dd>
            {observation.credentialPrecedenceVerified
              ? "Verified"
              : "Unverified"}
          </dd>
        </div>
      </dl>
      <p className="fine-print">{observation.detail}</p>
      {blocker ? (
        <p className="account-blocker">
          <LockKeyhole size={14} />
          {blocker}
        </p>
      ) : (
        <>
          {replacement && (
            <p className="replacement-note">
              Replace the saved binding for{" "}
              <strong>
                {existing?.accountLabel ?? existing?.accountFingerprint}
              </strong>{" "}
              with the exact account above. Earlier execution provenance is
              retained.
            </p>
          )}
          <button
            className="button primary full-width"
            disabled={disabled}
            onClick={onConfirm}
          >
            <Link2 size={14} />
            {replacement
              ? "Replace current account"
              : sameBinding
                ? "Confirm current account"
                : existing?.status === "connected"
                  ? "Update runtime binding"
                  : "Connect this account"}
          </button>
          <p className="fine-print">
            {browser
              ? "Confirms the exact fixture identity and version in memory."
              : "The core rechecks the exact account identity and runtime version before saving."}{" "}
            Provider execution stays unavailable.
          </p>
        </>
      )}
    </section>
  );
}

function formatTime(value: string) {
  const date = new Date(value);
  return Number.isNaN(date.getTime())
    ? value
    : date.toLocaleString(undefined, {
        dateStyle: "medium",
        timeStyle: "short",
      });
}
