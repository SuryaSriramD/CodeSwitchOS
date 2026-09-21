import { WorkspaceTools } from "./WorkspaceTools";
import { OfflineBackup } from "./OfflineBackup";
import { offlineOwner, offlineMutationBusy, offlineVersion, subscribeOffline } from "./offline-backup-owner";
import { ImportedHistoryContext } from "./ImportedHistoryContext";
import { NativeTeamWorkspace, type TeamContextTarget } from "./NativeTeamWorkspace";
import { IntegrationCandidates } from "./IntegrationCandidates";
import { SkillsHub } from "./SkillsHub";
import { WorkspaceRecovery } from "./WorkspaceRecovery";
import { ProjectDiff } from "./ProjectDiff";
import { Projects } from "./Projects";
import { ConversationWorkspace } from "./ConversationWorkspace";
import { ConversationSidebar } from "./ConversationSidebar";
import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
  type FormEvent,
  type ReactNode,
} from "react";
import {
  Activity,
  ArrowDown,
  ArrowRight,
  Asterisk,
  BookOpen,
  Box,
  Braces,
  Check,
  CheckCheck,
  ChevronRight,
  Circle,
  Code2,
  Command,
  Database,
  FileCheck2,
  Folder,
  GitBranch,
  Layers,
  LockKeyhole,
  MessageSquare,
  Network,
  Play,
  Plus,
  RefreshCw,
  Search,
  ShieldCheck,
  Square,
  Terminal,
  TriangleAlert,
  Users,
  X,
} from "lucide-react";
import type {
  Agent,
  AppSnapshot,
  CoordinatorApi,
  EvidenceEvent,
  EvidenceKind,
  PeerUpdateDelivery,
  Provider,
  ProviderReadiness,
  StartupStatus,
  TeamSession,
} from "@codeswitchos/shared";

import { Connections } from "./Connections";
import { SigningSetup } from "./SigningSetup";
import { ContextPreview } from "./ContextPreview";
import { ProductionPlan } from "./ProductionPlan";
import { ProjectChecks } from "./ProjectChecks";
import { Recovery } from "./Recovery";
import { ToolApprovals } from "./ToolApprovals";
import { ManagedWorkspaces } from "./ManagedWorkspaces";
import { WorkerTurns } from "./WorkerTurns";
import { WorkerLaunches } from "./WorkerLaunches";

type View = "skills"
  | "conversation"
  | "tools"
  | "project-diff"
  | "projects"
  | "workspace"
  | "plan"
  | "evidence"
  | "context"
  | "connections"
  | "recovery"
  | "approvals"
  | "worker-turns"
  | "managed-workspaces"
  | "capabilities";
const providerName = (provider: Provider) =>
  provider === "claude" ? "Claude Code" : "Codex";
const asMessage = (error: unknown) =>
  error instanceof Error
    ? error.message
    : typeof error === "string"
      ? error
      : "The operation could not be completed. Refresh the workspace to inspect current state.";

function ProviderIcon({ provider }: { provider: Provider }) {
  return provider === "claude" ? (
    <Asterisk aria-hidden size={17} />
  ) : (
    <Code2 aria-hidden size={17} />
  );
}

function Badge({
  children,
  tone = "neutral",
}: {
  children: ReactNode;
  tone?: string;
}) {
  return <span className={`badge ${tone}`}>{children}</span>;
}

