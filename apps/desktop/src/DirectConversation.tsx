import { useEffect, useMemo, useRef, useSyncExternalStore, useState, type FormEvent } from "react";
import { ArrowUp, ChevronDown, FileCode2, Folder, Laptop, MessageSquare, MoreHorizontal, RefreshCw, Square, Terminal } from "lucide-react";
import type { ChatModelCatalog, ChatProvider, DirectChatApi, DirectChatPhase, DirectChatSummary, DirectChatTurn, DirectRequest, DirectRequestReply } from "./direct-chat-api";
import { directChatOwner, directChatPromptTooLong, directChatTurnRunning, sameChatSettings } from "./direct-chat-owner";
import "./DirectConversation.css";
import { ConversationMarkdown } from "./ConversationMarkdown";
import { ConversationSkills } from "./ConversationSkills";
import { ConversationContinuation } from "./ConversationContinuation";
import { ConversationFailover } from "./ConversationFailover";
import { ModelPicker } from "./ModelPicker";
import { ClaudeSignIn } from "./ClaudeSignIn";

interface Props {
  api: DirectChatApi;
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
  const invalidEnrollment = request.kind === "enrollment" && (request.questions.some(question => !/^[1-9][0-9]*$/.test(answers[question.id] ?? "") || Number(answers[question.id]) > 1_000_000)
    || ["project", "account"].some(scope => answers[`${scope}-active`] && Number(answers[`${scope}-active`]) > Number(answers[`${scope}-total`])));
  return <section className="dc-request" aria-label={request.kind === "questions" ? "Agent question" : request.kind === "spending" ? "Usage approval" : request.kind === "enrollment" ? "Coding setup" : "Tool permission"}>
    <h3>{request.kind === "questions" ? "Your input is needed" : request.kind === "spending" ? "Confirm usage for this turn" : request.kind === "enrollment" ? "Set app limits for coding" : "Permission requested"}</h3>
    {request.kind !== "questions" && <pre>{request.text}</pre>}
    {request.questions.map(question => <fieldset key={question.id} disabled={busy || !awaiting}>
      <legend>{question.question}</legend>
      {question.options?.map(option => <label className="dc-answer-option" key={option.label}><input type="radio" name={`answer-${request.id}-${question.id}`} checked={answers[question.id] === option.label} onChange={() => setAnswers(old => ({ ...old, [question.id]: option.label }))} />
        <span>{option.label}<small>{option.description}</small></span></label>)}
      {(question.isOther || !question.options?.length) && <label className="dc-answer-text">{question.options?.length ? "Or write an answer" : "Your answer"}<input value={answers[question.id] ?? ""} maxLength={4000} onChange={e => setAnswers(old => ({ ...old, [question.id]: e.target.value }))} /></label>}
    </fieldset>)}
    {awaiting ? <div className="dc-request-actions">{request.kind === "questions" || request.kind === "enrollment"
      ? <button type="button" disabled={busy || invalidEnrollment || request.questions.some(q => !answers[q.id]?.trim())} onClick={() => onReply({ kind: "questions", answers })}>{request.kind === "enrollment" ? "Confirm limits and enable coding" : "Send answer"}</button>
      : <><button type="button" disabled={busy} onClick={() => onReply({ kind: "approval", decision: "decline" })}>Decline</button><button type="button" disabled={busy} onClick={() => onReply({ kind: "approval", decision: "approveOnce" })}>{request.kind === "spending" ? "Approve this turn" : "Allow once"}</button></>}
    </div> : <p role="status">{request.state === "resolved" ? "Resolved" : request.state === "expired" ? "This request is no longer active." : request.kind === "spending" || request.kind === "enrollment" ? "Usage decision recorded. Waiting for native confirmation…" : "Answer recorded. Waiting for the provider…"}</p>}
  </section>;
}

