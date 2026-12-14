import { originalProfileAuthorization, profileAuthorizationRequest } from "./direct-chat-profile-consent";
import { RecallManifestView } from "./RecallManifestView";
import { ConversationRecall } from "./ConversationRecall";
import type { ChatExportApi } from "@codeswitchos/shared";
import { CheckpointArchiveExport } from "./ChatArchiveExport";
import { Fragment, useEffect, useLayoutEffect, useMemo, useRef, useSyncExternalStore, useState, type FormEvent } from "react";
import { ArrowUp, ChevronDown, FileCode2, Folder, Laptop, MessageSquare, MoreHorizontal, RefreshCw, Square, Terminal } from "lucide-react";
import type { ChatModelCatalog, ChatProvider, DirectChatApi, DirectChatPhase, DirectChatSummary, DirectChatTurn, DirectRequest, DirectRequestReply } from "./direct-chat-api";
import { directChatOwner, directChatActiveTurn, directChatLatestTurn, directChatCanReply, directChatConversationId, directChatOperationBlocked, directChatStopTarget, directChatStopRequested, directChatPromptTooLong, directChatTurnRunning, sameChatSettings } from "./direct-chat-owner";
import "./DirectConversation.css";
import { ConversationMarkdown } from "./ConversationMarkdown";
import { useDirectHistory } from "./direct-chat-history";
import { ConversationSkills } from "./ConversationSkills";
import { ConversationContinuation } from "./ConversationContinuation";
import { ContinuationCheckpointEvidence } from "./ContinuationCheckpointEvidence";
import { ConversationFailover } from "./ConversationFailover";
import { ModelPicker } from "./ModelPicker";
import { ClaudeSignIn } from "./ClaudeSignIn";
import { CodexSignIn } from "./CodexSignIn";
import { getClaudeAuthenticationGeneration, isClaudeAuthenticationBlocked, useClaudeAuthenticationBlocked } from "./claude-login-state";
import { DirectAsyncQuestionCard } from "./DirectAsyncQuestionCard";
import type { DirectQuestionEvidenceGroup } from "./direct-async-question-api";
import { questionEvidenceKey, useDirectQuestionHistory } from "./use-direct-question-history";

interface Props {
  api: DirectChatApi;
  exportApi?: Partial<ChatExportApi> & { transport: string };
  snapshotRevision?: number;
  project: { id: string; name: string; rootPath?: string } | null;
  conversationId: string | null;
  active?: boolean;
  onConversationCreated: (id: string) => void;
  onCatalog?: (conversations: DirectChatSummary[]) => void;
  onChooseProject: () => void;
  onChooseWorkingCopy?: () => void;
  onOpenFile?: (path: string, line?: number) => void;
  onChanges?: (workingCopyId?: string) => void;
  beforeSend?: () => Promise<boolean>;
  beforeHandoff?: () => Promise<boolean>;
  preferredWorkingCopyId?:string|null;
  writeBlockReason?: string;
}
const phaseLabel: Record<DirectChatPhase, string> = { queued: "Queued for an available agent slot…", preparing: "Starting…", running: "Working…", completed: "Finished",
  failed: "Could not finish", stopping: "Stopping…", stopped: "Stopped", interrupted: "Interrupted" };


function RequestCard({ request, busy, onReply }: { request: DirectRequest; busy: boolean; onReply: (reply: DirectRequestReply) => void }) {
  const [answers, setAnswers] = useState<Record<string, string>>({});
  const awaiting = request.state === "awaiting";
  const questions = request.kind === "questions" || request.kind === "enrollment";
  const title = request.kind === "questions" ? "Your input is needed"
    : request.kind === "enrollment" ? "Set app attempt limits"
    : request.kind === "spending" ? "Approve this turn’s usage"
    : request.kind === "profileAuthorization" ? "Authorize a provider for this project"
    : "Permission requested";
  const approvalLabel = request.kind === "profileAuthorization" ? "Authorize this provider profile"
    : request.kind === "spending" ? "Approve this turn" : "Allow once";
  return <section className="dc-request" aria-label={request.kind === "questions" ? "Agent question" : title}>
    <h3>{title}</h3>
    {request.kind !== "questions" && <pre>{request.text}</pre>}
    {request.questions.map(question => <fieldset key={question.id} disabled={busy || !awaiting}>
      <legend>{question.question}</legend>
      {question.options?.map(option => <label className="dc-answer-option" key={option.label}><input type="radio" name={`answer-${request.id}-${question.id}`} checked={answers[question.id] === option.label} onChange={() => setAnswers(old => ({ ...old, [question.id]: option.label }))} />
        <span>{option.label}<small>{option.description}</small></span></label>)}
      {(question.isOther || !question.options?.length) && <label className="dc-answer-text">{question.options?.length ? "Or write an answer" : "Your answer"}<input value={answers[question.id] ?? ""} maxLength={4000} onChange={e => setAnswers(old => ({ ...old, [question.id]: e.target.value }))} /></label>}
    </fieldset>)}
    {awaiting ? <div className="dc-request-actions">{questions
      ? <button type="button" disabled={busy || request.questions.some(q => !answers[q.id]?.trim())} onClick={() => onReply({ kind: "questions", answers })}>{request.kind === "enrollment" ? "Confirm limits and enable coding" : "Send answer"}</button>
      : <><button type="button" disabled={busy} onClick={() => onReply({ kind: "approval", decision: "decline" })}>Decline</button><button type="button" disabled={busy} onClick={() => onReply({ kind: "approval", decision: "approveOnce" })}>{approvalLabel}</button></>}
    </div> : <p role="status">{request.state === "resolved" ? "Resolved" : request.state === "expired" ? "This request is no longer active." : "Answer recorded. Waiting for the provider…"}</p>}
  </section>;
}