export function App({ api, initialView = "conversation" }: { api: CoordinatorApi; initialView?: View }) {
  const activeApi = useRef(api);
  activeApi.current = api;
  const offline = useMemo(() => offlineOwner(api), [api]);
  useSyncExternalStore(subscribeOffline, offlineVersion, offlineVersion);
  const startupHeading = useRef<HTMLHeadingElement>(null);
  const [contextTarget, setContextTarget] = useState<TeamContextTarget | null>(null);
  const [snapshot, setSnapshot] = useState<AppSnapshot | null>(null);
  const [readiness, setReadiness] = useState<ProviderReadiness[]>([]);
  const [readinessError, setReadinessError] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [startup, setStartup] = useState<StartupStatus | null>(null);
  const [startupPoll, setStartupPoll] = useState(0);
  const [busy, setBusy] = useState(false);
  const busyRef = useRef(false);
  const [view, setView] = useState<View>(initialView);
  const mainContent = useRef<HTMLElement>(null);
  useEffect(() => {
    const main = mainContent.current;
    if (!main) return;
    main.scrollTop = 0;
    // Preserve deliberate focus set by the destination screen.
    if (!main.contains(document.activeElement) || document.activeElement?.closest('[hidden], [aria-hidden="true"]')) {
      main.focus({ preventScroll: true });
    }
  }, [view]);
  const [toolsOpen, setToolsOpen] = useState(initialView !== "conversation");
  const [conversationMounted, setConversationMounted] = useState(initialView === "conversation");
  useEffect(() => { if (view === "conversation") setConversationMounted(true); }, [view]);
  const [conversationVersion, setConversationVersion] = useState(0);
  const [planDraft, setPlanDraft] = useState<{ id: string; projectId: string; objective: string; supervisor: Provider } | null>(null);
  useEffect(() => { if (view !== "plan") setPlanDraft(null); }, [view]);
  const [query, setQuery] = useState("");
  const searchScope = useMemo(() => ({
    api, projectId: snapshot?.project?.id ?? null, revision: snapshot?.revision ?? 0, query,
  }), [api, snapshot?.project?.id, snapshot?.revision, query]);
  const currentSearchScope = useRef(searchScope);
  currentSearchScope.current = searchScope;
  const [searchResults, setSearchResults] = useState<{
    scope: typeof searchScope; events: EvidenceEvent[]; pending: boolean; error: string | null;
  } | null>(null);
  const [filter, setFilter] = useState<EvidenceKind | "all">("all");
  const searchSequence = useRef(0);

  const acceptSnapshot = useCallback((next: AppSnapshot) => {
    setSnapshot((previous) =>
      previous && previous.revision > next.revision ? previous : next,
    );
  }, []);

  const refresh = useCallback(async () => {
    if (api.transport === "native" && offline.startup?.phase !== "ready") return;
    setError(null);
    try {
      acceptSnapshot(await api.getSnapshot());
    } catch (failure) {
      setError(asMessage(failure));
    } finally {
      setLoading(false);
    }
  }, [api, offline, acceptSnapshot]);

  const refreshReadiness = useCallback(async () => {
    if (api.transport === "native" && offline.startup?.phase !== "ready") return;
    setReadinessError(null);
    try {
      setReadiness(await api.providerReadiness());
    } catch (failure) {
      setReadinessError(asMessage(failure));
    }
  }, [api, offline]);

  useEffect(() => {
    let active = true;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const poll = async () => {
      try {
        const status = await offline.readStartup();
        if (!active) return;
        if (!status) {
          if (offline.error) { setError(offline.error); setLoading(false); }
          else timer = setTimeout(() => void poll(), 500);
          return;
        }
        setStartup(status);
        if (status.phase === "choice" || status.phase === "maintenance") { setLoading(false); setError(null); return; }
        if (status.phase === "starting") {
          // Schedule only after the response; slow IPC cannot build a queue.
          timer = setTimeout(() => void poll(), 500);
          return;
        }
        if (status.phase === "failed") {
          setError(
            status.error ?? "Encrypted storage could not open. Retry startup.",
          );
          setLoading(false);
          return;
        }
        if (status.phase !== "ready") return;
        const next = await api.getSnapshot();
        if (!active) return;
        acceptSnapshot(next);
        setLoading(false);
      } catch (failure) {
        if (active) {
          setError(asMessage(failure));
          setLoading(false);
        }
      }
    };
    void poll();
    return () => {
      active = false;
      clearTimeout(timer);
    };
  }, [api, offline, acceptSnapshot, startupPoll]);

  useEffect(() => {
    if (api.transport === "browser-preview" || startup?.phase === "ready") void refreshReadiness();
  }, [api.transport, startup?.phase, refreshReadiness]);

  const startupAction = async (kind: "open" | "enter") => {
    if (busyRef.current || offlineMutationBusy()) return;
    busyRef.current = true;
    setBusy(true);
    setError(null);
    try {
      const accepted = await offline.startupAction(kind);
      if (activeApi.current !== api) return;
      if (offline.startup) setStartup(offline.startup);
      if (!accepted) { setError(offline.error); setLoading(false); }
      else if (offline.startup?.phase === "failed") {
        setError(offline.startup.error ?? "Encrypted storage could not open. Retry startup.");
        setLoading(false);
      } else {
        setLoading(offline.startup?.phase === "starting");
        setStartupPoll(previous => previous + 1);
      }
    } finally { busyRef.current = false; if (activeApi.current === api) setBusy(false); }
  };
  const retryStartup = () => startupAction("open");


  useEffect(() => {
    const sequence = ++searchSequence.current;
    if (!searchScope.query.trim() || !searchScope.projectId) {
      setSearchResults(null);
      return;
    }
    const current = () => sequence === searchSequence.current && currentSearchScope.current === searchScope;
    setSearchResults({ scope: searchScope, events: [], pending: true, error: null });
    const timer = window.setTimeout(() => {
      void api
        .getProjectEvidence({
          expectedProjectId: searchScope.projectId!, expectedProjectRevision: searchScope.revision, query: searchScope.query,
        })
        .then((result) => {
          if (!current()) return;
          if (result.projectId !== searchScope.projectId || result.projectRevision !== searchScope.revision
            || !Array.isArray(result.events) || result.events.length > 100) throw new Error("Mismatched evidence scope");
          setSearchResults({ scope: searchScope, events: result.events, pending: false, error: null });
        })
        .catch(() => {
          if (current()) setSearchResults({ scope: searchScope, events: [], pending: false,
            error: "Evidence could not be verified for this project and revision. Refresh the workspace and try again." });
        });
    }, 180);
    return () => {
      window.clearTimeout(timer);
      searchSequence.current += 1;
    };
  }, [searchScope, api]);

  const perform = async (operation: () => Promise<AppSnapshot>) => {
    if (busyRef.current) return;
    busyRef.current = true;
    setBusy(true);
    setError(null);
    try {
      acceptSnapshot(await operation());
    } catch (failure) {
      setError(asMessage(failure));
    } finally {
      setBusy(false);
      busyRef.current = false;
    }
  };

  const currentSearch = searchResults?.scope === searchScope ? searchResults : null;
  const searching = Boolean(query.trim() && searchScope.projectId && (!currentSearch || currentSearch.pending));
  const searchError = currentSearch?.error ?? null;
  const events = (query.trim() ? currentSearch?.events ?? [] : snapshot?.events ?? []).filter(
    (event) => filter === "all" || event.kind === filter,
  );
  const team = snapshot?.team;
  const titles: Record<View, string> = {
    conversation: "Conversation",
    tools: "Workspace tools",
    projects: "Projects",
    skills: "Skills Hub",
    "project-diff": "Changes",
    workspace: "Team workspace",
    plan: "Plan review",
    evidence: "Project evidence",
    context: "Shared context",
    connections: "Provider connections",
    recovery: "Saved work recovery",
    approvals: "Tool requests",
    "worker-turns": "Worker turns",
    "managed-workspaces": "Managed workspaces",
    capabilities: "Capability readiness",
  };

  return (
    <div className={`app-shell conversation-shell workspace-ui ${view === "conversation" ? "chat-active" : ""}`} data-view={view}>
      <a className="skip-link" href="#main-content">
        Skip to workspace
      </a>
      <aside className="sidebar" aria-label="Main navigation">
        <div className="brand">
          <span className="brand-mark">
            <Braces size={22} strokeWidth={2.3} />
          </span>
          <span>
            CodeSwitch<span className="brand-os">OS</span>
          </span>
        </div>
        <div className="sidebar-section-label">
          PROJECT
        </div>
        <button
          className="project-switcher"
          title={
            snapshot?.project?.rootPath ?? "Create a local simulation project"
          }
          onClick={() => setView("projects")}
        >
          <span className="project-glyph">
            <Folder size={18} />
          </span>
          <span>
            <strong>{snapshot?.project?.name ?? "Your first project"}</strong>
            <small>
              {snapshot?.project ? "Local project" : "Choose a project"}
            </small>
          </span>
          <ChevronRight size={15} className="muted-icon" />
        </button>
        <nav className="nav-list">
          {(
            [
              ["conversation", MessageSquare, "Conversation"],
              ["workspace", Layers, "Workspace"],
              ["projects", Folder, "Projects"],
              ["plan", FileCheck2, "Plan review"],
              ["evidence", Activity, "Evidence"],
              ["context", Braces, "Context"],
              ["connections", Network, "Connections"],
              ["recovery", RefreshCw, "Recovery"],
              ["approvals", LockKeyhole, "Tool requests"],
              ["worker-turns", FileCheck2, "Worker turns"],
              ["managed-workspaces", Database, "Managed workspaces"],
              ["project-diff", GitBranch, "Changes"],
              ["capabilities", ShieldCheck, "Capabilities"],
            ] as const
          ).map(([key, Icon, label]) => (
            <button
              key={key}
              hidden={!toolsOpen && !["conversation", "projects", "project-diff", "context"].includes(key)}
              aria-label={label}
              aria-current={view === key ? "page" : undefined}
              className={`nav-item nav-${key} ${view === key ? "active" : ""}`}
              onClick={() => { if (key === "context") setContextTarget(null); setView(key); }}
            >
              <Icon size={17} />
              <span>{key === "project-diff" ? "Changes" : label}</span>
              {key === "evidence" && !!snapshot?.events.length && (
                <span className="nav-count">{snapshot.events.length}</span>
              )}
            </button>
          ))}
          <button className={`nav-item workspace-tools-toggle ${!["conversation", "projects", "project-diff", "context", "skills", "connections"].includes(view) ? "active" : ""}`}
            aria-current={view === "tools" ? "page" : undefined}
            onClick={() => { setToolsOpen(false); setView("tools"); }}>
            <Layers size={17} /><span>Workspace tools</span>
          </button>
        </nav>
        {snapshot && api.transport === "native" && <ConversationSidebar
          api={api} projectId={snapshot.project?.id ?? null} projectRevision={snapshot.revision}
          onSelected={changed => { if (changed) setConversationVersion(value => value + 1); setView("conversation"); }}
          onManage={() => setView("plan")} />}
        <div className="sidebar-section-label agents-label legacy-demo-team">
          DEMO TEAM <Users size={12} />
        </div>
        {team ? (
          <div className="sidebar-team legacy-demo-team">
            {[team.supervisor, ...team.workers].map((agent) => (
              <div key={agent.id} className={`sidebar-agent ${agent.role}`}>
                <span className={`status-dot ${agent.status}`} />
                <span>{agent.name}</span>
                <span className="agent-provider-initial">
                  {agent.provider === "claude" ? "Cl" : "Cx"}
                </span>
              </div>
            ))}
          </div>
        ) : (
          <p className="sidebar-empty legacy-demo-team">
            Your supervisor and workers
            <br />
            will appear here.
          </p>
        )}
        <div className="sidebar-bottom">
          {!toolsOpen && <button className={`nav-item ${view === "connections" ? "active" : ""}`} aria-label="Connections" aria-current={view === "connections" ? "page" : undefined} onClick={() => setView("connections")}><Network size={16} /><span>Connections</span></button>}
          <button className={`nav-item ${view === "skills" ? "active" : ""}`} aria-label="Skills Hub" aria-current={view === "skills" ? "page" : undefined} onClick={() => setView("skills")}><BookOpen size={16} /><span>Skills Hub</span></button>
          <div className="storage-note">
            <span className="status-dot working" />
            <span>
              {!snapshot
                ? "Waiting for local state"
                : snapshot.storage === "encrypted"
                  ? "Encrypted local state"
                  : "Preview · memory only"}
            </span>
          </div>
          <div className="version-row">
            <span>Development build</span>
            <span>v0.1</span>
          </div>
        </div>
      </aside>

      <div className="workspace-shell">
        <header className="topbar">
          <div className="breadcrumb">
            <Folder size={14} />
            <span>{snapshot?.project?.name ?? "Workspace"}</span>
            <ChevronRight size={13} />
            <strong>{titles[view]}</strong>
          </div>
          <div className="topbar-right">
            <button className="icon-button" aria-label="Refresh workspace" title="Refresh workspace"
              disabled={busy || loading} onClick={() => { void refresh(); }}>
              <RefreshCw size={16} />
            </button>
            <span className="local-label">
              <LockKeyhole size={12} />
              Local-first
            </span>
            <Badge tone="neutral">{api.transport === "native" ? "Local workspace" : "Preview"}</Badge>
          </div>
        </header>
        <main ref={mainContent} id="main-content" className="main-content" tabIndex={-1}>
          {!["conversation", "projects", "project-diff"].includes(view) && <div className="page-heading">
            <div>
              <div className="eyebrow">{["projects", "connections", "skills"].includes(view) ? "YOUR WORKSPACE" : "PROJECT WORKSPACE"}</div>
              <h1>{titles[view]}</h1>
              <p>{({
                tools: "Everything you need to inspect, configure and manage your work.",
                projects: "Your code, conversations and project history, together.",
                "project-diff": "Explore changed files and review the work in your project.",
                context: "See the project knowledge available to each agent.",
                connections: "Manage Claude Code and Codex for your coding sessions.",
                skills: "Reusable instructions and tools for the way you work.",
                plan: "Review saved plans, assignments and the checks they need.",
                workspace: "Follow saved assignments and observed agent activity.",
                evidence: "Find decisions, recorded actions and check results.",
                recovery: "Inspect saved progress and resolve interrupted work.",
                approvals: "Review permission requests and answer agent questions.",
                "worker-turns": "Inspect prepared input, activity and execution controls.",
                "managed-workspaces": "Manage the working directories used by agent tasks.",
                capabilities: "Understand what is available in this build.",
              } as Partial<Record<View, string>>)[view]}</p>
            </div>
            {view !== "tools" && <button className="button secondary page-tools-link" onClick={() => { setToolsOpen(false); setView("tools"); }}><Layers size={14} />All tools</button>}
          </div>}
          {api.transport === "browser-preview" && view !== "conversation" && <div className="simulation-notice">
            <Box size={15} /><p><strong>Browser preview</strong><span>Sample data stays in memory. No provider inference or repository changes. Native tools require the desktop app.</span></p>
          </div>}

          {(error || searchError) && (
            <div className="error-banner" role="alert">
              <TriangleAlert size={18} />
              <div>
                <strong>Action could not complete</strong>
                <p>{error ?? searchError}</p>
                {!snapshot && (
                  <p>
                    The application has not switched to unencrypted or browser
                    storage.
                  </p>
                )}
              </div>
              <button
                className="icon-button"
                aria-label="Dismiss error"
                onClick={() => {
                  setError(null);
                  setSearchResults(previous => previous ? { ...previous, error: null } : previous);
                }}
              >
                <X size={16} />
              </button>
            </div>
          )}

          {api.transport === "native" && (loading || !snapshot) && (
            <SigningSetup api={api} browser={false} />
          )}
          {api.transport === "native" && !snapshot && startup?.phase !== "choice" && startup?.phase !== "maintenance" && (
            <button className="button" onClick={() => setStartupPoll(previous => previous + 1)}>Refresh startup status</button>
          )}

          {api.transport === "native" && startup?.phase === "choice" ? (
            <section className="empty-panel" aria-labelledby="startup-choice-heading">
              <h2 id="startup-choice-heading" ref={startupHeading} tabIndex={-1}>Choose how to open CodeSwitchOS</h2>
              <p>Open the local workspace, or keep it closed for offline database and blob backup or recovery.</p>
              {offline.departedUnknown && <div role="status"><p>The previous offline result remains unknown. Inspect its original destination or attempt before any new write. Leaving did not retry or undo it.</p><details><summary>Original unresolved request</summary><code>{offline.departedUnknown.request.requestId}</code>{offline.departedUnknown.destinationName && <p>Original destination: {offline.departedUnknown.destinationName}</p>}</details></div>}
              <button className="button primary" disabled={busy || offlineMutationBusy()} onClick={() => void startupAction("open")}>Open workspace</button>
              <button className="button" disabled={busy || offlineMutationBusy() || !offline.available} onClick={() => void startupAction("enter")}>Offline backup / recovery</button>
              {!offline.available && <p>Offline backup is unavailable in this native adapter.</p>}
              {offlineMutationBusy() && <p role="status">The original startup request is still awaiting a reply. Refresh status to inspect it.</p>}
              <button className="button" onClick={() => setStartupPoll(previous => previous + 1)}>Refresh startup status</button>
            </section>
          ) : api.transport === "native" && startup?.phase === "maintenance" ? (
            <OfflineBackup key={startup.maintenanceId} api={api} onStartup={(next, restoreFocus) => {
              if (activeApi.current !== api) return;
              setStartup(next); setLoading(false); setError(null);
              if (next.phase === "choice" && restoreFocus) {
                const previous = document.activeElement;
                requestAnimationFrame(() => { if (document.activeElement === previous || document.activeElement === document.body) startupHeading.current?.focus(); });
              }
            }} />
          ) : loading ? (
            <div className="loading-state" role="status">
              <RefreshCw className="spin" size={22} />
              <p>{api.transport === "native" && !startup ? "Checking startup status…" : "Opening your local workspace…"}</p>
              {api.transport === "native" && startup?.phase === "starting" && (
                <>
                  <p>
                    Complete any macOS Keychain prompt to unlock encrypted
                    storage. You can keep this window open or close the app
                    while waiting.
                  </p>
                  <p>Provider execution remains unavailable.</p>
                  {startup && <small>Startup attempt {startup.attempt}</small>}
                </>
              )}
            </div>
          ) : !snapshot ? (
            <div className="empty-panel">
              <Database size={30} />
              <h2>Workspace is unavailable</h2>
              <p>
                Resolve the startup error, then retry. No fallback state has
                been created.
              </p>
              <button
                className="button primary"
                disabled={busy || offlineMutationBusy()}
                onClick={() => void retryStartup()}
              >
                Retry startup
              </button>
            </div>
          ) : (
            <>
              {view === "tools" && <WorkspaceTools onNavigate={destination => { if (destination === "context") setContextTarget(null); setView(destination); }} />}
              {view === "skills" && <SkillsHub api={api} projectId={snapshot.project?.id ?? null} projectRevision={snapshot.revision} projectName={snapshot.project?.name ?? "No project selected"} />}
              {view === "projects" && <div className="project-catalog"><Projects
                api={api} snapshot={snapshot} onSnapshot={acceptSnapshot} onOpened={() => setView("conversation")}
              /></div>}
              {view === "plan" && (<>
                <nav className="section-nav" aria-label="Plan review sections"><a href="#saved-plan">Saved plan</a><a href="#project-checks">Project checks</a></nav>
                <div id="saved-plan"><ProductionPlan
                  key={`${snapshot.project?.id ?? "no-project"}:${planDraft?.projectId === snapshot.project?.id ? planDraft?.id : "saved"}`}
                  api={api}
                  projectId={snapshot.project?.id ?? null}
                  projectRevision={snapshot.revision}
                  initialDraft={planDraft && planDraft.projectId === snapshot.project?.id ? planDraft : undefined}
                  onOpenWorkspace={() => setView("conversation")}
                /></div>
                <div id="project-checks" className="plan-checks-section"><ProjectChecks api={api} projectId={snapshot.project?.id ?? null} projectRevision={snapshot.revision} projectName={snapshot.project?.name ?? "No project selected"} /></div>
              </>)}
              {view === "context" && (api.transport === "native" ? <>
                <NativeTeamWorkspace api={api} projectId={snapshot.project?.id ?? null} projectRevision={snapshot.revision}
                  mode="context" target={contextTarget} onNavigate={setView}
                  onOpenContext={target => { setContextTarget(target); setView("context"); }} />
                <ImportedHistoryContext api={api} snapshot={snapshot} />
              </> : <ContextPreview api={api} snapshot={snapshot} />
              )}
              {view === "recovery" && <><Recovery api={api} /><WorkspaceRecovery api={api} projectId={snapshot.project?.id ?? null} projectRevision={snapshot.revision} /></>}
              {view === "approvals" && <ToolApprovals api={api} />}
              {view === "worker-turns" && <><WorkerLaunches api={api} projectId={snapshot.project?.id ?? null} /><WorkerTurns api={api} /></>}
              {view === "project-diff" && <>
                <ProjectDiff api={api} projectId={snapshot.project?.id ?? null} projectRevision={snapshot.revision} />
                <IntegrationCandidates api={api} projectId={snapshot.project?.id ?? null} projectRevision={snapshot.revision} />
              </>}
              {view === "managed-workspaces" && <ManagedWorkspaces api={api} projectId={snapshot.project?.id ?? null} />}
              {(view === "conversation" || conversationMounted) && snapshot.project && <div className="conversation-route" hidden={view !== "conversation"}><ConversationWorkspace
                key={`${snapshot.project.id}:${conversationVersion}`}
                api={api} snapshot={snapshot} busy={busy} active={view === "conversation"} onAction={perform} onNavigate={setView}
                onDraftPlan={draft => {
                  setPlanDraft({ ...draft, id: crypto.randomUUID(), projectId: snapshot.project!.id });
                  setView("plan");
                }}
                onOpenContext={target => { setContextTarget(target); setView("context"); }}
              /></div>}
              {(view === "workspace" || (view === "conversation" && !snapshot.project)) && (
                <>
                  {!snapshot.project ? (
                    <Onboarding
                      busy={busy}
                      native={api.transport === "native"}
                      onCreate={(name, rootPath) =>
                        perform(() =>
                          api.createProject(
                            { name, rootPath },
                            snapshot.revision,
                          ),
                        )
                      }
                    />
                  ) : api.transport === "native" ? (
                    <NativeTeamWorkspace api={api} projectId={snapshot.project.id} projectRevision={snapshot.revision}
                      onNavigate={setView} onOpenContext={target => { setContextTarget(target); setView("context"); }} />
                  ) : (
                    <>
                      <p className="fine-print">Browser simulation · deterministic example team and evidence.</p>
                      <div className="workspace-grid">
                        <div className="workspace-main">
                          {(!team ||
                            ["stopped", "completed"].includes(team.status)) && (
                            <ObjectiveComposer
                              busy={busy}
                              hasTeam={Boolean(team)}
                              onPropose={(
                                objective,
                                supervisorProvider,
                                workerProviders,
                              ) =>
                                perform(() =>
                                  api.proposeDemoPlan(
                                    {
                                      objective,
                                      supervisorProvider,
                                      workerProviders,
                                    },
                                    snapshot.revision,
                                  ),
                                )
                              }
                            />
                          )}
                          {team && (
                            <>
                              <section className="objective-summary">
                                <div>
                                  <span className="mini-label">
                                    TEAM OBJECTIVE
                                  </span>
                                  <h2>{team.objective}</h2>
                                </div>
                                <Badge
                                  tone={
                                    team.status === "running"
                                      ? "green"
                                      : "neutral"
                                  }
                                >
                                  {team.status}
                                </Badge>
                              </section>
                              <TeamHierarchy team={team} />
                              {team.status === "draft" &&
                                team.plan.status === "draft" && (
                                  <PlanReview
                                    team={team}
                                    busy={busy}
                                    onConfirm={() =>
                                      perform(() =>
                                        api.confirmPlan(snapshot.revision),
                                      )
                                    }
                                    onCancel={() =>
                                      perform(() =>
                                        api.stopTeam(snapshot.revision),
                                      )
                                    }
                                  />
                                )}
                              {team.plan.status === "approved" && (
                                <section className="run-controls card">
                                  <div>
                                    <div className="section-title">
                                      <Play size={16} />
                                      <h2>Simulation controls</h2>
                                    </div>
                                    <p>
                                      Advance deterministic evidence one step at
                                      a time.
                                    </p>
                                  </div>
                                  <div className="control-buttons">
                                    <button
                                      className="button primary"
                                      disabled={
                                        busy || team.status !== "running"
                                      }
                                      onClick={() =>
                                        void perform(() =>
                                          api.advanceSimulation(
                                            snapshot.revision,
                                          ),
                                        )
                                      }
                                    >
                                      <Play size={14} />
                                      Advance simulation
                                    </button>
                                    <button
                                      className="button danger-subtle"
                                      disabled={
                                        busy ||
                                        ["stopped", "completed"].includes(
                                          team.status,
                                        )
                                      }
                                      onClick={() =>
                                        void perform(() =>
                                          api.stopTeam(snapshot.revision),
                                        )
                                      }
                                    >
                                      <Square size={13} />
                                      Stop all
                                    </button>
                                  </div>
                                </section>
                              )}
                              <section className="card recent-evidence">
                                <div className="section-header">
                                  <div className="section-title">
                                    <Activity size={17} />
                                    <h2>Latest evidence</h2>
                                  </div>
                                  <button
                                    className="text-button"
                                    onClick={() => setView("evidence")}
                                  >
                                    View all <ArrowRight size={13} />
                                  </button>
                                </div>
                                <EvidenceList
                                  events={snapshot.events.slice(-4)}
                                  compact
                                />
                              </section>
                            </>
                          )}
                          {!team && <GettingStarted />}
                        </div>
                        <aside
                          className="context-rail"
                          aria-label="Shared context and controls"
                        >
                          <ContextPanel
                            deliveries={snapshot.deliveries}
                            team={team ?? null}
                          />
                          <section className="card boundaries-card">
                            <div className="section-title">
                              <ShieldCheck size={17} />
                              <h2>Execution boundaries</h2>
                            </div>
                            <ul>
                              <li>
                                <Check size={14} />
                                User confirms the assignment plan
                              </li>
                              <li>
                                <Check size={14} />
                                Core retains execution authority
                              </li>
                              <li>
                                <Check size={14} />
                                Evidence stays separate from intent
                              </li>
                            </ul>
                            <div className="boundary-note">
                              <LockKeyhole size={13} />
                              <span>
                                Real execution is unavailable until native
                                controls are qualified.
                              </span>
                            </div>
                            <button
                              className="text-button"
                              onClick={() => setView("capabilities")}
                            >
                              Inspect capabilities <ArrowRight size={13} />
                            </button>
                          </section>
                          {team?.plan.status === "approved" && (
                            <section className="card recovery-card">
                              <div className="section-title">
                                <RefreshCw size={16} />
                                <h2>Supervisor recovery</h2>
                              </div>
                              <p>
                                Reconstruct from retained evidence under a fresh
                                generation while the team is active. Worker
                                state is preserved.
                              </p>
                              <div className="generation-row">
                                <span>Current generation</span>
                                <code>g{team.supervisor.generation}</code>
                              </div>
                              <button
                                className="button secondary full-width"
                                disabled={
                                  busy ||
                                  !["running", "paused"].includes(team.status)
                                }
                                onClick={() =>
                                  void perform(() =>
                                    api.restartSupervisor(snapshot.revision),
                                  )
                                }
                              >
                                <RefreshCw size={14} />
                                Simulate recovery
                              </button>
                            </section>
                          )}
                        </aside>
                      </div>
                    </>
                  )}
                </>
              )}
              {view === "evidence" && (
                <section className="card evidence-panel">
                  <div className="evidence-toolbar">
                    <label className="search-field">
                      <Search size={16} />
                      <span className="sr-only">Search evidence</span>
                      <input
                        value={query}
                        onChange={(event) => setQuery(event.target.value)}
                        placeholder="Search evidence, decisions, and agents…"
                      />
                      {query && (
                        <button
                          className="icon-button"
                          aria-label="Clear search"
                          onClick={() => setQuery("")}
                        >
                          <X size={13} />
                        </button>
                      )}
                    </label>
                    <label className="kind-filter">
                      <span className="sr-only">Evidence kind</span>
                      <select
                        value={filter}
                        onChange={(event) =>
                          setFilter(event.target.value as typeof filter)
                        }
                      >
                        <option value="all">All evidence</option>
                        <option value="declared">Declared intent</option>
                        <option value="observed">Observed action</option>
                        <option value="validated">Validated result</option>
                        <option value="system">Coordinator events</option>
                      </select>
                    </label>
                  </div>
                  <div className="evidence-count" aria-live="polite">
                    {searching
                      ? "Searching…"
                      : `${events.length} ${events.length === 1 ? "event" : "events"}`}
                    {query && ` matching “${query}”`}
                  </div>
                  <EvidenceList events={events} />
                </section>
              )}
              {view === "connections" && (
                <Connections
                  api={api}
                  readiness={readiness}
                  error={readinessError}
                  onRefresh={() => void refreshReadiness()}
                  browser={api.transport === "browser-preview"}
                />
              )}
              {view === "capabilities" && (
                <section className="capability-grid">
                  {snapshot.capabilities.map((capability) => (
                    <article
                      className="card capability-card"
                      key={capability.id}
                    >
                      <div className="capability-top">
                        <span
                          className={`capability-icon ${capability.status}`}
                        >
                          <ShieldCheck size={20} />
                        </span>
                        <Badge
                          tone={
                            capability.status === "available"
                              ? "green"
                              : "neutral"
                          }
                        >
                          {capability.status}
                        </Badge>
                      </div>
                      <h2>{capability.name}</h2>
                      <p>{capability.detail}</p>
                    </article>
                  ))}
                </section>
              )}
            </>
          )}
        </main>
        <footer className="statusbar">
          <span>
            <span className="status-dot working" />
            {busy
              ? "Updating workspace…"
              : snapshot
                ? "Coordinator ready"
                : "Coordinator unavailable"}
          </span>
          <span>
            {snapshot ? `Revision ${snapshot.revision}` : "No state loaded"}
            <span className="status-separator">·</span>
            {snapshot?.storage === "encrypted"
              ? "Encrypted local persistence"
              : "No persistent browser storage"}

          </span>
        </footer>
      </div>
    </div>
  );
}

