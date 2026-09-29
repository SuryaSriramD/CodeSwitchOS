import { vi } from "vitest";
import type { DirectChatApi, DirectChatConversation, DirectChatScope, DirectChatStatus } from "./direct-chat-api";

/** Synthetic transport for UI tests only. Never used by the running application. */
export function directChatFixture() {
  const conversations: DirectChatConversation[] = [];
  function read(scope: DirectChatScope & { commandId?: string }): DirectChatStatus {
    const project = conversations.filter(item => item.projectId === scope.projectId);
    return { runtimeAvailable: true, signedIn: true, runtimeVersion: "synthetic", error: null,
      conversations: project.map(({ id, title, updatedAt }) => ({ id, title, updatedAt })),
      conversation: structuredClone(project.find(item => scope.commandId ? item.turns.some(turn => turn.commandId === scope.commandId) : item.id === scope.conversationId) ?? null) };
  }
  const api: DirectChatApi = {
    status: vi.fn(async request => read(request)),
    send: vi.fn(async request => {
      let conversation = conversations.find(item => item.id === request.conversationId && item.projectId === request.projectId);
      if (!conversation) {
        conversation = { id: crypto.randomUUID(), projectId: request.projectId, title: request.prompt.slice(0, 60), updatedAt: Date.now(), turns: [] };
        conversations.unshift(conversation);
      }
      conversation.turns.push({ id: crypto.randomUUID(), commandId: request.commandId, prompt: request.prompt,
        phase: "completed", error: null, usage: null, events: [{ sequence: 1, kind: "message", text: "Synthetic response for the shell test." }] });
      return read({ ...request, conversationId: conversation.id });
    }),
    stop: vi.fn(async request => read(request)),
  };
  return { api, conversations };
}