function Turn({ turn, provider, busy, repliesDisabled, onReply, onChanges, onOpenFile, savedQuestions, savedQuestionsDisabled, onStageQuestion }: {
  turn: DirectChatTurn; provider: string; busy: boolean; repliesDisabled: boolean;
  onReply: (turnId: string, requestId: string, reply: DirectRequestReply) => void;
  onChanges?: () => void; onOpenFile?: (path: string, line?: number) => void;
  savedQuestions?: Map<number, DirectQuestionEvidenceGroup[]>;
  savedQuestionsDisabled: boolean;
  onStageQuestion: (group: DirectQuestionEvidenceGroup, answers: string[]) => Promise<boolean>;
}) {
  const activity = turn.events.filter(event => event.kind !== "message");
  const messages = turn.events.filter(event => event.kind === "message");
  const running = directChatTurnRunning(turn);
  const questionDisabled = savedQuestionsDisabled || !!turn.error || ["failed", "interrupted"].includes(turn.phase)
    || !!turn.requests?.some(request => request.state === "awaiting");
  return <section className="dc-turn" aria-label="Conversation turn">
    <article className="dc-user-message" aria-label="Your message"><div className="dc-user-text">{turn.prompt}</div></article>
    <div className="dc-assistant-message">
      <div className="dc-assistant-label"><span className={running ? "dc-live-dot" : "dc-agent-mark"} />{provider}</div>
      {messages.map(event => <Fragment key={event.sequence}>
        <ConversationMarkdown text={event.text} onOpenFile={onOpenFile} />
        {savedQuestions?.get(event.sequence)?.map(group => <DirectAsyncQuestionCard key={questionEvidenceKey(group)}
          group={group} disabled={questionDisabled} onStageAnswer={answers => onStageQuestion(group, answers)} />)}
      </Fragment>)}
      {running && <p className="dc-progress" role="status">{phaseLabel[turn.phase]}</p>}
      {!running && !messages.length && !turn.error && <p className="dc-progress">{phaseLabel[turn.phase]}{turn.phase === "completed" ? " without a text response." : "."}</p>}
      {!!activity.length && <details className="dc-activity"><summary><ChevronDown size={14} aria-hidden />{running ? "View activity" : "Activity"}<span>{activity.length}</span></summary>
        <div>{activity.map(event => <article key={event.sequence} className={`dc-activity-item dc-activity-${event.kind}`}>
          <span>{event.kind === "command" ? <Terminal size={14} aria-hidden /> : event.kind === "file" ? <FileCode2 size={14} aria-hidden /> : <span className="dc-activity-dot" />}</span>
          <pre>{event.text}</pre>
        </article>)}</div>
      </details>}
      {turn.requests?.map(request => <RequestCard key={request.id} request={request} busy={busy || repliesDisabled} onReply={reply => onReply(turn.id, request.id, reply)} />)}
      {turn.recallManifest && <RecallManifestView manifest={turn.recallManifest} />}
      {turn.error && <p className="dc-error" role="alert">{turn.error}</p>}
      <div className="dc-turn-footer">{turn.skillDelivery&&<span title={`Instruction receipt: ${turn.skillDelivery.instructionSha256}`}>Skill: {turn.skillDelivery.reference.name} · {turn.skillDelivery.state}</span>}{!running && ["stopped", "interrupted"].includes(turn.phase) && <span>{phaseLabel[turn.phase]}</span>}
        {turn.effectiveModel && <span title="Provider-reported model">{turn.effectiveModel}{turn.effectiveEffort ? ` · ${turn.effectiveEffort}` : ""}</span>}
        {turn.usage ? <details className="dc-usage"><summary title={`${turn.usage.inputTokens.toLocaleString()} input · ${turn.usage.cachedInputTokens.toLocaleString()} cached input · ${turn.usage.outputTokens.toLocaleString()} output`}>
          {(turn.usage.inputTokens + turn.usage.outputTokens).toLocaleString()} tokens</summary><dl aria-label="Turn token usage">
            <div><dt>Input</dt><dd>{turn.usage.inputTokens.toLocaleString()}</dd></div><div><dt>Cached input</dt><dd>{turn.usage.cachedInputTokens.toLocaleString()}</dd></div><div><dt>Output</dt><dd>{turn.usage.outputTokens.toLocaleString()}</dd></div>
          </dl></details> : !running && <span>Usage unavailable</span>}
        {onChanges && !running && turn.events.some(event => event.kind === "file") && <button type="button" className="dc-review" onClick={onChanges}>Review changes</button>}
      </div>
    </div>
  </section>;
}