function Onboarding({
  busy,
  native,
  onCreate,
}: {
  busy: boolean;
  native: boolean;
  onCreate: (name: string, rootPath: string) => Promise<void>;
}) {
  const [name, setName] = useState("");
  const [rootPath, setRootPath] = useState("");
  const submit = (event: FormEvent) => {
    event.preventDefault();
    void onCreate(name, rootPath);
  };
  return (
    <div className="onboarding-grid">
      <section className="onboarding-card card">
        <div className="large-glyph">
          <Folder size={28} />
        </div>
        <div className="eyebrow">START WITH A PROJECT</div>
        <h2>
          Start with your code.
          <br />
          Keep the work in context.
        </h2>
        <p className="onboarding-description">
          Open a project to keep its conversations, changes and shared context together.
        </p>
        <form onSubmit={submit}>
          <label>
            Project name
            <input
              value={name}
              onChange={(event) => setName(event.target.value)}
              placeholder="My product"
              required
              maxLength={120}
              autoComplete="off"
            />
          </label>
          <label>
            Local project path
            <input
              value={rootPath}
              onChange={(event) => setRootPath(event.target.value)}
              placeholder="/Users/you/Projects/my-product"
              required
              pattern="/.*"
              autoComplete="off"
              spellCheck={false}
              aria-describedby="project-path-help"
            />
          </label>
          <p className="field-help" id="project-path-help">
            {native
              ? "Register your first project from an existing absolute path. Then prepare a task in Conversation, or use Projects to open another directory. Registration does not modify project files."
              : "An existing absolute path. This simulation does not read or modify project files."}
          </p>
          <button
            className="button primary full-width"
            disabled={busy || !name.trim() || !rootPath.startsWith("/")}
            type="submit"
          >
            <Plus size={16} />
            {native ? "Register local project" : "Create simulation project"}
            <ArrowRight size={15} />
          </button>
        </form>
        <button
          className="text-button example-button"
          onClick={() => {
            setName("Acme Workspace");
            setRootPath("/tmp");
          }}
        >
          Use an example project
        </button>
      </section>
      <section className="onboarding-preview">
        <div className="preview-heading">
          <span className="mini-label">YOUR WORKSPACE</span>
          <Badge tone="green">Local-first</Badge>
        </div>
        <div className="preview-supervisor">
          <span className="avatar supervisor-avatar">
            <Command size={22} />
          </span>
          <h3>Your coding workspace</h3>
          <p>
            Start from a project, prepare a task,
            <br />
            and review its saved work.
          </p>
        </div>
        <div className="preview-connector">
          <ArrowDown size={17} />
        </div>
        <div className="preview-workers">
          <div>
            <Code2 size={22} />
            <strong>Conversations</strong>
            <span>Keep requests and decisions together</span>
          </div>
          <div>
            <Asterisk size={22} />
            <strong>Changes</strong>
            <span>Inspect exact file changes</span>
          </div>
        </div>
        <div className="preview-context">
          <Network size={19} />
          <div>
            <strong>Shared project evidence</strong>
            <span>Relevant updates, exact sources, visible freshness.</span>
          </div>
        </div>
        <p className="preview-footnote">
          Review saved work.
          <br />
          Keep decisions in context.
        </p>
      </section>
    </div>
  );
}

