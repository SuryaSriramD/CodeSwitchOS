import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it } from "vitest";
import { DirectConversation } from "./DirectConversation";
import type { DirectChatStatus } from "./direct-chat-api";
import type { DirectQuestionEvidenceGroup } from "./direct-async-question-api";
import { directChatOwner } from "./direct-chat-owner";
import { deferredQuestion, questionApi, questionConversation, questionPage, questionStatus, savedQuestion } from "./direct-question-test-fixtures";

const project = { id: "project-a", name: "Fieldnotes" };
const propsFor = (api: ReturnType<typeof questionApi>) => ({ api, project, conversationId: "conversation-a",
  onChooseProject: () => {}, onConversationCreated: () => {} });
const composer = () => screen.getByRole("textbox", { name: "Message Codex" });
const add = () => screen.getByRole("button", { name: "Add answer to draft" });
const waitForCard = () => screen.findByRole("group", { name: "Saved question 1?" });
beforeEach(() => localStorage.clear());

describe("historical questions in the conversation", () => {
  it("does not scan unsupported Claude conversations", async () => {
    const value = questionStatus(); value.provider = "claude"; value.conversation!.provider = "claude";
    const api = questionApi(value); render(<DirectConversation {...propsFor(api)} />);
    await screen.findByRole("textbox", { name: "Message Claude Code" });
    expect(api.asyncQuestionsPage).not.toHaveBeenCalled();
    expect(screen.queryByLabelText("Saved question history")).not.toBeInTheDocument();
  });
  it("places cards only beside their original turn and message, without a per-message archive scan", async () => {
    const conversation = questionConversation();
    conversation.turns[0].events.push({ sequence: 2, kind: "message", text: "Second message." });
    conversation.turns.push({ ...conversation.turns[0], id: "turn-2", commandId: "request-2", prompt: "Next task",
      events: [{ sequence: 1, kind: "message", text: "Other turn message." }] });
    const api = questionApi(questionStatus(conversation));
    api.asyncQuestionsPage.mockResolvedValue(questionPage([
      savedQuestion(), savedQuestion(2, { messageSequence: 2 }),
      savedQuestion(3, { turnId: "turn-2", originatingRequestId: "request-2" }),
      savedQuestion(4, { turnId: "missing-turn" }), savedQuestion(5, { messageSequence: 500 }),
      savedQuestion(6, { originatingRequestId: "wrong-request" }),
    ]));
    render(<DirectConversation {...propsFor(api)} />);
    await waitForCard();
    for (const [number, message] of [[1, "Original assistant message."], [2, "Second message."], [3, "Other turn message."]] as const) {
      const card = screen.getByRole("group", { name: `Saved question ${number}?` }).closest("section")!;
      expect(card.previousElementSibling).toHaveTextContent(message);
      expect(within(card).getByRole("heading", { name: "Saved questions" })).toBeInTheDocument();
    }
    expect(screen.queryByText("Saved question 4?")).not.toBeInTheDocument();
    expect(screen.queryByText("Saved question 5?")).not.toBeInTheDocument();
    expect(screen.queryByText("Saved question 6?")).not.toBeInTheDocument();
    expect(screen.queryByText("Your input is needed")).not.toBeInTheDocument();
    expect(api.asyncQuestionsPage).toHaveBeenCalledTimes(1);
    expect(api.readAsyncQuestion).not.toHaveBeenCalled();
    expect(api.send).not.toHaveBeenCalled(); expect(api.reply).not.toHaveBeenCalled();
  });

  it("validates the exact saved pair before appending an answer, and never sends it", async () => {
    const api = questionApi(); render(<DirectConversation {...propsFor(api)} />);
    await waitForCard();
    fireEvent.change(composer(), { target: { value: "My existing draft." } });
    await userEvent.click(screen.getByRole("radio", { name: "Thorough" }));
    expect(api.readAsyncQuestion).not.toHaveBeenCalled();
    await userEvent.click(add());
    await screen.findByText("Added to draft");
    expect(composer()).toHaveValue("My existing draft.\n\nSaved question 1?\nThorough");
    const group = savedQuestion();
    expect(api.readAsyncQuestion).toHaveBeenCalledExactlyOnceWith({ projectId: group.projectId, conversationId: group.conversationId,
      turnId: group.turnId, rawEvidence: group.rawEvidence, assistantEvidence: group.assistantEvidence, expectedIdentity: group.identity });
    expect(api.send).not.toHaveBeenCalled(); expect(api.reply).not.toHaveBeenCalled();
    expect(add()).toBeDisabled();
  });

  it("automatically renders a question found beyond the first saved page", async () => {
    const api = questionApi();
    api.asyncQuestionsPage.mockResolvedValueOnce(questionPage([], { nextRevision: 16, throughRevision: 32, hasMore: true }))
      .mockResolvedValueOnce(questionPage([savedQuestion()], { nextRevision: 32, throughRevision: 32 }));
    render(<DirectConversation {...propsFor(api)} />); await waitForCard();
    expect(api.asyncQuestionsPage).toHaveBeenCalledTimes(2);
    expect(screen.getByText("Original assistant message.")).toBeInTheDocument();
    expect(api.readAsyncQuestion).not.toHaveBeenCalled();
  });

  it("requires an explicit fresh scan after the exact question read is rejected", async () => {
    const api = questionApi(); api.readAsyncQuestion.mockRejectedValueOnce(new Error("access changed"));
    render(<DirectConversation {...propsFor(api)} />); await waitForCard();
    await userEvent.click(screen.getByRole("radio", { name: "Fast" })); await userEvent.click(add());
    await screen.findByText(/Saved questions need to be read again/);
    expect(screen.queryByRole("group", { name: "Saved question 1?" })).not.toBeInTheDocument();
    expect(api.asyncQuestionsPage).toHaveBeenCalledTimes(1);
    expect(composer()).toHaveValue("");
    await userEvent.click(screen.getByRole("button", { name: "Refresh saved questions" })); await waitForCard();
    expect(api.asyncQuestionsPage).toHaveBeenCalledTimes(2);
    expect(api.readAsyncQuestion).toHaveBeenCalledTimes(1);
    expect(api.send).not.toHaveBeenCalled();
  });

  it("removes a saved card if its original message text changes under the same sequence", async () => {
    const api = questionApi(); render(<DirectConversation {...propsFor(api)} />); await waitForCard();
    const replacement = questionStatus(); replacement.conversation!.turns[0].events[0].text = "Changed original message.";
    act(() => directChatOwner(api, { projectId: project.id, conversationId: "conversation-a" }).adopt(replacement));
    await screen.findByText(/Saved questions need to be read again/);
    expect(screen.queryByRole("group", { name: "Saved question 1?" })).not.toBeInTheDocument();
    expect(screen.getByText("Changed original message.")).toBeInTheDocument();
    expect(api.asyncQuestionsPage).toHaveBeenCalledTimes(1);
    expect(api.readAsyncQuestion).not.toHaveBeenCalled();
  });

  it.each(["running", "failed", "interrupted", "awaiting", "writer", "runtime", "account"])("keeps saved questions inert while %s prevents safe staging", async reason => {
    const value = questionStatus();
    if (reason === "running" || reason === "failed" || reason === "interrupted") value.conversation!.turns[0].phase = reason;
    if (reason === "awaiting") value.conversation!.turns[0].requests = [{ id: "request-question", kind: "command", text: "Waiting", questions: [], state: "awaiting", response: null, commandId: null }];
    if (reason === "runtime") value.runtimeAvailable = false;
    if (reason === "account") value.signedIn = false;
    const api = questionApi(value);
    render(<DirectConversation {...propsFor(api)} writeBlockReason={reason === "writer" ? "Writer unavailable" : undefined} />);
    await waitForCard();
    expect(screen.getByRole("radio", { name: "Thorough" })).toBeDisabled();
    expect(add()).toBeDisabled();
    expect(api.readAsyncQuestion).not.toHaveBeenCalled();
  });

  it("disables staging through an in-flight and then unconfirmed send", async () => {
    const api = questionApi(); const pending = deferredQuestion<DirectChatStatus>();
    api.send.mockReturnValue(pending.promise);
    render(<DirectConversation {...propsFor(api)} />); await waitForCard();
    await userEvent.click(screen.getByRole("radio", { name: "Fast" }));
    fireEvent.change(composer(), { target: { value: "Follow up" } });
    await userEvent.click(screen.getByRole("button", { name: "Send message" }));
    expect(add()).toBeDisabled();
    await act(async () => pending.reject(new Error("lost reply")));
    await screen.findByText(/The send reply was interrupted/);
    expect(screen.queryByRole("button", { name: "Add answer to draft" })).not.toBeInTheDocument();
    expect(api.readAsyncQuestion).not.toHaveBeenCalled();
    expect(api.send).toHaveBeenCalledTimes(1);
  });

  it.each(["visibility", "copy", "writer", "conversation", "project"])("does not revive a pending answer after a %s A→B→A transition", async change => {
    const api = questionApi(); const pending = deferredQuestion<DirectQuestionEvidenceGroup>();
    api.readAsyncQuestion.mockReturnValueOnce(pending.promise);
    const props = propsFor(api); const view = render(<DirectConversation {...props} />);
    await waitForCard();
    fireEvent.change(composer(), { target: { value: "Keep my draft" } });
    await userEvent.click(screen.getByRole("radio", { name: "Fast" }));
    await userEvent.click(add());
    await screen.findByText("Checking the original question…");
    if (change === "visibility") view.rerender(<DirectConversation {...props} active={false} />);
    if (change === "copy") view.rerender(<DirectConversation {...props} preferredWorkingCopyId="other-copy" />);
    if (change === "writer") view.rerender(<DirectConversation {...props} writeBlockReason="Writer temporarily unavailable" />);
    if (change === "conversation") view.rerender(<DirectConversation {...props} conversationId="conversation-b" />);
    if (change === "project") view.rerender(<DirectConversation {...props} project={{ id: "project-b", name: "Other" }} />);
    view.rerender(<DirectConversation {...props} />);
    await act(async () => pending.resolve(savedQuestion()));
    expect(composer()).toHaveValue("Keep my draft");
    expect(screen.queryByText("Added to draft")).not.toBeInTheDocument();
    expect(api.readAsyncQuestion).toHaveBeenCalledTimes(1);
    expect(api.send).not.toHaveBeenCalled(); expect(api.reply).not.toHaveBeenCalled();
  });

  it("ignores a delayed answer after unmount and does not mutate the retained draft", async () => {
    const api = questionApi(); const pending = deferredQuestion<DirectQuestionEvidenceGroup>();
    api.readAsyncQuestion.mockReturnValueOnce(pending.promise);
    const view = render(<DirectConversation {...propsFor(api)} />); await waitForCard();
    await userEvent.click(screen.getByRole("radio", { name: "Fast" })); await userEvent.click(add());
    view.unmount(); await act(async () => pending.resolve(savedQuestion()));
    expect(directChatOwner(api, { projectId: project.id, conversationId: "conversation-a" }).snapshot().draft).toBe("");
  });

  it("does not stage a pending answer after a failed history refresh removes its proof", async () => {
    const api = questionApi(); const pending = deferredQuestion<DirectQuestionEvidenceGroup>();
    api.readAsyncQuestion.mockReturnValueOnce(pending.promise);
    render(<DirectConversation {...propsFor(api)} />); await waitForCard();
    await userEvent.click(screen.getByRole("radio", { name: "Fast" })); await userEvent.click(add());
    api.asyncQuestionsPage.mockRejectedValueOnce(new Error("revoked"));
    await userEvent.click(screen.getByRole("button", { name: "Refresh saved questions" }));
    await screen.findByText(/Saved questions could not be read/);
    expect(screen.queryByRole("group", { name: "Saved question 1?" })).not.toBeInTheDocument();
    await act(async () => pending.resolve(savedQuestion()));
    expect(composer()).toHaveValue("");
    expect(api.send).not.toHaveBeenCalled();
  });

  it("clears historical cards when current conversation access fails", async () => {
    const api = questionApi(); render(<DirectConversation {...propsFor(api)} />); await waitForCard();
    api.status.mockRejectedValueOnce(new Error("access revoked"));
    await userEvent.click(screen.getByLabelText("Conversation options"));
    await userEvent.click(screen.getByRole("button", { name: "Refresh conversation" }));
    await waitFor(() => expect(screen.queryByRole("group", { name: "Saved question 1?" })).not.toBeInTheDocument());
    expect(api.readAsyncQuestion).not.toHaveBeenCalled();
  });
});
