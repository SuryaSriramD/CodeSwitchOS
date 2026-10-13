import { SimulationRecovery } from "./SimulationRecovery";
import { ExtensionsPanel } from "./features/extensions/ExtensionsPanel";
import { WorkspaceTools } from "./WorkspaceTools";
import { OfflineBackup } from "./OfflineBackup";
import { offlineOwner, offlineMutationBusy, offlineVersion, subscribeOffline } from "./offline-backup-owner";
import { ImportedHistoryContext } from "./ImportedHistoryContext";
import { NativeTeamWorkspace, type TeamContextTarget } from "./NativeTeamWorkspace";
import { IntegrationCandidates } from "./IntegrationCandidates";
import { SkillsHub } from "./SkillsHub";
import { WorkspaceRecovery } from "./WorkspaceRecovery";
import { ProjectDiff } from "./ProjectDiff";
import { Projects, useProjectFolder } from "./Projects";
import { ProjectPicker } from "./ProjectPicker";
import { ConversationWorkspace } from "./ConversationWorkspace";
import { DirectConversation } from "./DirectConversation";
import { IntegratedWorkspace } from "./IntegratedWorkspace";
import { UnsavedEditorGuard, type EditorLifecycleBarrier } from "./UnsavedEditorGuard";
import { directChatOwner, directChatPromptTooLong } from "./direct-chat-owner";
import { createIdeApi, useIdeWorkspace, IdeExplorer, IdeSearch, IdeWorkbench } from "./features/ide";
import { DevelopmentPanel } from "./features/development/DevelopmentPanel";
import { createDirectChatApi, type DirectChatApi, type DirectConversationSummary } from "./direct-chat-api";
import { CodexDemo } from "./CodexDemo";
import { createCodexDemoApi } from "./codex-demo-api";
import { ProjectNavigation } from "./ProjectNavigation";
import { EmptyConversation } from "./EmptyConversation";
import { UsageOverview } from "./UsageOverview";
import { activityTitles, type Activity as WorkbenchActivity } from "./workbench-types";
import { WorkspaceHeader } from "./WorkspaceHeader";
import { WorkbenchMenu } from "./WorkbenchMenu";
import { AppNavigationRail } from "./AppNavigationRail";
import { AppearanceSettings } from "./AppearanceSettings";
import { SupportPanel } from "./SupportPanel";
import { ReleaseIdentityPanel } from "./ReleaseIdentityPanel";
import { initializeAppearance } from "./appearance";
import { useNativeAppearance } from "./useNativeAppearance";
import { useWorkbenchLayout } from "./useWorkbenchLayout";
import { PanelResizeHandle } from "./PanelResizeHandle";
import { SourceControl, SourceControlDiff } from "./SourceControl";
import { useAutomaticWorkspaceStartup } from "./useAutomaticWorkspaceStartup";
import { consumeStartupMode, requestRecoveryOnNextLaunch, type StartupMode } from "./startup-mode";
import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
  type FormEvent,
  type ReactNode,
  type CSSProperties,
} from "react";
import {
  Activity,
  BarChart3,
  ArrowDown,
  ArrowRight,
  Asterisk,
  BookOpen,
  Box,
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
  ScmDiff,
  ScmStatus,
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
  | "saved-work"
  | "codex-demo"
  | "conversation"
  | "tools"
  | "usage"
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

const directSelectionKey = "codeswitchos.direct-conversation-selection.v1";
function readDirectSelection(): Record<string, string | null> {
  try {
    const value = JSON.parse(localStorage.getItem(directSelectionKey) ?? "{}");
    if (!value || typeof value !== "object" || Array.isArray(value)) return {};
    return Object.fromEntries(Object.entries(value).filter(([key, id]) => key.length <= 64 && (id === null || typeof id === "string" && id.length <= 64)).slice(-64)) as Record<string, string | null>;
  } catch { return {}; }
}

export function App({ api, initialView = "conversation", startupMode: requestedStartupMode, directChatApi }: { api: CoordinatorApi; initialView?: View; startupMode?: StartupMode; directChatApi?: DirectChatApi }) {
  initializeAppearance();
  const nativeAppearanceError = useNativeAppearance(api.transport === "native");
  const demoApi = useMemo(() => createCodexDemoApi(api.transport === "native"), [api]);
  const chatApi = useMemo(() => directChatApi ?? createDirectChatApi(api.transport === "native"), [api, directChatApi]);
  const [directSelection, setDirectSelection] = useState(readDirectSelection);
  const [directCatalogs, setDirectCatalogs] = useState<Record<string, DirectConversationSummary[]>>({});
  const [reviewCopy, setReviewCopy] = useState<{projectId:string;copyId:string}|null>(null);
  const [snapshotChoice, setSnapshotChoice] = useState<{projectId:string;handoff?:boolean;resolve:(accepted:boolean)=>void}|null>(null);
  const [snapshotSaving,setSnapshotSaving] = useState(false);
  const [snapshotError, setSnapshotError] = useState<string | null>(null);
  const editorLifecycle = useRef<EditorLifecycleBarrier>(null);
  useEffect(() => { setSnapshotError(null); }, [snapshotChoice]);
  useEffect(() => { try { localStorage.setItem(directSelectionKey, JSON.stringify(directSelection)); } catch { /* Selection is an optional preference. */ } }, [directSelection]);
  useEffect(() => { setDirectCatalogs({}); }, [api]);
  const [startupMode] = useState(() => requestedStartupMode ?? consumeStartupMode());
  const [recoveryRequested, setRecoveryRequested] = useState<boolean | null>(null);
  const [newChat, setNewChat] = useState(false);
  const [showProjectSetup, setShowProjectSetup] = useState(false);
  const [projectPickerOpen, setProjectPickerOpen] = useState(false);
  const activeApi = useRef(api);
  activeApi.current = api;
  const offline = useMemo(() => offlineOwner(api), [api]);
  useSyncExternalStore(subscribeOffline, offlineVersion, offlineVersion);
  const startupHeading = useRef<HTMLHeadingElement>(null);
  const [contextTarget, setContextTarget] = useState<TeamContextTarget | null>(null);
  const [snapshot, setSnapshot] = useState<AppSnapshot | null>(null);
  const directProjectId = snapshot?.project?.id ?? null;
  const directConversationId = directProjectId ? directSelection[directProjectId] ?? null : null;
  const titleScope = useMemo(() => ({ api: chatApi, projectId: directProjectId, conversationId: directConversationId }), [chatApi, directProjectId, directConversationId]);
  const [selectedTitle, setSelectedTitle] = useState<{ scope: typeof titleScope; title: string } | null>(null);
  useEffect(() => {
    if (!titleScope.projectId || !titleScope.conversationId || !titleScope.api.catalogue) return;
    let current = true;
    void titleScope.api.catalogue({ projectIds: [titleScope.projectId], conversationId: titleScope.conversationId, limit: 1 }).then(page => {
      const summary = page.conversations.find(item => item.projectId === titleScope.projectId && item.id === titleScope.conversationId);
      if (current && summary) setSelectedTitle({ scope: titleScope, title: summary.title });
    }).catch(() => { /* The sidebar exposes catalogue recovery; never start a provider just to resolve a title. */ });
    return () => { current = false; };
  }, [titleScope]);
  const selectedProjectRef=useRef(directProjectId);selectedProjectRef.current=directProjectId;
  useEffect(()=>{if(snapshotChoice&&snapshotChoice.projectId!==directProjectId){snapshotChoice.resolve(false);setSnapshotChoice(null);}},[directProjectId,snapshotChoice]);
  const directCatalog = directProjectId ? directCatalogs[directProjectId] ?? [] : [];
  const acceptDirectCatalog = useCallback((catalog: DirectConversationSummary[]) => {
    if (directProjectId && activeApi.current === api) setDirectCatalogs(previous => ({ ...previous, [directProjectId]: catalog }));
  }, [api, directProjectId]);
  const selectProjectConversation = (projectId: string, conversationId: string | null) => {
    setDirectSelection(previous => ({ ...previous, [projectId]: conversationId }));
    setView("conversation");
    if (window.innerWidth < 1100) layout.setSidebarOpen(false);
  };
  const selectDirectConversation = (conversationId: string | null) => {
    if (directProjectId) selectProjectConversation(directProjectId, conversationId);
  };
  const acceptCreatedConversation = useCallback((conversationId: string) => {
    if (directProjectId && activeApi.current === api) {
      setDirectSelection(previous => ({ ...previous, [directProjectId]: conversationId }));
    }
  }, [api, directProjectId]);
  const [readiness, setReadiness] = useState<ProviderReadiness[]>([]);
  const [readinessError, setReadinessError] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [startup, setStartup] = useState<StartupStatus | null>(null);
  const [startupPoll, setStartupPoll] = useState(0);
  const [busy, setBusy] = useState(false);
  const busyRef = useRef(false);
  const [view, setView] = useState<View>(initialView);
  const layout = useWorkbenchLayout();
  const fileLinkContext = useMemo(() => ({ projectId: directProjectId, conversationId: directConversationId, view, layout: layout.editorLayout,
    selectedTool: layout.selected, api, chatApi }), [directProjectId, directConversationId, view, layout.editorLayout, layout.selected, api, chatApi]);
  const currentFileLinkContext = useRef(fileLinkContext);
  currentFileLinkContext.current = fileLinkContext;
  const fileLinkIntent = useRef(0);
  useEffect(()=>{
    const open=(event:Event)=>{
      const detail=(event as CustomEvent<{projectId?:string;conversationId?:string}>).detail;
      if(detail?.projectId!==selectedProjectRef.current || !detail?.conversationId || detail.conversationId.length>160)return;
      setDirectSelection(previous=>({...previous,[detail.projectId!]:detail.conversationId!}));
      setView("conversation");layout.setEditorLayout("chat");
      if(window.innerWidth<1100)layout.setSidebarOpen(false);
    };
    window.addEventListener("codeswitch-open-conversation",open);
    return()=>window.removeEventListener("codeswitch-open-conversation",open);
  },[layout.setEditorLayout,layout.setSidebarOpen]);
  const ideApi = useMemo(() => createIdeApi(api.transport === "native"), [api]);
  const revealEditor = useCallback(() => {
    setView("conversation");
    layout.select(null);
    if (layout.editorLayout === "chat") layout.setEditorLayout("split");
    if (window.innerWidth < 1100) layout.setSidebarOpen(false);
  }, [layout.editorLayout, layout.setEditorLayout, layout.select, layout.setSidebarOpen]);
  const synchronizingCopy = useRef<string|null>(null);
  const acceptEditorCopy = useCallback((binding:{projectId:string;workingCopyId:string}) => {
    const key=`${binding.projectId}:${binding.workingCopyId}`;
    if(synchronizingCopy.current && synchronizingCopy.current!==key)return;
    setReviewCopy(previous=>previous?.projectId===binding.projectId&&previous.copyId===binding.workingCopyId?previous:{projectId:binding.projectId,copyId:binding.workingCopyId});
  },[]);
  const ideWorkspace = useIdeWorkspace({ api: ideApi, projectId: snapshot?.project?.id ?? null,
    projectRevision: snapshot?.revision ?? 0, runtimeReady: api.transport !== "native" || startup?.phase === "ready",
    onOpenFile: revealEditor, onWorkingCopyChange: acceptEditorCopy });
  useEffect(() => {
    if(reviewCopy && reviewCopy.projectId===snapshot?.project?.id && ideWorkspace.workingCopy?.workingCopyId!==reviewCopy.copyId) {
      const key=`${reviewCopy.projectId}:${reviewCopy.copyId}`;
      synchronizingCopy.current=key;
      void ideWorkspace.selectWorkingCopy(reviewCopy.copyId).finally(()=>{if(synchronizingCopy.current===key)synchronizingCopy.current=null;});
    }
  }, [ideWorkspace, reviewCopy, snapshot?.project?.id, snapshot?.revision]);
  const [visitedActivities, setVisitedActivities] = useState<WorkbenchActivity[]>(layout.selected ? [layout.selected] : []);
  const [codeTool, setCodeTool] = useState<"explorer" | "search" | null>("explorer");
  const [scmDiff, setScmDiff] = useState<ScmDiff | null>(null);
  const reviewPanel = useRef<HTMLElement>(null);
  const focusOpenedDiff = useRef(false);
  const scmScope = useRef({ projectId: snapshot?.project?.id, revision: snapshot?.revision });
  scmScope.current = { projectId: snapshot?.project?.id, revision: snapshot?.revision };
  const acceptScmStatus = useCallback((status: ScmStatus | null) => {
    if (status && (status.projectId !== scmScope.current.projectId || status.projectRevision !== scmScope.current.revision)) return;
    setScmDiff(previous => previous && status && previous.repositoryId === status.repositoryId && previous.stateToken === status.stateToken ? previous : null);
  }, []);
  const acceptScmDiff = useCallback((diff: ScmDiff | null) => {
    if (diff && (diff.projectId !== scmScope.current.projectId || diff.projectRevision !== scmScope.current.revision)) return;
    setScmDiff(diff);
    if (diff) {
      focusOpenedDiff.current = true;
    }
  }, [layout.select]);
  useEffect(() => {
    if (scmDiff && view === "conversation" && focusOpenedDiff.current) {
      focusOpenedDiff.current = false;
      reviewPanel.current?.querySelector<HTMLButtonElement>('[aria-label="Close diff"]')?.focus();
    }
  }, [scmDiff, view]);
  const closeScmDiff = () => {
    setScmDiff(null);
    document.querySelector<HTMLButtonElement>('.codex-workspace-header [aria-label="Changes"]')?.focus();
  };
  useEffect(() => { setScmDiff(null); }, [api, snapshot?.project?.id, snapshot?.revision]);
  const openActivity = (activity: WorkbenchActivity, toggle = false) => {
    if (activity === "projects") { layout.setSidebarOpen(true); setView("conversation"); return; }
    if (activity === "explorer" || activity === "search") { setCodeTool(activity); revealEditor(); return; }
    layout.select(toggle && layout.selected === activity ? null : activity);
    layout.setEditorLayout("chat");
    if (window.innerWidth < 1100) layout.setSidebarOpen(false);
    setVisitedActivities(previous => previous.includes(activity) ? previous : [...previous, activity]);
    setView("conversation");
  };
  const closeTool = () => {
    layout.select(null);
    const control = layout.selected === "extensions" ? '.app-rail-button[aria-label="Extension library"]'
      : layout.selected === "settings" || layout.selected === "connections" ? '.workbench-menu-trigger'
      : '.codex-workspace-header [aria-pressed="true"]';
    document.querySelector<HTMLButtonElement>(control)?.focus();
  };
  const closeSidebar = () => {
    layout.setSidebarOpen(false);
    document.querySelector<HTMLButtonElement>('.codex-workspace-header [aria-controls="workbench-sidebar"]')?.focus();
  };
  const openCodexDemo = () => {
    setView("codex-demo");
    layout.select(null);
  };
  const openAppPage = (destination: View) => {
    layout.select(null); setView(destination);
    if (window.innerWidth < 1100) layout.setSidebarOpen(false);
  };
  const selectAppMenu = (action: "settings" | "connections" | "usage" | "skills" | "extensions") => {
    if (action === "usage" || action === "skills") openAppPage(action);
    else openActivity(action);
  };
  const openConversationFile = async (path: string, line?: number) => {
    if (!directProjectId) return;
    const projectId = directProjectId;
    const intent = ++fileLinkIntent.current;
    const current = () => fileLinkIntent.current === intent && currentFileLinkContext.current === fileLinkContext;
    const conversation = directChatOwner(chatApi, { projectId, conversationId: directConversationId }).snapshot().value?.conversation;
    const copyId = conversation?.workingCopy?.workingCopyId ?? "original";
    if (!await ideWorkspace.selectWorkingCopy(copyId, !ideWorkspace.workingCopyRoot, current) || !current()) return;
    const root = ideWorkspace.workingCopyRoot;
    const relative = path.startsWith("/") && root && path.startsWith(`${root}/`) ? path.slice(root.length + 1) : path;
    if (relative.startsWith("/") || relative.split("/").includes("..") || relative.includes("\0")) {
      setError("This file link is outside the conversation’s working copy."); return;
    }
    setReviewCopy({ projectId, copyId });
    await ideWorkspace.openFile(relative, line, current);
  };
  const navigateWorkbench = (destination: View) => {
    if (destination === "projects" && api.transport === "native") setProjectPickerOpen(true);
    else if (destination === "project-diff") openActivity("source-control");
    else if (destination === "context") { setContextTarget(null); openActivity("context"); }
    else if (destination === "workspace") openActivity("agents");
    else if (destination === "connections") openActivity("connections");
    else setView(destination);
  };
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

  const finishProjectOpening = (changed: boolean) => {
    setNewChat(false);
    if (changed) setConversationVersion(value => value + 1);
    setProjectPickerOpen(false);
    setView("conversation");
    layout.setEditorLayout("chat");
    if (window.innerWidth < 1100) layout.setSidebarOpen(false);
  };
  const folder = useProjectFolder({ api, snapshot, onSnapshot: acceptSnapshot,
    onOpened: finishProjectOpening,
    onRecoveryNeeded: () => { setProjectPickerOpen(false); setView("projects"); },
  });
  useEffect(() => {
    if (api.transport !== "native" || startup?.phase !== "ready") return;
    const open = (event: KeyboardEvent) => {
      if (event.key.toLowerCase() === "o" && (event.metaKey || event.ctrlKey) && !event.altKey && !event.shiftKey) {
        event.preventDefault();
        if (!event.repeat) void folder.openFolder();
      }
    };
    window.addEventListener("keydown", open);
    return () => window.removeEventListener("keydown", open);
  }, [api.transport, startup?.phase, folder.openFolder]);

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
      if (!accepted) {
        setError(offline.error); setLoading(false);
        // A newer status observation can supersede the open acknowledgement.
        // Read its current outcome without repeating the startup operation.
        if (!offline.error) setStartupPoll(previous => previous + 1);
      }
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
  const cancelStartup = async () => {
    await offline.cancelStartup();
    if (activeApi.current !== api) return;
    if (offline.startup) setStartup(offline.startup);
    if (offline.error) setError(offline.error);
    setStartupPoll(previous => previous + 1);
  };
  const automaticStartup = useAutomaticWorkspaceStartup({ owner: offline, mode: startupMode, onOpen: () => startupAction("open") });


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
      setNewChat(false);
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
    "saved-work": "Saved work",
    "codex-demo": "Codex demo",
    conversation: directCatalog.find(item => item.id === directConversationId)?.title
      ?? (selectedTitle?.scope === titleScope ? selectedTitle.title : directConversationId ? "Conversation" : "New chat"),
    tools: "Workspace tools",
    usage: "Usage",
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
    <div className={`app-shell workspace-ui codex-shell ${api.transport === "native" && /Mac/.test(navigator.platform) ? "native-macos" : ""} ${view === "conversation" ? "chat-active" : ""} ${layout.sidebarOpen ? "sidebar-open" : "sidebar-closed"} ${layout.selected && view === "conversation" ? "tool-open" : ""}`}
      style={{ "--sidebar-width": `${layout.sidebarWidth}px`, "--review-width": `${layout.reviewWidth}px` } as CSSProperties} data-view={view}>
      <SimulationRecovery api={api} onSnapshot={acceptSnapshot} />
      <UnsavedEditorGuard syncRef={editorLifecycle} dirty={ideWorkspace.dirty} onPreserveDrafts={()=>ideWorkspace.flushRecovery()} />
      {snapshotChoice&&<div className="iw-close-backdrop"><section className="iw-close-dialog" role="alertdialog" aria-modal="true" aria-labelledby="snapshot-files-heading">
        <h2 id="snapshot-files-heading">{snapshotChoice.handoff?"Save changes before switching providers":"Include your unsaved edits?"}</h2>
        <p>{snapshotChoice.handoff?"All open editor drafts must be saved before switching providers. Save this project's changes here, or keep editing to save drafts in other projects. Your drafts stay in their original workspaces.":"Agents start from files saved on disk. Save your editor changes first, or keep your drafts and use the saved files."}</p>
        {snapshotChoice.handoff&&ideWorkspace.dirty&&!ideWorkspace.dirtyCountForProject(snapshotChoice.projectId)&&<p role="status">Other projects have unsaved drafts. Choose Keep editing, open those projects, and save their changes before trying again.</p>}
        {snapshotError&&<p role="alert">{snapshotError}</p>}
        <div><button type="button" disabled={snapshotSaving} autoFocus onClick={()=>{snapshotChoice.resolve(false);setSnapshotChoice(null);}}>Keep editing</button>
        {!snapshotChoice.handoff&&<button type="button" disabled={snapshotSaving} onClick={()=>{snapshotChoice.resolve(selectedProjectRef.current===snapshotChoice.projectId);setSnapshotChoice(null);}}>Use saved files</button>}
        <button type="button" disabled={snapshotSaving||!!(snapshotChoice.handoff&&ideWorkspace.dirty&&!ideWorkspace.dirtyCountForProject(snapshotChoice.projectId))} onClick={()=>{const choice=snapshotChoice;setSnapshotSaving(true);setSnapshotError(null);void ideWorkspace.saveProjectFiles(choice.projectId).then(saved=>{if(saved&&selectedProjectRef.current===choice.projectId){if(choice.handoff&&ideWorkspace.dirty)return;choice.resolve(true);setSnapshotChoice(null);}}).catch(error=>setSnapshotError(error instanceof Error?error.message:String(error))).finally(()=>setSnapshotSaving(false));}}>{snapshotSaving?"Saving…":snapshotChoice.handoff?"Save project files":"Save All"}</button></div>
      </section></div>}
      <a className="skip-link" href="#main-content">
        Skip to workspace
      </a>
        <WorkspaceHeader title={titles[view]} subtitle={snapshot?.project?.name}
          sidebarOpen={layout.sidebarOpen} onToggleSidebar={layout.toggleSidebar} activeTool={layout.selected}
          editorLayout={layout.editorLayout} onCode={() => {
            setView("conversation"); layout.select(null);
            layout.setEditorLayout(layout.editorLayout === "chat" ? "split" : "chat");
            if (window.innerWidth < 1100) layout.setSidebarOpen(false);
          }} onTool={tool => openActivity(tool, true)}>
          {view !== "conversation" && <button className="shell-icon-button" aria-label="Refresh workspace" title="Refresh workspace"
            disabled={busy || loading} onClick={() => void refresh()}><RefreshCw size={16} /></button>}
        </WorkspaceHeader>
      <AppNavigationRail selected={layout.selected === "extensions" && view === "conversation" ? "extensions" : view === "conversation" || view === "projects" || view === "skills" ? view : null}
        onSelect={destination => {
          if (destination === "extensions") { openActivity("extensions", true); return; }
          if (destination === "conversation") { setView("conversation"); layout.select(null); if (window.innerWidth < 1100) layout.setSidebarOpen(false); return; }
          openAppPage(destination);
        }}><WorkbenchMenu compact onSelect={selectAppMenu} disabled={busy} /></AppNavigationRail>
      {layout.sidebarOpen && <button className="codex-sidebar-backdrop" aria-label="Close project drawer" onClick={closeSidebar} />}
      <aside id="workbench-sidebar" className="sidebar codex-project-sidebar" aria-label="Main navigation" hidden={!layout.sidebarOpen}
        onKeyDown={event => { if (event.key === "Escape") closeSidebar(); }}>
        {snapshot ? <ProjectNavigation api={api} snapshot={snapshot} onSnapshot={acceptSnapshot} newChat={newChat} disabled={busy}
          onOpened={finishProjectOpening} chatApi={chatApi} selectedConversationId={directConversationId}
          onSelectConversation={selectProjectConversation}
          onNewChat={() => selectDirectConversation(null)}
          onOpenFolder={api.transport === "native" ? () => void folder.openFolder() : undefined}
          onManageProjects={() => openAppPage("projects")} onManageConversations={() => openAppPage("plan")}
          directConversations={!chatApi.catalogue ? <section aria-label="Saved conversations" className="compact-conversation-list"><ul className="conversation-list">
            {directCatalog.map(conversation => <li key={conversation.id}><button type="button"
              className={`conversation-list-item${directConversationId === conversation.id ? " selected" : ""}`}
              aria-current={directConversationId === conversation.id ? "page" : undefined}
              onClick={() => selectDirectConversation(conversation.id)}>{conversation.title}</button></li>)}
            </ul>{!directCatalog.length && <p className="pn-note">Your chats will appear here.</p>}</section> : undefined}
          />
          : <p className="sidebar-conversation-note">{startup?.phase === "maintenance"
            ? "Workspace closed for offline backup and recovery."
            : startup?.phase === "choice" && automaticStartup === "manual"
              ? "Workspace closed. Choose how to open it."
              : startup?.phase === "failed" ? "Workspace unavailable." : "Opening your projects…"}</p>}
        <PanelResizeHandle label="Sidebar width" width={layout.sidebarWidth} min={224} max={400} onResize={width => layout.resize("sidebar", width)} />
      </aside>
      <div className="workspace-shell">

        <main ref={mainContent} id="main-content" className="main-content" tabIndex={-1}>
          {folder.error && view !== "projects" && !projectPickerOpen && <div className="projects-alert" role="alert"><TriangleAlert size={16} aria-hidden /><p>{folder.error}</p></div>}
          {!["conversation", "projects", "project-diff", "usage", "codex-demo"].includes(view) && <div className="page-heading">
            <div>
              <div className="eyebrow">{["projects", "connections", "skills"].includes(view) ? "YOUR WORKSPACE" : "PROJECT WORKSPACE"}</div>
              <h1>{titles[view]}</h1>
              <p>{({
                tools: "Everything you need to inspect, configure and manage your work.",
                usage: "Recorded activity and available usage for this project.",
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
                "codex-demo": "Try a real task in a disposable sample project.",
                "saved-work": "Earlier team conversations and their saved plans.",
              } as Partial<Record<View, string>>)[view]}</p>
            </div>
            {view !== "tools" && <button className="button secondary page-tools-link" onClick={() => setView("tools")}><Layers size={14} />All tools</button>}
          </div>}
          {api.transport === "browser-preview" && view !== "conversation" && view !== "usage" && <div className="simulation-notice">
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

          {api.transport === "native" && startup?.phase === "ready" && startup.providerConnections && startup.providerConnections.phase !== "ready" && (
            <p role="status">{startup.providerConnections.detail ?? "Current provider bindings are unavailable. Preserved history and exports remain accessible; new provider input is blocked."}</p>
          )}

          {api.transport === "native" && startup?.phase === "ready" && startup.admission && startup.admission.phase !== "ready" && (
            <p role="status">{startup.admission.error ?? "Execution admission initialization is pending. History is available; inference remains blocked."}</p>
          )}

          {api.transport === "native" && !snapshot && startup?.phase !== "choice" && startup?.phase !== "maintenance" && (
            <button className="button" onClick={() => setStartupPoll(previous => previous + 1)}>Refresh startup status</button>
          )}
          {api.transport === "native" && !snapshot && <details className="startup-maintenance"><summary>Local support report</summary><SupportPanel /></details>}

          {api.transport === "native" && startup?.phase === "choice" && automaticStartup !== "manual" ? (
            <div className="loading-state" role="status"><RefreshCw className="spin" size={22} /><p>Opening your local workspace…</p>
              <button className="button secondary" onClick={() => setStartupPoll(previous => previous + 1)}>Refresh startup status</button>
            </div>
          ) : api.transport === "native" && startup?.phase === "choice" ? (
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
                  <p>{startup.progress ? {
                    unlocking: "Complete any macOS Keychain prompt to unlock encrypted storage.",
                    inspecting: "Checking the encrypted store before opening it.",
                    backingUp: "Creating a recovery backup before upgrading your data.",
                    verifyingBackup: "Authenticating the recovery backup before migration.",
                    openingStore: "Opening the encrypted store.",
                    migrating: "Upgrading your data. The authenticated recovery backup is retained.",
                    recovering: "Checking saved work and recovery records.",
                  }[startup.progress.stage] : "Complete any macOS Keychain prompt to unlock encrypted storage. You can keep this window open or close the app while waiting."}</p>
                  {startup.progress?.cancellationRequested ? <p>Cancellation requested. Waiting for the original startup operation to finish.</p>
                    : startup.progress?.canCancel ? <button className="button" disabled={!offline.canCancelStartup} onClick={() => void cancelStartup()}>Cancel startup</button>
                    : startup.progress && <p>Startup has passed the cancellation boundary. Please wait for it to finish.</p>}
                  {startup.progress?.recoveryPackage && <p>Recovery backup: {startup.progress.recoveryPackage}</p>}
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
              {api.transport === "native" && <>
                <button className="button secondary" onClick={() => setRecoveryRequested(requestRecoveryOnNextLaunch())}>Open recovery on next launch</button>
                {recoveryRequested !== null && <p role="status">{recoveryRequested ? "Quit CodeSwitchOS and reopen it to use offline recovery." : "The recovery preference could not be saved."}</p>}
              </>}
            </div>
          ) : (
            <>
              {view === "tools" && <><WorkspaceTools onNavigate={destination => { if (destination === "context") setContextTarget(null); setView(destination); }} />
                {api.transport === "native" && <details className="advanced-tools-section startup-maintenance"><summary>Advanced startup and recovery</summary>
                  <p>Keep the local database closed on the next launch to access offline backup and recovery.</p>
                  <button className="button secondary" onClick={() => setRecoveryRequested(requestRecoveryOnNextLaunch())}>Open recovery on next launch</button>
                  {recoveryRequested !== null && <p role="status">{recoveryRequested ? "Recovery is selected for the next launch. Quit CodeSwitchOS and reopen it when you are ready." : "The startup preference could not be saved."}</p>}
                  <SigningSetup api={api} browser={false} />
                </details>}
              </>}
              {view === "usage" && <UsageOverview api={api} snapshot={snapshot} />}
              {view === "codex-demo" && <CodexDemo api={demoApi} onBack={() => setView("conversation")} />}
              {view === "skills" && <SkillsHub api={api} projectId={snapshot.project?.id ?? null} projectRevision={snapshot.revision} projectName={snapshot.project?.name ?? "No project selected"} />}
              {view === "projects" && <div className="project-catalog"><Projects
                api={api} snapshot={snapshot} onSnapshot={acceptSnapshot} onOpened={finishProjectOpening}
              /></div>}
              {view === "plan" && (<>
                <nav className="section-nav" aria-label="Plan review sections"><a href="#saved-plan">Saved plan</a><a href="#project-checks">Project checks</a></nav>
                <div id="saved-plan"><ProductionPlan
                  key={`${snapshot.project?.id ?? "no-project"}:${planDraft?.projectId === snapshot.project?.id ? planDraft?.id : "saved"}`}
                  api={api}
                  projectId={snapshot.project?.id ?? null}
                  projectRevision={snapshot.revision}
                  initialDraft={planDraft && planDraft.projectId === snapshot.project?.id ? planDraft : undefined}
                  onOpenWorkspace={() => { setNewChat(false); setConversationVersion(value => value + 1); setView("saved-work"); }}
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
              {(view === "conversation" || conversationMounted) && snapshot.project && <div className="conversation-route" hidden={view !== "conversation"}>
                <IntegratedWorkspace layout={layout.editorLayout} codePercent={layout.codePercent}
                  onLayout={layout.setEditorLayout} onResize={layout.setCodePercent}
                  codeTools={<div className="code-tool-switcher" role="group" aria-label="File tools">
                    <button type="button" aria-pressed={codeTool === "explorer"} onClick={() => setCodeTool(codeTool === "explorer" ? null : "explorer")}><Folder size={14} />Explorer</button>
                    <button type="button" aria-pressed={codeTool === "search"} onClick={() => setCodeTool(codeTool === "search" ? null : "search")}><Search size={14} />Search</button>
                  </div>}
                  code={<div className={`code-workspace-content ${codeTool ? "with-file-tools" : ""}`}>
                    <aside className="code-file-tools" aria-label="Editor files" hidden={!codeTool}>
                      <div hidden={codeTool !== "explorer"}><IdeExplorer workspace={ideWorkspace} active={codeTool === "explorer" && layout.editorLayout !== "chat" && view === "conversation"} /></div>
                      <div hidden={codeTool !== "search"}><IdeSearch workspace={ideWorkspace} /></div>
                    </aside>
                    <IdeWorkbench workspace={ideWorkspace} visible={view === "conversation" && layout.editorLayout !== "chat"} />
                  </div>}
                  conversation={<DirectConversation
                    api={chatApi} exportApi={api} snapshotRevision={snapshot.revision} project={snapshot.project} conversationId={directConversationId} active={view === "conversation" && layout.editorLayout !== "code"}
                    preferredWorkingCopyId={reviewCopy?.projectId === snapshot.project.id ? reviewCopy.copyId
                      : ideWorkspace.workingCopy?.projectId === snapshot.project.id ? ideWorkspace.workingCopy.workingCopyId : undefined}
                    onConversationCreated={acceptCreatedConversation} onCatalog={acceptDirectCatalog}
                    onChooseWorkingCopy={() => openActivity("source-control")}
                    onOpenFile={(path, line) => void openConversationFile(path, line)}
                    onChooseProject={() => navigateWorkbench("projects")} onChanges={copyId=>{if(directProjectId)setReviewCopy({projectId:directProjectId,copyId:copyId??"original"});openActivity("source-control");}}
                    beforeSend={async()=>{if(!directProjectId)return false;if(!ideWorkspace.dirtyCountForProject(directProjectId))return true;return new Promise<boolean>(resolve=>setSnapshotChoice({projectId:directProjectId,resolve}));}}
                    beforeHandoff={async()=>{
                      if(!directProjectId)return false;
                      if(ideWorkspace.dirty&&!await new Promise<boolean>(resolve=>setSnapshotChoice({projectId:directProjectId,handoff:true,resolve})))return false;
                      if(selectedProjectRef.current!==directProjectId)return false;
                      if(!editorLifecycle.current)throw new Error("Editor protection is still connecting. Try again.");
                      return editorLifecycle.current.confirmSaved(()=>ideWorkspace.dirty);
                    }}
                    />} />
              </div>}
              {view === "saved-work" && snapshot.project && <div className="conversation-route"><ConversationWorkspace
                key={`${snapshot.project.id}:${conversationVersion}`}
                api={api} snapshot={snapshot} busy={busy} newChat={newChat} active onAction={perform} onNavigate={navigateWorkbench}
                onOpenAgents={() => openActivity("agents")}
                onRefresh={() => void refresh()}
                onReturnToConversation={() => setNewChat(false)}
                onDraftPlan={draft => {
                  setPlanDraft({ ...draft, id: crypto.randomUUID(), projectId: snapshot.project!.id });
                  setView("plan");
                }}
                onOpenContext={target => { setContextTarget(target); openActivity("context"); }}
              /></div>}
              {(view === "workspace" || (view === "conversation" && !snapshot.project)) && (
                <>
                  {!snapshot.project && (api.transport === "native" || (view === "conversation" && !showProjectSetup)) ? <EmptyConversation actionLabel={api.transport === "native" ? "Open folder" : "Choose project"} choosing={folder.choosing} onChooseProject={() => {
                    if (api.transport === "native") void folder.openFolder(); else setShowProjectSetup(true);
                  }} /> : !snapshot.project ? (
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
      </div>
      {layout.selected && view === "conversation" && <button className="codex-tool-backdrop" aria-label="Close tool drawer" onClick={closeTool} />}
      <aside className="codex-tool-pane" aria-label="Workspace tool" hidden={!layout.selected || view !== "conversation"}
        onKeyDown={event => { if (event.key === "Escape") closeTool(); }}>
        <header className="workbench-sidebar-heading"><strong>{layout.selected ? activityTitles[layout.selected] : "Workspace"}</strong>
          <button className="icon-button" aria-label="Close tool panel" title="Close tool panel" onClick={closeTool}><X size={15} /></button></header>
        {visitedActivities.includes("source-control") && <div className="workbench-tool-panel" hidden={layout.selected !== "source-control"}>
          <div hidden={!!scmDiff}><SourceControl api={api} projectId={snapshot?.project?.id ?? null} projectRevision={snapshot?.revision ?? 0}
            preferredWorkingCopyId={reviewCopy?.projectId===snapshot?.project?.id?reviewCopy?.copyId:undefined}
            onWorkingCopyChange={copyId=>{if(snapshot?.project)setReviewCopy({projectId:snapshot.project.id,copyId});}}
            active={layout.selected === "source-control" && view === "conversation"} onDiff={acceptScmDiff} onStatus={acceptScmStatus} /></div>
          {scmDiff && <section ref={reviewPanel} aria-label="Source Control file review" onKeyDown={event => { if (event.key === "Escape") { event.stopPropagation(); closeScmDiff(); } }}><SourceControlDiff diff={scmDiff} onClose={closeScmDiff} /></section>}
        </div>}
        {snapshot && visitedActivities.some(activity => activity === "agents" || activity === "context") && <div className="workbench-tool-panel workbench-context-panel" hidden={layout.selected !== "agents" && layout.selected !== "context"}>
          {!["saved-work", "workspace", "plan", "context"].includes(view) ? <>
            {layout.selected === "context" && api.transport === "native" && snapshot.project && <button
              type="button" className="button secondary" onClick={() => { setContextTarget(null); openAppPage("context"); }}>
              <Search size={16} aria-hidden />Search saved evidence
            </button>}
            <DevelopmentPanel
              projectId={snapshot.project?.id ?? ""} mode={layout.selected === "context" ? "context" : "tasks"}
              onOpenConversation={selectDirectConversation}
              native={api.transport === "native" && !!snapshot.project} active={layout.selected === "agents" || layout.selected === "context"}
              onUseContext={note => {
                if (!directProjectId || note.projectId !== directProjectId) return;
                const owner = directChatOwner(chatApi, { projectId: directProjectId, conversationId: directConversationId });
                const draft = [owner.snapshot().draft, note.text].filter(Boolean).join("\n\n");
                if (directChatPromptTooLong(draft)) { setError("This note would make the message too long. Shorten the draft before adding it."); return; }
                owner.setDraft(draft); setView("conversation");
                if (layout.editorLayout === "code") layout.setEditorLayout("split");
                if (window.innerWidth < 1100) layout.select(null);
              }} /></> : newChat ? <p className="workbench-panel-note">This new conversation has no agents or shared updates yet.</p>
            : api.transport === "native" ? <><NativeTeamWorkspace api={api} projectId={snapshot.project?.id ?? null} projectRevision={snapshot.revision}
                mode={layout.selected === "context" ? "context" : "workspace"} target={contextTarget}
                onNavigate={setView} onOpenContext={target => { setContextTarget(target); openActivity("context"); }} />
                {layout.selected === "context" && <ImportedHistoryContext api={api} snapshot={snapshot} />}</>
            : layout.selected === "context" ? <ContextPreview api={api} snapshot={snapshot} />
              : <section aria-label="Conversation agents" className="workbench-agent-list">
                <p className="workbench-panel-note">{snapshot.team ? "Preview agents · no model calls" : "No agents are assigned to this conversation yet."}</p>
                {snapshot.team && [snapshot.team.supervisor, ...snapshot.team.workers].map(agent => <article key={agent.id}>
                  <h3>{agent.name}</h3><span>{providerName(agent.provider)} · {agent.status}</span><p>{agent.currentTask}</p>
                </article>)}
              </section>}
        </div>}
        {visitedActivities.includes("connections") && snapshot && <div className="workbench-tool-panel workbench-connections-panel" hidden={layout.selected !== "connections"}>
          <Connections api={api} readiness={readiness} error={readinessError} onRefresh={() => void refreshReadiness()} browser={api.transport === "browser-preview"} />
        </div>}
        {visitedActivities.includes("extensions") && <div className="workbench-tool-panel" hidden={layout.selected !== "extensions"}><ExtensionsPanel native={api.transport === "native"} workspace={ideWorkspace} /></div>}
        {layout.selected === "settings" && <section className="workbench-tool-panel workbench-settings" aria-label="Workbench settings">
          <AppearanceSettings nativeError={nativeAppearanceError} />
          {api.transport === "native" && snapshot && <ReleaseIdentityPanel />}
          {api.transport === "native" && snapshot && <SupportPanel />}
          <h3>Workspace</h3><p>Choose a tool without losing your conversation draft.</p>
          <button className="nav-item" onClick={() => openAppPage("usage")}><BarChart3 size={16} />Usage</button>
          <button className="nav-item" onClick={() => openAppPage("skills")}><BookOpen size={16} />Skills Hub</button>
          <button className="nav-item" onClick={() => openAppPage("tools")}><Layers size={16} />Workspace tools</button>
          {api.transport === "native" && <button className="nav-item" onClick={openCodexDemo}><Play size={16} />Codex demo</button>}
          <details><summary>Advanced</summary><button className="nav-item" onClick={() => openAppPage("saved-work")}><BookOpen size={16} />Saved team history</button></details>
          <h3>Layout</h3><p>Drag panel edges or focus an edge and use the arrow keys to resize. Layout is saved on this device.</p>
          <button className="button secondary" onClick={layout.reset}>Reset panel layout</button>
        </section>}
        <PanelResizeHandle label="Tool panel width" width={layout.reviewWidth} min={300} max={680} reverse onResize={width => layout.resize("review", width)} />
      </aside>
      {projectPickerOpen && snapshot && <ProjectPicker api={api} snapshot={snapshot} onSnapshot={acceptSnapshot}
        onOpened={finishProjectOpening} onClose={() => setProjectPickerOpen(false)}
        onManage={() => { setProjectPickerOpen(false); setView("projects"); }} />}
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