function ObjectiveComposer({
  busy,
  hasTeam,
  onPropose,
}: {
  busy: boolean;
  hasTeam: boolean;
  onPropose: (
    objective: string,
    supervisor: Provider,
    workers: [Provider, Provider],
  ) => Promise<void>;
}) {
  const [objective, setObjective] = useState(
    "Build a login flow with a service contract and a client experience that handles success and error states.",
  );
  const [supervisor, setSupervisor] = useState<Provider>("claude");
  const [pair, setPair] = useState("claude,codex");
  return (
    <section className="card composer">
      <div className="section-header">
        <div className="section-title">
          <Command size={18} />
          <h2>
            {hasTeam
              ? "Start another simulation"
              : "What should your team work on?"}
          </h2>
        </div>
        <Badge tone="amber">Simulation</Badge>
      </div>
      <form
        onSubmit={(event) => {
          event.preventDefault();
          const [a, b] = pair.split(",") as [Provider, Provider];
          void onPropose(objective, supervisor, [a, b]);
        }}
      >
        <label className="sr-only" htmlFor="objective">
          Team objective
        </label>
        <textarea
          id="objective"
          value={objective}
          onChange={(event) => setObjective(event.target.value)}
          rows={3}
          required
          maxLength={10000}
          placeholder="Describe the outcome you want to build…"
        />
        <div className="composer-bottom">
          <div className="provider-pickers">
            <label>
              <span>Supervisor</span>
              <select
                value={supervisor}
                onChange={(event) =>
                  setSupervisor(event.target.value as Provider)
                }
              >
                <option value="claude">Claude Code</option>
                <option value="codex">Codex</option>
              </select>
            </label>
            <label>
              <span>Worker pair</span>
              <select
                value={pair}
                onChange={(event) => setPair(event.target.value)}
              >
                <option value="claude,codex">Claude + Codex</option>
                <option value="claude,claude">Claude + Claude</option>
                <option value="codex,codex">Codex + Codex</option>
              </select>
            </label>
          </div>
          <button
            className="button primary"
            disabled={busy || !objective.trim()}
          >
            <Command size={15} />
            Draft simulated plan
            <ArrowRight size={15} />
          </button>
        </div>
        <p className="field-help composer-help">
          Uses a fixed two-worker fixture to demonstrate coordination. No model
          call.
        </p>
      </form>
    </section>
  );
}

