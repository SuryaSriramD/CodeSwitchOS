import type { DirectPreparationApi } from "./direct-chat-preparation";
import type { OriginalProfileAuthorization } from "./direct-chat-profile-consent";
import type { RecallSelection, RecallManifest } from "./recall";
import type { ChatArchiveApi } from "@codeswitchos/shared";
import type { CheckpointEvidenceRequest, CheckpointEvidenceObservation } from "./continuation-checkpoint-evidence";
import type { SkillVersionRef } from "@codeswitchos/shared";
import { invoke } from "@tauri-apps/api/core";
import type { DirectQuestionEvidenceGroup, DirectQuestionPage, DirectQuestionPageRequest, DirectQuestionReadRequest } from "./direct-async-question-api";
import type { ArchivedOperationView } from "./direct-chat-operation-view";
import type { DirectHistoryPage, DirectHistoryRequest } from "./direct-chat-history";

export type ChatProvider = "codex" | "claude";
export interface ChatExecutionSettings { model: string | null; effort: string | null; }
export interface ChatModelOption { id: string; label: string; description?: string | null; efforts: string[]; defaultEffort: string | null; isDefault: boolean; }
export interface ChatModelCatalog { provider: ChatProvider; runtimeVersion: string | null; models: ChatModelOption[]; unavailableReason: string | null; }
export interface ClaudeLoginStatus {
  id: string | null;
  phase: "idle" | "starting" | "waiting" | "completed" | "failed" | "cancelled";
  message: string;
  canOpenBrowser: boolean;
  canSubmitCode?: boolean;
}
export interface ClaudeLoginApi {
  start(request: { commandId: string; reauthenticate?: boolean }): Promise<ClaudeLoginStatus>;
  status(request?: { commandId: string }): Promise<ClaudeLoginStatus>;
  cancel(request: { id: string }): Promise<ClaudeLoginStatus>;
  openBrowser(request: { id: string }): Promise<void>;
  submitCode?(request: { id: string; code: string }): Promise<ClaudeLoginStatus>;
}
export type CodexLoginFlow = "browser" | "deviceCode";
export interface CodexLoginStatus {
  id: string | null;
  flow: CodexLoginFlow | null;
  phase: "idle" | "starting" | "waiting" | "cancelling" | "reconciling" | "completed" | "failed" | "cancelled" | "unconfirmed";
  message: string;
  canOpenBrowser: boolean;
  deviceCode: string | null;
}
export interface CodexLoginApi {
  start(request: { commandId: string; flow: CodexLoginFlow }): Promise<CodexLoginStatus>;
  status(): Promise<CodexLoginStatus>;
  cancel(request: { id: string }): Promise<CodexLoginStatus>;
  openBrowser(request: { id: string }): Promise<void>;
}
export type DirectChatPhase = "queued" | "preparing" | "running" | "completed" | "failed" | "stopping" | "stopped" | "interrupted";
export type DirectRequestReply = { kind: "approval"; decision: "approveOnce" | "decline" } | { kind: "questions"; answers: Record<string, string> };
export interface DirectRequest {
  id: string; kind: "command" | "file" | "questions" | "spending" | "enrollment" | "profileAuthorization"; text: string;
  questions: { id: string; header: string; question: string; isOther: boolean; isSecret: boolean; options: { label: string; description: string }[] | null }[];
  state: "awaiting" | "answered" | "writing" | "written" | "resolved" | "expired";
  response: DirectRequestReply | null; commandId: string | null;
}
export interface DirectChatTurn {
  id: string;
  commandId: string;
  prompt: string;
  phase: DirectChatPhase;
  events: { sequence: number; kind: "message" | "command" | "file" | "status" | "error"; text: string }[];
  usage: { inputTokens: number; outputTokens: number; cachedInputTokens: number } | null;
  error: string | null;
  requests?: DirectRequest[];
  parallelEnabled?: boolean;
  workingCopyId?: string | null;
  selectedSkill?:SkillVersionRef|null;
  recall?: RecallSelection | null;
  recallManifest?: RecallManifest | null;
  skillDelivery?:{reference:SkillVersionRef;instructionSha256:string;state:string}|null;
  requestedSettings?: ChatExecutionSettings;
  effectiveModel?: string | null;
  effectiveEffort?: string | null;
}
export interface DirectChatSummary { id: string; title: string; updatedAt: number; provider?: ChatProvider; }
export type DirectConversationSummary = DirectChatSummary;
export interface ProjectChatSummary extends DirectChatSummary { projectId: string; phase?: DirectChatPhase | null; needsAttention: boolean; }
export interface ChatCataloguePage { conversations: ProjectChatSummary[]; nextCursor: string | null; }
export interface DirectChatConversation extends DirectChatSummary {
  settings?: ChatExecutionSettings;
  legacyHistory?:{projectId:string;conversationId:string;teamId:string;title:string;objective:string;historicalParentAgentId:string;historicalTasks:{taskId:string;agentId:string;title:string;dependsOn:string[]}[]}|null;
  projectId: string; turns: DirectChatTurn[];
  workingCopy?: { projectId: string; workingCopyId: string; rootGeneration: string } | null;
  workingCopyRoot?: string | null;
  checkpoint?:{commandId?:string;sourceConversationId:string;sourceProvider:ChatProvider;targetProvider:ChatProvider;digest:string;omittedTurns:number}|null;
}
export interface DirectChatStatus {
  originalProfileAuthorization?: OriginalProfileAuthorization;
  /** Native operation observations remain independent of loaded transcript pages. */
  viewState?: { version: 1; projectId: string; conversationId: string; provider: ChatProvider;
    activeTurn: DirectChatTurn | null; latestTurn: DirectChatTurn | null; requestedTurn: DirectChatTurn | null } | ArchivedOperationView;
  submissionRefusal?: { projectId: string; commandId: string; intentId: string };
  failoverPolicy?: FailoverPolicy;
  runtimeAvailable: boolean;
  signedIn: boolean;
  runtimeVersion: string | null;
  error: string | null;
  conversations: DirectChatSummary[];
  conversation: DirectChatConversation | null;
  provider?: ChatProvider;
  capabilities?: { fileEditing: boolean; commands: boolean; inlineRequests: boolean; nativeResume: boolean; detail: string | null };
}
export interface DirectChatScope { projectId: string; conversationId: string | null; }
export type DirectChatInput = DirectChatScope & { prompt: string; provider?: ChatProvider; parallelEnabled?: boolean; workingCopyId?: string; selectedSkill?: SkillVersionRef; recall?: RecallSelection; settings?: ChatExecutionSettings };
export interface PreparedDirectMessage { intentId: string; input: DirectChatInput & { commandId: string }; }
export type DirectChatSubmission = DirectChatInput & { commandId: string; intentId: string };
export interface FailoverPolicy { enabled: boolean; revision: number; maxAutomaticAttempts: 1; unavailableReason?: string | null; }
export interface ContinuationRequest { projectId: string; conversationId: string; targetProvider: ChatProvider; digest: string; commandId: string; }
export interface ContinuationPreview {
  sourceConversationId: string; sourceProvider: ChatProvider; targetProvider: ChatProvider;
  content: string; digest: string; omittedTurns: number; workingCopyId: string;
  schemaVersion?: number; handoffId?: string | null;
  verification?: { state: "required" | "running" | "verified" | "disagreed" | "cancelled" | "unavailable" | "recoveryRequired"; reason: string | null; commandId: string | null };
  omissions?: string[]; blockedReasons?: string[];
  activation?: { commandId: string; conversationId: string } | null;
}
export interface DirectChatApi {
  preparation?: DirectPreparationApi;
  searchRecallEvidence?: ChatArchiveApi["searchChatEvidence"];
  readRecallEvidence?: ChatArchiveApi["readChatEvidenceEvent"];
  historyPage?(request: DirectHistoryRequest): Promise<DirectHistoryPage>;
  asyncQuestionsPage?(request: DirectQuestionPageRequest): Promise<DirectQuestionPage>;
  readAsyncQuestion?(request: DirectQuestionReadRequest): Promise<DirectQuestionEvidenceGroup>;
  claudeLogin?: ClaudeLoginApi;
  codexLogin?: CodexLoginApi;
  status(request: DirectChatScope & { commandId?: string; provider?: ChatProvider }): Promise<DirectChatStatus>;
  prepare(request: DirectChatInput): Promise<PreparedDirectMessage>;
  send(request: DirectChatSubmission): Promise<DirectChatStatus>;
  models?(request: { provider: ChatProvider; refresh?: boolean }): Promise<ChatModelCatalog>;
  catalogue?(request: { projectIds?: string[]; conversationId?: string; query?: string; cursor?: string; limit?: number }): Promise<ChatCataloguePage>;
  stop(request: { projectId: string; conversationId: string; turnId: string }): Promise<DirectChatStatus>;
  skills?(request:{projectId:string;provider:ChatProvider}):Promise<{reference:SkillVersionRef;unavailableReason:string|null}[]>;
  readCheckpointEvidence?(request:CheckpointEvidenceRequest):Promise<CheckpointEvidenceObservation>;
  previewContinuation?(request:{projectId:string;conversationId:string;targetProvider:ChatProvider}):Promise<ContinuationPreview>;
  continuationReceipt?(request:{projectId:string;conversationId:string;targetProvider:ChatProvider}):Promise<ContinuationPreview | null>;
  createContinuation?(request:ContinuationRequest):Promise<DirectChatStatus>;
  verifyContinuation?(request:ContinuationRequest):Promise<ContinuationPreview>;
  cancelContinuation?(request:ContinuationRequest):Promise<ContinuationPreview>;
  setFailoverPolicy?(request:{projectId:string;commandId:string;enabled:boolean;expectedRevision:number}):Promise<FailoverPolicy>;
  reply?(request: { projectId: string; conversationId: string; turnId: string; requestId: string; commandId: string; response: DirectRequestReply }): Promise<DirectChatStatus>;
}