function Turn({ turn, provider, busy, onReply, onChanges, onOpenFile }: { turn: DirectChatTurn; provider: string; busy: boolean; onReply: (turnId: string, requestId: string, reply: DirectRequestReply) => void; onChanges?: () => void; onOpenFile?: (path: string, line?: number) => void }) {
  const activity = turn.events.filter(event => event.kind !== "message");
  const messages = turn.events.filter(event => event.kind === "message");
  const running = directChatTurnRunning(turn);
  return <section className="dc-turn" aria-label="Conversation turn">
    <article className="dc-user-message" aria-label="Your message"><div className="dc-user-text">{turn.prompt}</div></article>
    <div className="dc-assistant-message">
      <div className="dc-assistant-label"><span className={running ? "dc-live-dot" : "dc-agent-mark"} />{provider}</div>
      {messages.map(event => <ConversationMarkdown key={event.sequence} text={event.text} onOpenFile={onOpenFile} />)}
      {running && <p className="dc-progress" role="status">{phaseLabel[turn.phase]}</p>}
      {!running && !messages.length && !turn.error && <p className="dc-progress">{phaseLabel[turn.phase]}{turn.phase === "completed" ? " without a text response." : "."}</p>}
      {!!activity.length && <details className="dc-activity"><summary><ChevronDown size={14} aria-hidden />{running ? "View activity" : "Activity"}<span>{activity.length}</span></summary>
        <div>{activity.map(event => <article key={event.sequence} className={`dc-activity-item dc-activity-${event.kind}`}>
          <span>{event.kind === "command" ? <Terminal size={14} aria-hidden /> : event.kind === "file" ? <FileCode2 size={14} aria-hidden /> : <span className="dc-activity-dot" />}</span>
          <pre>{event.text}</pre>
        </article>)}</div>
      </details>}
      {turn.requests?.map(request => <RequestCard key={request.id} request={request} busy={busy} onReply={reply => onReply(turn.id, request.id, reply)} />)}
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

export function DirectConversation({ api, project, conversationId, active = true, onConversationCreated, onCatalog, onChooseProject, onChanges, beforeSend, beforeHandoff, writeBlockReason, preferredWorkingCopyId, onChooseWorkingCopy, onOpenFile }: Props) {
  const owner = useMemo(() => directChatOwner(api, { projectId: project?.id ?? "", conversationId }), [api, project?.id, conversationId]);
  const currentOwner = useRef({ owner, active, preferredWorkingCopyId });
  currentOwner.current = { owner, active, preferredWorkingCopyId };
  const [checkingFiles, setCheckingFiles] = useState(false);
  const { value, draft, busy, error, uncertain, pending, provider, parallelEnabled, selectedSkill, settings } = useSyncExternalStore(owner.subscribe, owner.snapshot, owner.snapshot);
  const providerLabel = provider === "claude" ? "Claude Code" : "Codex";
  const conversation = value?.conversation;
  const runningTurn = conversation?.turns.find(directChatTurnRunning);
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
    if (!active || (!runningTurn && !uncertain)) return;
    const timer = window.setInterval(() => { void owner.refresh(); }, 1200);
    return () => window.clearInterval(timer);
  }, [owner, active, !!runningTurn, uncertain]);
  useEffect(() => { if (value) callbacks.current.onCatalog?.(value.conversations); }, [value]);
  useEffect(() => {
    if (conversation && conversation.id !== conversationId) callbacks.current.onConversationCreated(conversation.id);
  }, [conversation?.id, conversationId]);
  useEffect(() => {
    if (active && followBottom.current && transcript.current) transcript.current.scrollTop = transcript.current.scrollHeight;
  }, [conversation, pending, active]);
  useEffect(() => {
    if (input.current) { input.current.style.height = "auto"; input.current.style.height = `${Math.min(input.current.scrollHeight, 180)}px`; }
  }, [draft]);
  const catalog = modelState.provider === provider ? modelState.catalog : null;
  const model = settings.model ? catalog?.models.find(item => item.id === settings.model) : catalog?.models.find(item => item.isDefault);
  const settingsUnavailable = !!((settings.model && !model) || (settings.effort && !model?.efforts.includes(settings.effort)));
  const controlsDisabled = busy || checkingFiles || !!pending || !!runningTurn || uncertain;
  const tooLong = directChatPromptTooLong(draft);
  const canSend = !!project && !!value?.runtimeAvailable && value.signedIn && !value.error && !!draft.trim() && !busy && !checkingFiles && !runningTurn && !uncertain && !pending && !tooLong && !writeBlockReason && !settingsUnavailable;
  const send = async (event?: FormEvent) => {
    event?.preventDefault(); if (!canSend) return;
    if (beforeSend) {
      setCheckingFiles(true);
      try { if (!await beforeSend()) return; }
      catch { return; }
      finally { setCheckingFiles(false); }
      if (currentOwner.current.owner !== owner || !currentOwner.current.active || owner.snapshot().draft !== draft || owner.snapshot().provider !== provider || owner.snapshot().selectedSkill !== selectedSkill || owner.snapshot().parallelEnabled !== parallelEnabled || !sameChatSettings(owner.snapshot().settings, settings) || (!conversation&&currentOwner.current.preferredWorkingCopyId!==preferredWorkingCopyId)) return;
    }
    followBottom.current = true; await owner.send(preferredWorkingCopyId);
  };
  const claudeSignedOut = !!project && provider === "claude" && !!value?.runtimeAvailable && !value.signedIn;
  const connection = !project ? "Choose a project to begin" : !value ? `Connecting to ${providerLabel}…` : !value.runtimeAvailable ? `${providerLabel} is unavailable`
    : !value.signedIn ? provider === "claude" && api.claudeLogin ? "Sign in with Claude to start coding" : `Sign in with ${provider === "claude" ? "claude auth login" : "codex login"}, then refresh` : `Uses your ${providerLabel} account`;
  const empty = !conversation?.turns.length && !pending && !conversation?.legacyHistory;
  const workingCopyId=conversation?.workingCopy?.workingCopyId??(conversation?"original":pending?.workingCopyId??preferredWorkingCopyId??"original");
  const workingCopyLabel=workingCopyId==="original"?"Local":workingCopyId.startsWith("agent:")?"Isolated copy":"Linked worktree";
  return <section className="direct-conversation" aria-label="Project conversation">
    <div className={`dc-transcript ${empty ? "dc-transcript-empty" : ""}`} ref={transcript} aria-label="Conversation history"
      onScroll={() => { const node = transcript.current; if (node) { followBottom.current = node.scrollHeight - node.scrollTop - node.clientHeight < 80; owner.viewState = { scrollTop: node.scrollTop, followBottom: followBottom.current }; } }}>
      
      {conversation?.checkpoint&&<p className="dc-checkpoint-note">Continued from {conversation.checkpoint.sourceProvider==="claude"?"Claude Code":"Codex"} using a reviewed reference checkpoint.</p>}
      {empty ? <div className="dc-welcome"><MessageSquare size={36} strokeWidth={1.25} aria-hidden />
        <h1>{project ? <>What should we work on in <button className="dc-project-title" onClick={onChooseProject}>{project.name}</button>?</> : "What should we build?"}</h1>
        <p>Ask a question, fix a bug, or build something new.</p>
      </div> : <div className="dc-messages">{conversation?.legacyHistory&&<section className="dc-turn" aria-label="Imported conversation history"><article className="dc-user-message"><small>Imported objective</small><div className="dc-user-text">{conversation.legacyHistory.objective}</div></article><p className="dc-progress">Your saved objective is available as context. Send a message to continue with Codex.</p>{!!conversation.legacyHistory.historicalTasks.length&&<details className="dc-activity"><summary>Previous task references</summary><ul>{conversation.legacyHistory.historicalTasks.map(task=><li key={task.taskId}>{task.title}</li>)}</ul></details>}</section>}{conversation?.turns.map(turn => <Turn key={turn.id} turn={turn} provider={providerLabel} busy={busy} onOpenFile={onOpenFile} onReply={(turnId, requestId, reply) => void owner.reply(turnId, requestId, reply)} onChanges={onChanges ? () => onChanges(conversation.workingCopy?.workingCopyId ?? "original") : undefined} />)}
        {pending && <section className="dc-turn"><article className="dc-user-message" aria-label="Your pending message"><div className="dc-user-text">{pending.prompt}</div></article>
          <p className="dc-progress" role="status">{uncertain ? "Recovering your message…" : "Sending…"}</p></section>}
      </div>}
    </div>
    <div className="dc-composer-wrap"><div className="dc-composer-width">
      {writeBlockReason && <p className="dc-connection-error" role="status">{writeBlockReason}</p>}
      {claudeSignedOut && api.claudeLogin && <ClaudeSignIn key={`${project?.id}:${conversationId ?? "new"}`} api={api.claudeLogin} active={active} disabled={controlsDisabled} onCompleted={() => {
        if (currentOwner.current.owner !== owner || !currentOwner.current.active || owner.snapshot().provider !== "claude") return;
        setModelRefresh(n => n + 1);
        void owner.refresh();
      }} />}
      {tooLong ? <div className="dc-connection-error" role="alert">This message is too long. Shorten it before sending.</div>
        : (error || (!(claudeSignedOut && api.claudeLogin) && value?.error)) && <div className="dc-connection-error" role="alert"><p>{error || value?.error}</p><button type="button" className="dc-reconnect" disabled={busy} onClick={() => void owner.refresh()}>Refresh</button></div>}
      {settingsUnavailable && value?.signedIn && <p className="dc-model-warning" role="status">{modelState.loading ? "Checking the selected model…" : "The saved model or effort is unavailable. Open the model picker to choose Provider default or refresh models."}</p>}
      <div className="dc-composer-shell">
      <form className="dc-composer" onSubmit={send}>
        <textarea ref={input} aria-label={`Message ${providerLabel}`} placeholder={conversation ? "Ask a follow-up…" : `Ask ${providerLabel} to do anything…`} value={draft}
          disabled={!project} maxLength={32_000} rows={2} onChange={event => owner.setDraft(event.target.value)}
          onKeyDown={event => { if (event.key === "Enter" && !event.shiftKey && !event.nativeEvent.isComposing) { event.preventDefault(); send(); } }} />
        <div className="dc-composer-toolbar">
          <details ref={options} className="dc-options" onKeyDown={event => { if (event.key === "Escape" && options.current) { options.current.open = false; options.current.querySelector("summary")?.focus(); event.stopPropagation(); } }}>
            <summary aria-label="Conversation options" title="Conversation options"><MoreHorizontal size={19} aria-hidden /></summary>
            <div className="dc-options-menu">
              <label className="dc-parallel-choice" title="Allow optional task delegation. Workers inherit this message’s provider and model settings."><input type="checkbox" checked={parallelEnabled} disabled={controlsDisabled} onChange={e => owner.setParallelEnabled(e.target.checked)} />Parallel agents</label>
              {project&&<ConversationFailover key={project.id} api={api} projectId={project.id} policy={value?.failoverPolicy} disabled={controlsDisabled} onChanged={()=>void owner.refresh()} />}
              {project&&<ConversationSkills key={`${project.id}:${provider}`} api={api} projectId={project.id} provider={provider} value={selectedSkill} disabled={controlsDisabled} onChange={owner.setSkill}/>}
              <details className="dc-provider"><summary>Connection<ChevronDown size={12} aria-hidden /></summary><div><strong>{providerLabel}</strong><p>{connection}</p>{value?.runtimeVersion && <small>{value.runtimeVersion}</small>}{value?.capabilities?.detail && <p>{value.capabilities.detail}</p>}</div></details>
      {project&&conversation&&(!!conversation.turns.length||!!conversation.legacyHistory)&&<ConversationContinuation key={`${project.id}:${conversation.id}`} api={api} projectId={project.id} conversationId={conversation.id} provider={provider} disabled={controlsDisabled} beforeHandoff={beforeHandoff} onCreated={next=>{
        if(currentOwner.current.owner!==owner||!currentOwner.current.active||!next.conversation)return;
        directChatOwner(api,{projectId:project.id,conversationId:next.conversation.id}).adopt(next);
        callbacks.current.onCatalog?.(next.conversations);callbacks.current.onConversationCreated(next.conversation.id);
      }}/>}
              <button type="button" className="dc-refresh" aria-label="Refresh conversation" disabled={busy || !project} onClick={() => void owner.refresh()}><RefreshCw size={14} aria-hidden />Refresh conversation</button>
            </div>
          </details>
          <div className="dc-composer-actions">
          <div className="dc-provider-controls" onFocusCapture={() => { if (options.current) options.current.open = false; }}>
            <ModelPicker key={`${project?.id ?? "none"}:${conversationId ?? "new"}`}
              provider={provider} settings={settings} catalog={catalog}
              loading={modelState.provider === provider && modelState.loading}
              disabled={controlsDisabled || !project} providerLocked={!!conversation} active={active}
              error={modelState.provider === provider ? modelState.error : null} connectionMessage={connection}
              onProviderChange={owner.setProvider} onSettingsChange={owner.setSettings}
              onRefresh={api.models ? () => setModelRefresh(n => n + 1) : undefined} />
          </div>
          {runningTurn ? <button type="button" className="dc-send" aria-label={`Stop ${providerLabel}`} title={`Stop ${providerLabel}`} disabled={busy || runningTurn.phase === "stopping"} onClick={() => void owner.stop()}><Square size={15} fill="currentColor" aria-hidden /></button>
            : <button type="submit" className="dc-send" aria-label="Send message" title="Send message" disabled={!canSend}><ArrowUp size={19} aria-hidden /></button>}
          </div>
        </div>
      </form>
      <div className="dc-project-row" role="group" aria-label="Conversation workspace">
        <button type="button" className="dc-project-choice" aria-label="Choose project" onClick={onChooseProject} title={project?.rootPath}><Folder size={14} aria-hidden /><span>{project?.name ?? "Choose project"}</span><ChevronDown size={12} aria-hidden /></button>
        <button type="button" className="dc-copy-choice" aria-label="Choose working copy" title={conversation?.workingCopyRoot??(workingCopyId==="original"?project?.rootPath:workingCopyId)} disabled={!project || !onChooseWorkingCopy} onClick={onChooseWorkingCopy}><Laptop size={14} aria-hidden /><span>{workingCopyLabel}</span><ChevronDown size={12} aria-hidden /></button>
      </div>
      </div>
      <p className="dc-composer-hint">{uncertain ? "Checking your original message. It will not be sent again." : busy ? pending ? "Sending your message…" : "Updating conversation…" : runningTurn ? runningTurn.phase === "queued" ? "Waiting for an agent slot. You can cancel this task." : `${providerLabel} is working in your project. You can stop it at any time.` : value?.signedIn ? "Enter to send · Shift + Enter for a new line" : connection}</p>
    </div></div>
  </section>;
}