function GettingStarted() {
  return (
    <section className="getting-started">
      <div className="mini-label">FROM OBJECTIVE TO EVIDENCE</div>
      <div className="steps">
        {[
          [
            Command,
            "01",
            "Review the plan",
            "Check ownership, scope, and acceptance checks.",
          ],
          [
            GitBranch,
            "02",
            "Follow the work",
            "See what each agent knows and does.",
          ],
          [
            FileCheck2,
            "03",
            "Verify the result",
            "Keep declarations separate from checked output.",
          ],
        ].map(([Icon, number, title, description]) => {
          const StepIcon = Icon as typeof Command;
          return (
            <div className="step" key={String(number)}>
              <div className="step-top">
                <StepIcon size={19} />
                <span>{String(number)}</span>
              </div>
              <h3>{String(title)}</h3>
              <p>{String(description)}</p>
            </div>
          );
        })}
      </div>
    </section>
  );
}

function TeamHierarchy({ team }: { team: TeamSession }) {
  return (
    <section className="team-section" aria-label="Agent hierarchy">
      <div className="section-header">
        <div className="section-title">
          <Users size={17} />
          <h2>Agent team</h2>
          <span className="subtle-count">3</span>
        </div>
        <span className="subtle-text">User-directed · core-enforced</span>
      </div>
      <AgentCard agent={team.supervisor} />
      <div className="hierarchy-links" aria-hidden>
        <span />
        <span />
        <span />
      </div>
      <div className="worker-grid">
        {team.workers.map((worker) => (
          <AgentCard
            key={worker.id}
            agent={worker}
            assignmentTitle={
              team.plan.assignments.find(
                (assignment) => assignment.workerId === worker.id,
              )?.title
            }
          />
        ))}
      </div>
    </section>
  );
}