export function createDirectChatApi(native: boolean): DirectChatApi {
  if (!native) {
    const unavailable = async (): Promise<DirectChatStatus> => ({ runtimeAvailable: false, signedIn: false,
      runtimeVersion: null, error: "Open the CodeSwitchOS desktop app to use coding agents.", conversations: [], conversation: null });
    return { status: unavailable, prepare: async () => { throw Error("Open the CodeSwitchOS desktop app to prepare a message."); }, send: unavailable, stop: unavailable, reply: unavailable };
  }
  return {
    searchRecallEvidence: request => invoke("search_chat_evidence", { request }),
    readRecallEvidence: request => invoke("read_chat_evidence_event", { request }),
    historyPage: request => invoke<DirectHistoryPage>("read_direct_chat_history_page", { request }),
    asyncQuestionsPage: request => invoke<DirectQuestionPage>("read_direct_chat_async_question_page", { request }),
    readAsyncQuestion: request => invoke<DirectQuestionEvidenceGroup>("read_direct_chat_async_question", { request }),
    claudeLogin: {
      start: request => invoke<ClaudeLoginStatus>("start_claude_login", { request }),
      status: request => invoke<ClaudeLoginStatus>("get_claude_login_status", request ? { request } : undefined),
      cancel: request => invoke<ClaudeLoginStatus>("cancel_claude_login", { request }),
      openBrowser: request => invoke<void>("open_claude_login_browser", { request }),
      submitCode: request => invoke<ClaudeLoginStatus>("submit_claude_login_code", { request }),
    },
    codexLogin: {
      start: request => invoke<CodexLoginStatus>("start_codex_login", { request }),
      status: () => invoke<CodexLoginStatus>("get_codex_login_status"),
      cancel: request => invoke<CodexLoginStatus>("cancel_codex_login", { request }),
      openBrowser: request => invoke<void>("open_codex_login_browser", { request }),
    },
    status: request => invoke<DirectChatStatus>("get_direct_chat_status", { request }),
    models: request => invoke<ChatModelCatalog>("get_direct_chat_models", { request }),
    catalogue: request => invoke<ChatCataloguePage>("get_direct_chat_catalogue", { request }),
    preparation: {
      session: () => invoke("get_direct_chat_preparation_session"),
      submit: request => invoke("submit_direct_chat_preparation", { request }),
      status: request => invoke("get_direct_chat_preparation", { request }),
      list: () => invoke("list_direct_chat_preparations"),
      stop: request => invoke("stop_direct_chat_preparation", { request }),
      acknowledge: request => invoke("acknowledge_direct_chat_preparation", { request }),
    },
    prepare: async () => { throw Error("Use the original native message preparation request."); },
    send: ({ intentId, ...input }) => invoke<DirectChatStatus>("send_direct_chat_message", { request: { intentId, input } }),
    stop: request => invoke<DirectChatStatus>("stop_direct_chat_turn", { request }),
    skills:request=>invoke("get_direct_chat_skills",{request}),
    readCheckpointEvidence:request=>invoke<CheckpointEvidenceObservation>("read_direct_chat_checkpoint_evidence",{request}),
    previewContinuation:request=>invoke<ContinuationPreview>("preview_direct_chat_continuation",{request}),
    continuationReceipt:request=>invoke<ContinuationPreview | null>("read_direct_chat_continuation_receipt",{request}),
    createContinuation:request=>invoke<DirectChatStatus>("create_direct_chat_continuation",{request}),
    verifyContinuation:request=>invoke<ContinuationPreview>("verify_direct_chat_continuation",{request}),
    cancelContinuation:request=>invoke<ContinuationPreview>("cancel_direct_chat_continuation",{request}),
    setFailoverPolicy:request=>invoke<FailoverPolicy>("set_direct_chat_failover_policy",{request}),
    reply: request => invoke<DirectChatStatus>("reply_direct_chat_request", { request }),
  };
}