export function DirectConversation({ api, exportApi, snapshotRevision = 0, project, conversationId, active = true, onConversationCreated, onCatalog, onChooseProject, onChanges, beforeSend, beforeHandoff, writeBlockReason, preferredWorkingCopyId, onChooseWorkingCopy, onOpenFile }: Props) {
  const owner = useMemo(() => directChatOwner(api, { projectId: project?.id ?? "", conversationId }), [api, project?.id, conversationId]);
  const currentOwner = useRef({ owner, active, preferredWorkingCopyId });
  currentOwner.current = { owner, active, preferredWorkingCopyId };
  const [checkingFiles, setCheckingFiles] = useState(false);
  const { preparation, historyObservation, value, draft, busy, stopPending, error, uncertain, pending, provider, parallelEnabled, selectedSkill, recall, settings } = useSyncExternalStore(owner.subscribe, owner.snapshot, owner.snapshot);
  const providerLabel = provider === "claude" ? "Claude Code" : "Codex";
  const authBlocked = useClaudeAuthenticationBlocked(provider === "claude" && value?.runtimeAvailable ? api.claudeLogin : undefined);
  const conversation = value?.conversation;
  const history = useDirectHistory(api, value, active, historyObservation);
  const visibleTurns = history.page?.turns ?? conversation?.turns ?? [];
  const runningTurn = directChatActiveTurn(value);
  const operationBlocked = directChatOperationBlocked(value);
  const stopTarget = directChatStopTarget(value);
  const stopRequested = directChatStopRequested(value);
  const recoveryRequired = operationBlocked && (!directChatTurnRunning(runningTurn)
    || (value?.viewState?.version === 2 && (value.viewState.history.state === "recoveryRequired" || value.viewState.latest.state === "recoveryRequired")));
  const latestTurn = directChatLatestTurn(value);
  const separateTurn = runningTurn ?? latestTurn;
  const latestSettled = latestTurn && !directChatTurnRunning(latestTurn) ? `${latestTurn.id}:${latestTurn.phase}` : null;
  const questionHistory = useDirectQuestionHistory({ api, projectId: project?.id ?? null, conversationId: conversation?.id ?? null,
    active, accessAvailable: provider === "codex" && !!conversation && conversation.projectId === project?.id && (!conversationId || conversation.id === conversationId) && !error && !value?.error,
    latestSettled });
  const questionTargetTexts = useMemo(() => new Map<string, string>(), [owner]);
  const questionsByTurn = useMemo(() => {
    const index = new Map<string, Map<number, DirectQuestionEvidenceGroup[]>>();
    const turns = new Map(conversation?.turns.map(turn => [turn.id, turn]));
    for (const group of questionHistory.groups) {
      const turn = turns.get(group.turnId);
      if (!turn || turn.commandId !== group.originatingRequestId) continue;
      const message = turn.events.find(event => event.kind === "message" && event.sequence === group.messageSequence);
      const originalText = questionTargetTexts.get(questionEvidenceKey(group));
      if (!message || (originalText !== undefined && message.text !== originalText)) continue;
      let messages = index.get(group.turnId);
      if (!messages) { messages = new Map(); index.set(group.turnId, messages); }
      const groups = messages.get(group.messageSequence) ?? [];
      messages.set(group.messageSequence, [...groups, group]);
    }
    return index;
  }, [conversation, questionHistory.groups, questionTargetTexts]);
  useLayoutEffect(() => {
    const next = new Map<string, string>();
    let changed = false;
    for (const group of questionHistory.groups) {
      const key = questionEvidenceKey(group);
      const turn = conversation?.turns.find(turn => turn.id === group.turnId && turn.commandId === group.originatingRequestId);
      const message = turn?.events.find(event => event.kind === "message" && event.sequence === group.messageSequence);
      if (questionTargetTexts.has(key) && questionTargetTexts.get(key) !== message?.text) changed = true;
      if (message) next.set(key, message.text);
    }
    questionTargetTexts.clear();
    if (changed) questionHistory.invalidate();
    else for (const [key, text] of next) questionTargetTexts.set(key, text);
  }, [conversation, questionHistory.groups, questionTargetTexts]);
  const transcript = useRef<HTMLDivElement>(null);
  const input = useRef<HTMLTextAreaElement>(null);
  const followBottom = useRef(true);
  const options = useRef<HTMLDetailsElement>(null);
  const [modelRefresh, setModelRefresh] = useState(0);
  const requestedModelRefresh = useRef(0);
  const [modelState, setModelState] = useState<{ provider: ChatProvider; catalog: ChatModelCatalog | null; loading: boolean; error: string | null }>({ provider, catalog: null, loading: false, error: null });
  const callbacks = useRef({ onConversationCreated, onCatalog });
  callbacks.current = { onConversationCreated, onCatalog };
  useEffect(() => {
    if (!active) return;
    followBottom.current = owner.viewState.followBottom;
    if (transcript.current) transcript.current.scrollTop = owner.viewState.scrollTop;
  }, [owner, active]);
  useEffect(() => {
    if (!active) { if (options.current) options.current.open = false; return; }
    const close = (event: PointerEvent) => { if (options.current && !options.current.contains(event.target as Node)) options.current.open = false; };
    document.addEventListener("pointerdown", close);
    return () => document.removeEventListener("pointerdown", close);
  }, [active]);
  useEffect(() => {
    let current = true;
    if (!active || !project || !value?.runtimeAvailable || !value.signedIn || !api.models) {
      setModelState({ provider, catalog: null, loading: false, error: null });
      return;
    }
    setModelState({ provider, catalog: null, loading: true, error: null });
    const refresh = requestedModelRefresh.current !== modelRefresh;
    requestedModelRefresh.current = modelRefresh;
    void api.models({ provider, ...(refresh ? { refresh: true } : {}) }).then(catalog => {
      if (current) setModelState({ provider, catalog: catalog.provider === provider ? catalog : null, loading: false,
        error: catalog.provider === provider ? catalog.unavailableReason : "The model catalogue belongs to another provider. Refresh models to try again." });
    }).catch(() => { if (current) setModelState({ provider, catalog: null, loading: false, error: "Could not load models. Provider default remains available." }); });
    return () => { current = false; };
  }, [api, provider, active, project?.id, value?.runtimeAvailable, value?.signedIn, value?.runtimeVersion, modelRefresh]);
  useEffect(() => { if (active && project) void owner.refresh(); }, [owner, active, project?.id]);
  useEffect(() => {
    if (!active || (!operationBlocked && !uncertain)) return;
    const timer = window.setInterval(() => { void owner.refresh(); }, 1200);
    return () => window.clearInterval(timer);
  }, [owner, active, operationBlocked, uncertain]);
  useEffect(() => { if (value) callbacks.current.onCatalog?.(value.conversations); }, [value]);
  useEffect(() => {
    if (conversation && conversation.id !== conversationId) callbacks.current.onConversationCreated(conversation.id);
  }, [conversation?.id, conversationId]);
  useEffect(() => {
    if (active && transcript.current) {
      if (history.page) transcript.current.scrollTop = 0;
      else if (followBottom.current) transcript.current.scrollTop = transcript.current.scrollHeight;
    }
  }, [conversation, runningTurn, pending, active, history.page]);
  useEffect(() => {
    if (input.current) { input.current.style.height = "auto"; input.current.style.height = `${Math.min(input.current.scrollHeight, 180)}px`; }
  }, [draft]);
  const catalog = modelState.provider === provider ? modelState.catalog : null;
  const model = settings.model ? catalog?.models.find(item => item.id === settings.model) : catalog?.models.find(item => item.isDefault);
  const settingsUnavailable = !!((settings.model && !model) || (settings.effort && !model?.efforts.includes(settings.effort)));
  const controlsDisabled = busy || checkingFiles || !!pending || operationBlocked || uncertain;
  const executionControlsDisabled = controlsDisabled || authBlocked;
  const connectionView = useMemo(() => ({}), [owner, active, provider, preferredWorkingCopyId]);
  const currentConnectionView = useRef<object | null>(connectionView);
  useLayoutEffect(() => {
    currentConnectionView.current = connectionView;
    return () => { currentConnectionView.current = null; };
  }, [connectionView]);
  const [reauthView, setReauthView] = useState<object | null>(null);
  const refreshConnection = async () => {
    if (currentConnectionView.current !== connectionView || !active || currentOwner.current.owner !== owner
      || owner.snapshot().provider !== provider) return false;
    setModelRefresh(n => n + 1);
    await owner.refreshConnection();
    return currentConnectionView.current === connectionView && active && currentOwner.current.owner === owner
      && owner.snapshot().provider === provider && !!owner.snapshot().value && !owner.snapshot().error;
  };
  const questionNeedsAttention = !!error || !!value?.error || latestTurn?.phase === "failed" || latestTurn?.phase === "interrupted"
    || !!latestTurn?.error || !!latestTurn?.requests?.some(request => ["awaiting", "answered", "writing", "written"].includes(request.state));
  const savedQuestionsDisabled = !active || executionControlsDisabled || questionNeedsAttention || !!writeBlockReason || !!questionHistory.error || questionHistory.busy
    || !value?.runtimeAvailable || !value.signedIn || !api.readAsyncQuestion;
  // A unique epoch for every view/eligibility transition prevents A→B→A from
  // reviving a completion captured before navigation or a writer/file gate.
  const questionView = useMemo(() => ({}), [owner, active, preferredWorkingCopyId, writeBlockReason, checkingFiles,
    savedQuestionsDisabled, conversation?.workingCopy?.workingCopyId, conversation?.workingCopy?.rootGeneration]);
  const liveQuestionView = useRef<object | null>(null);
  useLayoutEffect(() => {
    liveQuestionView.current = questionView;
    return () => { liveQuestionView.current = null; };
  }, [questionView]);
  const stageQuestion = async (group: DirectQuestionEvidenceGroup, answers: string[]) => {
    const accepted = await owner.stageQuestionAnswer(group, answers,
      () => liveQuestionView.current === questionView && !savedQuestionsDisabled && questionHistory.isCurrent(group));
    // A false result can mean the exact evidence is no longer accessible. The
    // boolean contract deliberately reveals no access details: discard these
    // controls and require a fresh explicit read, without clearing a newer view.
    if (!accepted && liveQuestionView.current === questionView) questionHistory.invalidate();
    return accepted;
  };
  const tooLong = directChatPromptTooLong(draft);
  const canSend = !!project && !!value?.runtimeAvailable && value.signedIn && !value.error && !!draft.trim() && !busy && !checkingFiles && !operationBlocked && !uncertain && !pending && !tooLong && !writeBlockReason && !settingsUnavailable && !authBlocked;
  const send = async (event?: FormEvent) => {
    event?.preventDefault(); if (!canSend || (provider === "claude" && isClaudeAuthenticationBlocked(api.claudeLogin))) return;
    const authenticationGeneration = getClaudeAuthenticationGeneration(provider === "claude" ? api.claudeLogin : undefined);
    if (beforeSend) {
      setCheckingFiles(true);
      try { if (!await beforeSend()) return; }
      catch { return; }
      finally { setCheckingFiles(false); }
      if (currentOwner.current.owner !== owner || !currentOwner.current.active || owner.snapshot().draft !== draft || owner.snapshot().provider !== provider || owner.snapshot().selectedSkill !== selectedSkill || owner.snapshot().recall !== recall || owner.snapshot().parallelEnabled !== parallelEnabled || !sameChatSettings(owner.snapshot().settings, settings) || (!conversation&&currentOwner.current.preferredWorkingCopyId!==preferredWorkingCopyId)) return;
    }
    if (provider === "claude" && (isClaudeAuthenticationBlocked(api.claudeLogin)
      || getClaudeAuthenticationGeneration(api.claudeLogin) !== authenticationGeneration)) return;
    followBottom.current = true; await owner.send(preferredWorkingCopyId);
  };
  const showLogin = !!project && !!value?.runtimeAvailable && (!value.signedIn || reauthView === connectionView || authBlocked);
  const showClaudeLogin = showLogin && provider === "claude" && !!api.claudeLogin;
  const showCodexLogin = showLogin && provider === "codex" && !!api.codexLogin;
  const hasLoginControls = showClaudeLogin || showCodexLogin;
  const connection = !project ? "Choose a project to begin" : !value ? `Connecting to ${providerLabel}…` : !value.runtimeAvailable ? `${providerLabel} is unavailable`
    : !value.signedIn ? provider === "claude" && api.claudeLogin ? "Sign in with Claude to start coding" : provider === "codex" && api.codexLogin ? "Sign in with Codex to start coding" : `Sign in with ${provider === "claude" ? "claude auth login" : "codex login"}, then refresh` : `Uses your ${providerLabel} account`;
  const profileConsent = originalProfileAuthorization(value);
  const empty = !profileConsent && !visibleTurns.length && !separateTurn && !pending && !conversation?.legacyHistory && !operationBlocked;
  const workingCopyId=conversation?.workingCopy?.workingCopyId??(conversation?"original":pending?.workingCopyId??preferredWorkingCopyId??"original");
  const workingCopyLabel=workingCopyId==="original"?"Local":workingCopyId.startsWith("agent:")?"Isolated copy":"Linked worktree";
  return <section className="direct-conversation" aria-label="Project conversation">
    <div className={`dc-transcript ${empty ? "dc-transcript-empty" : ""}`} ref={transcript} aria-label="Conversation history"
      onScroll={() => { const node = transcript.current; if (node) { followBottom.current = node.scrollHeight - node.scrollTop - node.clientHeight < 80; owner.viewState = { scrollTop: node.scrollTop, followBottom: followBottom.current }; } }}>
      
      {conversation?.checkpoint&&<><p className="dc-checkpoint-note">Continued from {conversation.checkpoint.sourceProvider==="claude"?"Claude Code":"Codex"} using a saved reference checkpoint.</p>
        <ContinuationCheckpointEvidence api={api} observationGeneration={historyObservation.generation}
          enabled={active && historyObservation.valid && value?.viewState?.version === 2 && value.viewState.history.state === "available"}
          request={conversation.checkpoint.commandId && project?.id === conversation.projectId ? {projectId:project.id,conversationId:conversation.id,
            checkpointCommandId:conversation.checkpoint.commandId,expectedDigest:conversation.checkpoint.digest} : null} /></>}
      {exportApi && project && conversation?.checkpoint && <CheckpointArchiveExport api={exportApi} projectId={project.id} snapshotRevision={snapshotRevision}
        observationGeneration={historyObservation.generation}
        enabled={active && historyObservation.valid && value?.viewState?.version === 2 && value.viewState.history.state === "available"}
        checkpoint={conversation?.checkpoint?.commandId && conversation.projectId === project.id ? { conversationId: conversation.id,
          checkpointCommandId: conversation.checkpoint.commandId, expectedDigest: conversation.checkpoint.digest } : null} />}
      {empty ? <div className="dc-welcome"><MessageSquare size={36} strokeWidth={1.25} aria-hidden />
        <h1>{project ? <>What should we work on in <button className="dc-project-title" onClick={onChooseProject}>{project.name}</button>?</> : "What should we build?"}</h1>
        <p>Ask a question, fix a bug, or build something new.</p>
      </div> : <div className="dc-messages">
        {(history.canLoadOlder || history.page || history.error) && <nav className="dc-history-navigation" aria-label="Conversation history pages">
          {history.canLoadOlder && <button type="button" className="dc-review" disabled={history.busy} onClick={() => { followBottom.current = false; void history.older(); }}>{history.busy ? "Loading messages…" : "Older messages"}</button>}
          {(history.page || history.error || history.busy) && <button type="button" className="dc-review" onClick={() => { followBottom.current = true; history.latest(); }}>Back to latest</button>}
        </nav>}
        {history.error && <p className="dc-error" role="alert">{history.error}</p>}
        {profileConsent && <section aria-label="Original provider authorization">
          {profileConsent.state === "pending" ? <RequestCard request={profileAuthorizationRequest(profileConsent)} busy={busy || stopPending || directChatStopRequested(value) || !!history.page || authBlocked}
            onReply={reply => void owner.replyProfileAuthorization(reply)} />
            : <p role="status">{profileConsent.state === "queued" ? "Your provider decision is being applied to this message."
              : profileConsent.state === "applied" ? "Your provider-profile approval was saved."
              : profileConsent.state === "declined" ? "Provider authorization was declined. The original message is stopping."
              : "The original provider decision needs recovery. Refresh this message."}</p>}
        </section>}
        {conversation?.legacyHistory&&<section className="dc-turn" aria-label="Imported conversation history"><article className="dc-user-message"><small>Imported objective</small><div className="dc-user-text">{conversation.legacyHistory.objective}</div></article><p className="dc-progress">Your saved objective is available as context. Send a message to continue with Codex.</p>{!!conversation.legacyHistory.historicalTasks.length&&<details className="dc-activity"><summary>Previous task references</summary><ul>{conversation.legacyHistory.historicalTasks.map(task=><li key={task.taskId}>{task.title}</li>)}</ul></details>}</section>}{visibleTurns.map(turn => <Turn key={turn.id} turn={turn} provider={providerLabel} busy={busy || authBlocked} onOpenFile={onOpenFile} onReply={(turnId, requestId, reply) => { if (provider !== "claude" || !isClaudeAuthenticationBlocked(api.claudeLogin)) void owner.reply(turnId, requestId, reply); }} onChanges={onChanges ? () => onChanges(conversation?.workingCopy?.workingCopyId ?? "original") : undefined}
        repliesDisabled={!!history.page || !directChatCanReply(value, turn.id)} savedQuestions={questionsByTurn.get(turn.id)} savedQuestionsDisabled={!!history.page || savedQuestionsDisabled} onStageQuestion={stageQuestion} />)}
        {separateTurn && !visibleTurns.some(turn => turn.id === separateTurn.id) &&
          <section aria-label={runningTurn ? "Current response" : "Latest response"}><Turn turn={separateTurn} provider={providerLabel} busy={busy || authBlocked} onOpenFile={onOpenFile}
            onReply={(turnId, requestId, reply) => { if (provider !== "claude" || !isClaudeAuthenticationBlocked(api.claudeLogin)) void owner.reply(turnId, requestId, reply); }}
            onChanges={onChanges && conversation ? () => onChanges(conversation?.workingCopy?.workingCopyId ?? "original") : undefined}
            repliesDisabled={!directChatCanReply(value, separateTurn.id)} savedQuestionsDisabled={true} onStageQuestion={stageQuestion} /></section>}
        {pending && <section className="dc-turn"><article className="dc-user-message" aria-label="Your pending message"><div className="dc-user-text">{pending.prompt}</div></article>
          <p className="dc-progress" role="status">{uncertain ? "Recovering your message…" : "Sending…"}</p></section>}
      </div>}
      {questionHistory.enabled && <div className="dc-question-history" aria-label="Saved question history">
        {preparation && <section className="dc-turn" aria-label="Original message preparation">
          <p role="status">{preparation.stopping ? "Stopping message preparation…" : preparation.ready ? "Your original message is ready to send." : "Preparing your original message…"}</p>
          <button type="button" disabled={busy || stopPending} onClick={() => void owner.refresh()}>Check preparation</button>
          {preparation.ready && <button type="button" disabled={busy || stopPending || checkingFiles || !!writeBlockReason || authBlocked} onClick={async () => {
            if (beforeSend) { setCheckingFiles(true); try { if (!await beforeSend()) return; } finally { setCheckingFiles(false); } }
            await owner.continuePreparation();
          }}>Continue prepared message</button>}
          <button type="button" disabled={stopPending || preparation.stopping} onClick={() => void owner.stopPreparation()}>Stop preparation</button>
        </section>}
        {questionHistory.busy && <p className="dc-progress" role="status">Reading saved questions…</p>}
        {questionHistory.error && <p className="dc-error" role="alert">{questionHistory.error}</p>}
        {questionHistory.unavailableCount > 0 && <p className="dc-progress">Some saved messages could not be checked for questions.</p>}
        {questionHistory.limited && <p className="dc-progress">Saved question cards reached this view’s limit of 256. Other messages remain available as text; additional question cards are not loaded.</p>}
        {questionHistory.hasMore && <><p className="dc-progress">More saved messages remain to be checked.</p>
          <button type="button" className="dc-refresh" disabled={questionHistory.busy} onClick={questionHistory.loadMore}>Load more saved questions</button></>}
        <button type="button" className="dc-refresh" disabled={questionHistory.busy} onClick={questionHistory.refresh}>Refresh saved questions</button>
      </div>}
    </div>
    <div className="dc-composer-wrap"><div className="dc-composer-width">
      {writeBlockReason && <p className="dc-connection-error" role="status">{writeBlockReason}</p>}
      {recoveryRequired && <p className="dc-connection-error" role="status">The original operation requires recovery. New messages remain blocked while its status is checked.</p>}
      {showClaudeLogin && api.claudeLogin && <ClaudeSignIn key={`${project?.id}:${conversationId ?? "new"}:${preferredWorkingCopyId ?? "original"}`} api={api.claudeLogin} active={active} disabled={controlsDisabled} reauthenticate={reauthView === connectionView} onCompleted={() => {}} onConnectionChanged={refreshConnection} />}
      {showCodexLogin && api.codexLogin && <CodexSignIn key={`${project?.id}:${conversationId ?? "new"}:${preferredWorkingCopyId ?? "original"}`} api={api.codexLogin} active={active} disabled={controlsDisabled} onConnectionChanged={() => { void refreshConnection(); }} />}
      {tooLong ? <div className="dc-connection-error" role="alert">This message is too long. Shorten it before sending.</div>
        : (error || value?.error) && <div className="dc-connection-error" role="alert"><p>{error || value?.error}</p>{!hasLoginControls && <button type="button" className="dc-reconnect" disabled={busy && !profileConsent} onClick={() => void owner.refresh()}>Refresh</button>}</div>}
      {settingsUnavailable && value?.signedIn && <p className="dc-model-warning" role="status">{modelState.loading ? "Checking the selected model…" : "The saved model or effort is unavailable. Open the model picker to choose Provider default or refresh models."}</p>}
      <div className="dc-composer-shell">
      {project && <ConversationRecall key={`${project.id}:${provider}`} api={api} projectId={project.id} value={recall} disabled={executionControlsDisabled} onChange={owner.setRecall} />}
      <form className="dc-composer" onSubmit={send}>
        <textarea ref={input} aria-label={`Message ${providerLabel}`} placeholder={conversation ? "Ask a follow-up…" : `Ask ${providerLabel} to do anything…`} value={draft}
          disabled={!project} maxLength={32_000} rows={2} onChange={event => owner.setDraft(event.target.value)}
          onKeyDown={event => { if (event.key === "Enter" && !event.shiftKey && !event.nativeEvent.isComposing) { event.preventDefault(); send(); } }} />
        <div className="dc-composer-toolbar">
          <details ref={options} className="dc-options" onKeyDown={event => { if (event.key === "Escape" && options.current) { options.current.open = false; options.current.querySelector("summary")?.focus(); event.stopPropagation(); } }}>
            <summary aria-label="Conversation options" title="Conversation options"><MoreHorizontal size={19} aria-hidden /></summary>
            <div className="dc-options-menu">
              <label className="dc-parallel-choice" title="Allow optional task delegation. Workers inherit this message’s provider and model settings."><input type="checkbox" checked={parallelEnabled} disabled={executionControlsDisabled} onChange={e => owner.setParallelEnabled(e.target.checked)} />Parallel agents</label>
              {project&&<ConversationFailover key={project.id} api={api} projectId={project.id} policy={value?.failoverPolicy} disabled={executionControlsDisabled} onChanged={()=>void owner.refresh()} />}
              {project&&<ConversationSkills key={`${project.id}:${provider}`} api={api} projectId={project.id} provider={provider} value={selectedSkill} disabled={executionControlsDisabled} onChange={owner.setSkill}/>}
              <details className="dc-provider"><summary>Connection<ChevronDown size={12} aria-hidden /></summary><div><strong>{providerLabel}</strong><p>{connection}</p>{value?.runtimeVersion && <small>{value.runtimeVersion}</small>}{value?.capabilities?.detail && <p>{value.capabilities.detail}</p>}
                {project && provider === "claude" && api.claudeLogin && value?.runtimeAvailable && value.signedIn && <button type="button" disabled={controlsDisabled || (authBlocked && reauthView === connectionView)} onClick={() => setReauthView(reauthView === connectionView ? null : connectionView)}>{reauthView === connectionView ? "Hide sign-in" : "Sign in again"}</button>}
              </div></details>
      {project&&conversation&&(!!conversation.turns.length||!!conversation.legacyHistory)&&<ConversationContinuation key={`${project.id}:${conversation.id}`} api={api} projectId={project.id} conversationId={conversation.id} provider={provider} disabled={executionControlsDisabled} beforeHandoff={beforeHandoff} onCreated={next=>{
        if(currentOwner.current.owner!==owner||!currentOwner.current.active||!next.conversation)return;
        directChatOwner(api,{projectId:project.id,conversationId:next.conversation.id}).adopt(next);
        callbacks.current.onCatalog?.(next.conversations);callbacks.current.onConversationCreated(next.conversation.id);
      }}/>}
              <button type="button" className="dc-refresh" aria-label="Refresh conversation" disabled={(busy && !profileConsent) || !project} onClick={() => void owner.refresh()}><RefreshCw size={14} aria-hidden />Refresh conversation</button>
            </div>
          </details>
          <div className="dc-composer-actions">
          <div className="dc-provider-controls" onFocusCapture={() => { if (options.current) options.current.open = false; }}>
            <ModelPicker key={`${project?.id ?? "none"}:${conversationId ?? "new"}`}
              provider={provider} settings={settings} catalog={catalog}
              loading={modelState.provider === provider && modelState.loading}
              disabled={executionControlsDisabled || !project} providerLocked={!!directChatConversationId(value)} active={active}
              error={modelState.provider === provider ? modelState.error : null} connectionMessage={connection}
              onProviderChange={owner.setProvider} onSettingsChange={owner.setSettings}
              onRefresh={api.models ? () => setModelRefresh(n => n + 1) : undefined} />
          </div>
          {stopTarget ? <button type="button" className="dc-send" aria-label={recoveryRequired ? "Stop original operation" : `Stop ${providerLabel}`} title={recoveryRequired ? "Stop original operation" : `Stop ${providerLabel}`} disabled={stopPending || stopRequested} onClick={() => void owner.stop()}><Square size={15} fill="currentColor" aria-hidden /></button>
            : <button type="submit" className="dc-send" aria-label="Send message" title="Send message" disabled={!canSend}><ArrowUp size={19} aria-hidden /></button>}
          </div>
        </div>
      </form>
      <div className="dc-project-row" role="group" aria-label="Conversation workspace">
        <button type="button" className="dc-project-choice" aria-label="Choose project" onClick={onChooseProject} title={project?.rootPath}><Folder size={14} aria-hidden /><span>{project?.name ?? "Choose project"}</span><ChevronDown size={12} aria-hidden /></button>
        <button type="button" className="dc-copy-choice" aria-label="Choose working copy" title={conversation?.workingCopyRoot??(workingCopyId==="original"?project?.rootPath:workingCopyId)} disabled={!project || !onChooseWorkingCopy} onClick={onChooseWorkingCopy}><Laptop size={14} aria-hidden /><span>{workingCopyLabel}</span><ChevronDown size={12} aria-hidden /></button>
      </div>
      </div>
      <p className="dc-composer-hint">{stopRequested ? "Stop requested. The original operation remains held until native settlement is confirmed." : stopPending ? "Requesting Stop for the original operation…" : uncertain ? "Checking your original message. It will not be sent again." : busy ? pending ? "Sending your message…" : "Updating conversation…" : recoveryRequired ? "Checking the original operation. Refresh does not send new work." : runningTurn ? runningTurn.phase === "queued" ? "Waiting for an agent slot. You can cancel this task." : `${providerLabel} is working in your project. You can stop it at any time.` : value?.signedIn ? "Enter to send · Shift + Enter for a new line" : connection}</p>
    </div></div>
  </section>;
}