function AgentCard({
  agent,
  assignmentTitle,
}: {
  agent: Agent;
  assignmentTitle?: string;
}) {
  return (
    <article className={`agent-card ${agent.role}`}>
      <div className="agent-top">
        <span className={`avatar ${agent.role}-avatar`}>
          {agent.role === "supervisor" ? (
            <Command size={19} />
          ) : (
            <Terminal size={18} />
          )}
        </span>
        <div className="agent-name">
          <h3>{agent.name}</h3>
          <span>
            <ProviderIcon provider={agent.provider} />
            {providerName(agent.provider)}
          </span>
        </div>
        <Badge
          tone={
            agent.status === "working" || agent.status === "completed"
              ? "green"
              : agent.status === "blocked"
                ? "amber"
                : "neutral"
          }
        >
          <span className={`status-dot ${agent.status}`} />
          {agent.status}
        </Badge>
      </div>
      <p className="agent-task">{agent.currentTask}</p>
      {assignmentTitle && (
        <div className="agent-assignment">
          <GitBranch size={12} />
          <span>{assignmentTitle}</span>
        </div>
      )}
      <div className="agent-footer">
        <span>
          <Network size={12} />
          Context through #{agent.contextWatermark}
        </span>
        <code>g{agent.generation}</code>
      </div>
    </article>
  );
}

