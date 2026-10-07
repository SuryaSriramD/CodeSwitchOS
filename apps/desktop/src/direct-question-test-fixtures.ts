import { vi } from "vitest";
import type { DirectChatApi, DirectChatConversation, DirectChatStatus } from "./direct-chat-api";
import type { DirectQuestionEvidenceGroup, DirectQuestionPage } from "./direct-async-question-api";
import { preparedMessageFixture } from "./direct-chat-test-fixtures";

export function deferredQuestion<T>() {
  let resolve!: (value: T) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
}
export function savedQuestion(seed = 1, fields: Partial<DirectQuestionEvidenceGroup> = {}): DirectQuestionEvidenceGroup {
  const scope = { projectId: "project-a", conversationId: "conversation-a" };
  return { ...scope, identity: seed.toString(16).padStart(64, "0"), turnId: "turn-1", originatingRequestId: "request-1",
    runId: "run-1", nativeThreadId: "thread-1", nativeTurnId: "native-turn-1", itemId: `item-${seed}`, messageSequence: 1,
    recordedAt: "2026-10-05T12:00:00Z", lifecycleGeneration: 1,
    workingCopy: { projectId: scope.projectId, workingCopyId: "original", rootGeneration: "generation-1" },
    rawEvidence: { ...scope, commandId: `raw-command-${seed}`, eventId: `raw-event-${seed}` },
    assistantEvidence: { ...scope, commandId: `assistant-command-${seed}`, eventId: `assistant-event-${seed}` },
    questions: [{ title: `Saved question ${seed}?`, options: ["Fast", "Thorough"] }], executionAvailable: false, ...fields };
}
export function questionPage(groups: DirectQuestionEvidenceGroup[] = [], fields: Partial<DirectQuestionPage> = {}): DirectQuestionPage {
  return { projectId: "project-a", conversationId: "conversation-a", groups, nextRevision: 1, throughRevision: 1,
    hasMore: false, unavailableCount: 0, coverage: "exactDeliveredHistoricalQuestions", executionAvailable: false, ...fields };
}
export function questionConversation(): DirectChatConversation {
  return { id: "conversation-a", projectId: "project-a", title: "Saved questions", provider: "codex", updatedAt: 1,
    workingCopy: { projectId: "project-a", workingCopyId: "original", rootGeneration: "generation-1" },
    turns: [{ id: "turn-1", commandId: "request-1", prompt: "Make a change", phase: "completed",
      events: [{ sequence: 1, kind: "message", text: "Original assistant message." }], usage: null, error: null }] };
}
export function questionStatus(conversation = questionConversation()): DirectChatStatus {
  return { runtimeAvailable: true, signedIn: true, runtimeVersion: "test", error: null, provider: "codex",
    conversation, conversations: [conversation] };
}
export function questionApi(value = questionStatus()) {
  return {
    prepare: vi.fn<DirectChatApi["prepare"]>().mockImplementation(async input => preparedMessageFixture(input)),
    status: vi.fn<DirectChatApi["status"]>().mockResolvedValue(value),
    send: vi.fn<DirectChatApi["send"]>().mockResolvedValue(value),
    stop: vi.fn<DirectChatApi["stop"]>().mockResolvedValue(value),
    reply: vi.fn<NonNullable<DirectChatApi["reply"]>>().mockResolvedValue(value),
    asyncQuestionsPage: vi.fn<NonNullable<DirectChatApi["asyncQuestionsPage"]>>().mockResolvedValue(questionPage([savedQuestion()])),
    readAsyncQuestion: vi.fn<NonNullable<DirectChatApi["readAsyncQuestion"]>>().mockResolvedValue(savedQuestion()),
  };
}