function PlanReview({
  team,
  busy,
  onConfirm,
  onCancel,
}: {
  team: TeamSession;
  busy: boolean;
  onConfirm: () => Promise<void>;
  onCancel: () => Promise<void>;
}) {
  return (
    <section className="card plan-review">
      <div className="section-header">
        <div className="section-title">
          <FileCheck2 size={18} />
          <h2>Review the assignment plan</h2>
        </div>
        <Badge tone="amber">Needs your approval</Badge>
      </div>
      <p className="plan-intro">
        Confirm revision {team.plan.revision} to admit these simulated
        assignments.
      </p>
      <div className="assignment-list">
        {team.plan.assignments.map((assignment, index) => (
          <article className="assignment" key={assignment.id}>
            <div className="assignment-number">0{index + 1}</div>
            <div>
              <div className="assignment-title">
                <h3>{assignment.title}</h3>
                <span>
                  {team.workers.find(
                    (worker) => worker.id === assignment.workerId,
                  )?.name ?? assignment.workerId}
                </span>
              </div>
              <div className="assignment-columns">
                <div>
                  <h4>Scope</h4>
                  <ul>
                    {assignment.scope.map((item) => (
                      <li key={item}>{item}</li>
                    ))}
                  </ul>
                </div>
                <div>
                  <h4>Acceptance checks</h4>
                  <ul>
                    {assignment.acceptanceChecks.map((item) => (
                      <li key={item}>{item}</li>
                    ))}
                  </ul>
                </div>
              </div>
              {assignment.dependsOn.length > 0 && (
                <p className="dependency-note">
                  <GitBranch size={12} />
                  Depends on:{" "}
                  {assignment.dependsOn
                    .map(
                      (id) =>
                        team.plan.assignments.find(
                          (candidate) => candidate.id === id,
                        )?.title ?? id,
                    )
                    .join(", ")}
                </p>
              )}
            </div>
          </article>
        ))}
      </div>
      <div className="approval-footer">
        <p>
          <LockKeyhole size={14} />
          Approval covers this simulation only.
        </p>
        <div className="control-buttons">
          <button
            className="button secondary"
            disabled={busy}
            onClick={() => void onCancel()}
          >
            Discard draft
          </button>
          <button
            className="button primary"
            disabled={busy}
            onClick={() => void onConfirm()}
          >
            <Check size={16} />
            Confirm plan & start simulation
          </button>
        </div>
      </div>
    </section>
  );
}

function ContextPanel({
  deliveries,
  team,
}: {
  deliveries: PeerUpdateDelivery[];
  team: TeamSession | null;
}) {
  const agents = team ? [team.supervisor, ...team.workers] : [];
  const agentName = (id: string) =>
    agents.find((agent) => agent.id === id)?.name ?? id;
  return (
    <section className="card context-card">
      <div className="section-header">
        <div className="section-title">
          <Network size={17} />
          <h2>Shared context</h2>
        </div>
        <span className="context-orbit" aria-hidden />
      </div>
      <p className="context-description">
        The right update, to the right agent, at a supported boundary.
      </p>
      {deliveries.length ? (
        <div className="delivery-list">
          {deliveries.map((delivery) => (
            <article className="delivery" key={delivery.id}>
              <div className="delivery-route">
                <span>{agentName(delivery.sourceAgentId)}</span>
                <ArrowRight size={12} />
                <span>{agentName(delivery.targetAgentId)}</span>
              </div>
              <p>{delivery.summary}</p>
              <div className="delivery-footer">
                <Badge
                  tone={delivery.status === "acknowledged" ? "green" : "amber"}
                >
                  {delivery.status === "acknowledged" ? (
                    <CheckCheck size={12} />
                  ) : (
                    <Circle size={9} />
                  )}
                  {delivery.status}
                </Badge>
                <span>Source #{delivery.watermark}</span>
              </div>
            </article>
          ))}
        </div>
      ) : (
        <div className="empty-context">
          <span>
            <Network size={24} />
          </span>
          <strong>No updates to deliver yet</strong>
          <p>
            Relevant worker evidence will appear here as the simulation
            advances.
          </p>
        </div>
      )}
      <div className="context-legend">
        <span className="legend-line">
          <span className="legend-dot amber-dot" />
          Queued
        </span>
        <ChevronRight size={10} />
        <span>Included</span>
        <ChevronRight size={10} />
        <span className="legend-line">
          <span className="legend-dot green-dot" />
          Acknowledged
        </span>
      </div>
      <p className="fine-print">
        Receipt confirms delivery, not understanding. Sharing a summary does not
        install dependency code.
      </p>
    </section>
  );
}

function EvidenceList({
  events,
  compact = false,
}: {
  events: EvidenceEvent[];
  compact?: boolean;
}) {
  if (!events.length)
    return (
      <div className="empty-evidence">
        <Activity size={25} />
        <h3>No evidence to show</h3>
        <p>Start a simulation or adjust your search to see project activity.</p>
      </div>
    );
  return (
    <ol className={`evidence-list ${compact ? "compact" : ""}`}>
      {[...events].reverse().map((event) => (
        <li key={event.id} className={`evidence-item kind-${event.kind}`}>
          <span className="evidence-icon" aria-hidden>
            {event.kind === "validated" ? (
              <CheckCheck size={15} />
            ) : event.kind === "observed" ? (
              <Activity size={15} />
            ) : event.kind === "declared" ? (
              <Command size={15} />
            ) : (
              <Layers size={15} />
            )}
          </span>
          <div className="evidence-body">
            <div className="evidence-meta">
              <strong>{event.actorName}</strong>
              <Badge
                tone={
                  event.kind === "validated"
                    ? "green"
                    : event.kind === "declared"
                      ? "violet"
                      : "neutral"
                }
              >
                {event.kind}
              </Badge>
              {event.simulation && (
                <span className="simulation-label">Simulation</span>
              )}
              <span className="event-sequence">#{event.sequence}</span>
            </div>
            <h3>{event.title}</h3>
            <p>{event.detail}</p>
            {!compact && (
              <time dateTime={event.timestamp}>
                {new Date(event.timestamp).toLocaleString(undefined, {
                  dateStyle: "medium",
                  timeStyle: "short",
                })}
              </time>
            )}
          </div>
        </li>
      ))}
    </ol>
  );
}
