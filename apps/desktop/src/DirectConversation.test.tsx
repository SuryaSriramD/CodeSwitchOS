import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { DirectConversation } from "./DirectConversation";
import { createDemoApi } from "./demo";
import { preparedMessageFixture } from "./direct-chat-test-fixtures";
import { createDirectChatApi, type ClaudeLoginStatus, type CodexLoginStatus, type ContinuationPreview, type DirectChatApi, type DirectChatConversation, type DirectChatStatus, type DirectChatTurn } from "./direct-chat-api";

const project = { id: "project-a", name: "Fieldnotes", rootPath: "/projects/fieldnotes" };
const turn = (fields: Partial<DirectChatTurn> = {}): DirectChatTurn => ({ id: "turn-1", commandId: "prior-command", prompt: "Fix the filter",
  phase: "completed", events: [{ sequence: 1, kind: "message", text: "The filter now handles completed tasks." }], usage: null, error: null, ...fields });
const conversation = (turns = [turn()]): DirectChatConversation => ({ id: "conversation-a", projectId: project.id, title: "Fix the filter", updatedAt: 1790337600000, turns });
const status = (fields: Partial<DirectChatStatus> = {}): DirectChatStatus => ({ runtimeAvailable: true, signedIn: true, runtimeVersion: "codex-cli test",
  error: null, conversations: [], conversation: null, ...fields });
const withConversation = (value: DirectChatConversation) => status({ conversation: value, conversations: [value] });
const apiFor = (initial = status()) => ({
  prepare: vi.fn<DirectChatApi["prepare"]>().mockImplementation(async input => preparedMessageFixture(input)),
  status: vi.fn<DirectChatApi["status"]>().mockResolvedValue(initial),
  send: vi.fn<DirectChatApi["send"]>().mockImplementation(async request => withConversation(conversation([turn({ prompt: request.prompt, commandId: request.commandId, phase: "running", events: [], requestedSettings: request.settings, workingCopyId: request.workingCopyId, selectedSkill: request.selectedSkill, parallelEnabled: request.parallelEnabled })]))),
  stop: vi.fn<DirectChatApi["stop"]>().mockResolvedValue(withConversation(conversation([turn({ phase: "stopped" })]))),
});
const propsFor = (api: DirectChatApi) => ({ api, project, conversationId: null, onConversationCreated: vi.fn(), onCatalog: vi.fn(), onChooseProject: vi.fn() });
beforeEach(() => localStorage.clear());
const openOptions = async () => { const trigger = screen.getByLabelText("Conversation options"); if (!trigger.closest("details")?.open) await userEvent.click(trigger); };
const modelTrigger = () => screen.getByRole("button", { name: "Model and reasoning" });
const openModels = async () => {
  if (modelTrigger().getAttribute("aria-expanded") !== "true") await userEvent.click(modelTrigger());
  const choose = screen.queryByRole("button", { name: "Choose model" });
  if (choose) await userEvent.click(choose);
};
const chooseProvider = async (provider: "codex" | "claude") => { await openModels(); await userEvent.click(screen.getByRole("tab", { name: provider === "claude" ? "Claude Code" : "Codex" })); };
const chooseModel = async (label: string) => { await openModels(); await userEvent.click(await screen.findByRole("radio", { name: label })); };
const input = () => screen.getByRole("textbox", { name: "Message Codex" });
const ready = () => waitFor(() => expect(screen.getByText("Enter to send · Shift + Enter for a new line")).toBeInTheDocument());
function deferred<T>() { let resolve!: (value: T) => void; let reject!: (error: unknown) => void; const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; }); return { promise, resolve, reject }; }

describe("direct project conversation", () => {
  it("opens a project-aware chat without plan review or team setup", async () => {
    const api = apiFor();
    render(<DirectConversation {...propsFor(api)} />);
    await ready();
    expect(screen.getByRole("heading", { name: /What should we work on in Fieldnotes\s*\?/ })).toBeInTheDocument();
    expect(screen.queryByText(/plan review|production team|confirm plan/i)).not.toBeInTheDocument();
    expect(api.send).not.toHaveBeenCalled();
    expect(api.status).toHaveBeenCalledExactlyOnceWith({ projectId: project.id, conversationId: null, provider: "codex" });
  });

  it("shows checkpoint export for a saved continuation without dispatching it", async () => {
    const saved = { ...conversation(), checkpoint: { sourceConversationId: "source-conversation", sourceProvider: "claude" as const,
      targetProvider: "codex" as const, commandId: crypto.randomUUID(), digest: "d".repeat(64), omittedTurns: 0 } };
    const api = apiFor(withConversation(saved)), exportApi = createDemoApi();
    const preview = vi.spyOn(exportApi, "previewCheckpointExport"), save = vi.spyOn(exportApi, "saveChatExport");
    render(<DirectConversation {...propsFor(api)} conversationId={saved.id} exportApi={exportApi} />);
    expect(await screen.findByRole("region", { name: "Checkpoint archive export" })).toBeVisible();
    expect(screen.getByRole("heading", { name: "Export selected checkpoint evidence" })).toBeVisible();
    expect(preview).not.toHaveBeenCalled(); expect(save).not.toHaveBeenCalled(); expect(api.send).not.toHaveBeenCalled();
  });

  it("sends on Enter directly and retains the exact project and prompt", async () => {
    const api = apiFor(); const props = propsFor(api);
    render(<DirectConversation {...props} />); await ready();
    await userEvent.type(input(), "Fix the filter{Enter}");
    await screen.findByRole("button", { name: "Stop Codex" });
    expect(api.send).toHaveBeenCalledExactlyOnceWith({ projectId: project.id, conversationId: null, prompt: "Fix the filter", commandId: expect.any(String), intentId: expect.any(String), provider: "codex", parallelEnabled: false, settings: { model: null, effort: null } });
    expect(props.onConversationCreated).toHaveBeenCalledWith("conversation-a");
    expect(props.onCatalog).toHaveBeenLastCalledWith([expect.objectContaining({ id: "conversation-a" })]);
    expect(input()).toHaveValue("");
  });

  it("keeps Shift+Enter as a newline and blocks duplicate sends while a reply is pending", async () => {
    const api = apiFor(); const pending = deferred<DirectChatStatus>(); api.send.mockReturnValueOnce(pending.promise);
    render(<DirectConversation {...propsFor(api)} />); await ready();
    await userEvent.type(input(), "First line{Shift>}{Enter}{/Shift}Second line");
    expect(input()).toHaveValue("First line\nSecond line"); expect(api.send).not.toHaveBeenCalled();
    await userEvent.dblClick(screen.getByRole("button", { name: "Send message" }));
    expect(api.send).toHaveBeenCalledOnce();
    expect(screen.getByRole("button", { name: "Send message" })).toBeDisabled();
    const request = api.send.mock.calls[0][0];
    await act(async () => pending.resolve(withConversation(conversation([turn({ commandId: request.commandId, prompt: request.prompt })]))));
    expect(input()).toHaveValue("");
  });

  it("sends a follow-up to the same conversation without another setup step", async () => {
    const api = apiFor(withConversation(conversation()));
    render(<DirectConversation {...propsFor(api)} conversationId="conversation-a" />); await ready();
    await userEvent.type(input(), "Add coverage{Enter}");
    await waitFor(() => expect(api.send).toHaveBeenCalledOnce());
    expect(api.send.mock.calls[0][0]).toMatchObject({ projectId: project.id, conversationId: "conversation-a", prompt: "Add coverage" });
  });

  it("preserves separate drafts across project navigation and remounts", async () => {
    const api = apiFor(); const props = propsFor(api);
    const view = render(<DirectConversation {...props} />); await ready();
    await userEvent.type(input(), "Unsent Fieldnotes idea");
    view.rerender(<DirectConversation {...props} project={{ ...project, id: "project-b", name: "Other" }} />);
    expect(input()).toHaveValue(""); await ready();
    await userEvent.type(input(), "Other project idea");
    view.rerender(<DirectConversation {...props} />);
    expect(input()).toHaveValue("Unsent Fieldnotes idea");
    view.unmount(); render(<DirectConversation {...props} />);
    expect(input()).toHaveValue("Unsent Fieldnotes idea");
  });

  it("recovers an interrupted send by exact receipt without sending twice", async () => {
    const api = apiFor(); api.send.mockRejectedValueOnce(new Error("lost reply"));
    const props = propsFor(api); const view = render(<DirectConversation {...props} />); await ready();
    await userEvent.type(input(), "Fix the filter{Enter}");
    await screen.findByText(/The send reply was interrupted/);
    const request = api.send.mock.calls[0][0];
    await openOptions(); await userEvent.click(screen.getByRole("button", { name: "Refresh conversation" }));
    expect(api.status).toHaveBeenLastCalledWith({ projectId: project.id, conversationId: null, commandId: request.commandId, provider: "codex" });
    expect(screen.getByRole("button", { name: "Send message" })).toBeDisabled();
    view.unmount(); render(<DirectConversation {...props} />);
    expect(input()).toHaveValue("Fix the filter"); expect(screen.getByRole("button", { name: "Send message" })).toBeDisabled();
    api.status.mockResolvedValue(withConversation(conversation([turn({ commandId: request.commandId, phase: "running" })])));
    await openOptions(); await userEvent.click(screen.getByRole("button", { name: "Refresh conversation" }));
    await screen.findByRole("button", { name: "Stop Codex" });
    expect(api.send).toHaveBeenCalledOnce(); expect(input()).toHaveValue("");
    expect(props.onConversationCreated).toHaveBeenCalledWith("conversation-a");
  });

  it("retains a refused prompt until login is restored and the user sends again", async () => {
    const api = apiFor(); api.send.mockImplementationOnce(async request => status({ signedIn: false, error: "Codex login expired.", submissionRefusal: { projectId: request.projectId, commandId: request.commandId, intentId: request.intentId } }));
    render(<DirectConversation {...propsFor(api)} />); await ready();
    await userEvent.type(input(), "Fix the filter{Enter}");
    await screen.findByText("Codex login expired."); expect(input()).toHaveValue("Fix the filter");
    expect(screen.getByRole("button", { name: "Send message" })).toBeDisabled();
    await openOptions(); await userEvent.click(screen.getByRole("button", { name: "Refresh conversation" })); await ready();
    expect(api.send).toHaveBeenCalledOnce();
    await userEvent.click(screen.getByRole("button", { name: "Send message" }));
    await screen.findByRole("button", { name: "Stop Codex" }); expect(api.send).toHaveBeenCalledTimes(2);
    expect(api.send.mock.calls[0][0].commandId).not.toBe(api.send.mock.calls[1][0].commandId);
  });

  it("shows real output and reported usage with command activity collapsed", async () => {
    const completed = turn({ events: [{ sequence: 1, kind: "message", text: "Implemented the filter.\n```js\nfilterTasks(tasks)\n```" },
      { sequence: 2, kind: "command", text: "node --test\n6 checks passed" }, { sequence: 3, kind: "file", text: "Updated task-filter.mjs" }],
      usage: { inputTokens: 2000, outputTokens: 500, cachedInputTokens: 1000 } });
    const onChanges = vi.fn(); render(<DirectConversation {...propsFor(apiFor(withConversation(conversation([completed]))))} conversationId="conversation-a" onChanges={onChanges} />);
    await screen.findByText("Implemented the filter."); expect(screen.getByText("filterTasks(tasks)")).toBeInTheDocument();
    expect(screen.getByText("2,500 tokens")).toHaveAttribute("title", "2,000 input · 1,000 cached input · 500 output");
    expect(screen.getByText(/node --test\s+6 checks passed/).closest("details")).not.toHaveAttribute("open");
    await userEvent.click(screen.getByText("Activity"));
    expect(screen.getByText(/node --test\s+6 checks passed/).closest("details")).toHaveAttribute("open");
    await userEvent.click(screen.getByRole("button", { name: "Review changes" })); expect(onChanges).toHaveBeenCalledOnce();
  });

  it("stops only the displayed live turn and lets the user prepare a follow-up", async () => {
    const api = apiFor(withConversation(conversation([turn({ phase: "running" })])));
    render(<DirectConversation {...propsFor(api)} conversationId="conversation-a" />);
    await screen.findByRole("button", { name: "Stop Codex" });
    await userEvent.type(input(), "Next request");
    await userEvent.click(screen.getByRole("button", { name: "Stop Codex" }));
    expect(api.stop).toHaveBeenCalledExactlyOnceWith({ projectId: project.id, conversationId: "conversation-a", turnId: "turn-1" });
    await screen.findByRole("button", { name: "Send message" }); expect(input()).toHaveValue("Next request");
    expect(api.send).not.toHaveBeenCalled();
  });

  it("opens a fresh draft after the accepted conversation is selected", async () => {
    const api = apiFor(); const props = propsFor(api); const view = render(<DirectConversation {...props} />); await ready();
    await userEvent.type(input(), "Fix the filter{Enter}"); await screen.findByRole("button", { name: "Stop Codex" });
    api.status.mockResolvedValue(withConversation(conversation()));
    view.rerender(<DirectConversation {...props} conversationId="conversation-a" />);
    await userEvent.type(input(), "Draft follow-up");
    api.status.mockResolvedValue(status()); view.rerender(<DirectConversation {...props} conversationId={null} />);
    await screen.findByRole("heading", { name: /What should we work on in Fieldnotes\s*\?/ }); expect(input()).toHaveValue("");
    api.status.mockResolvedValue(withConversation(conversation())); view.rerender(<DirectConversation {...props} conversationId="conversation-a" />);
    expect(input()).toHaveValue("Draft follow-up");
  });

  it("keeps the browser honest and does not simulate a coding response", async () => {
    const api = createDirectChatApi(false); render(<DirectConversation {...propsFor(api)} />);
    await screen.findByText("Open the CodeSwitchOS desktop app to use coding agents.");
    await userEvent.type(input(), "Build a feature"); expect(screen.getByRole("button", { name: "Send message" })).toBeDisabled();
    expect(screen.queryByLabelText("Your message")).not.toBeInTheDocument();
  });

  it("keeps an oversized Unicode message local and allows editing it down", async () => {
    const api = apiFor(); render(<DirectConversation {...propsFor(api)} />); await ready();
    fireEvent.change(input(), { target: { value: "🚀".repeat(9000) } });
    expect(screen.getByRole("alert")).toHaveTextContent("This message is too long.");
    expect(screen.getByRole("button", { name: "Send message" })).toBeDisabled();
    expect(api.send).not.toHaveBeenCalled();
    fireEvent.change(input(), { target: { value: "Build a launcher" } });
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Send message" })).toBeEnabled();
  });
});

describe("provider sessions and inline controls", () => {
  it("keeps the draft when choosing Claude and defaults delegation off", async () => {
    const api = apiFor(); api.status.mockImplementation(async request => status({ provider: request.provider }));
    render(<DirectConversation {...propsFor(api)} />); await ready();
    await userEvent.type(input(), "Keep this task");
    await openOptions(); expect(screen.getByRole("checkbox", { name: "Parallel agents" })).not.toBeChecked();
    await chooseProvider("claude");
    await ready(); expect(screen.getByRole("textbox", { name: "Message Claude Code" })).toHaveValue("Keep this task");
    await userEvent.click(screen.getByRole("button", { name: "Send message" }));
    expect(api.send).toHaveBeenCalledWith(expect.objectContaining({ provider: "claude", parallelEnabled: false, prompt: "Keep this task" }));
  });
  it("retries an uncertain permission response with the original command identity", async () => {
    const request = { id: "approval-a", kind: "command" as const, text: "Run npm test", questions: [], state: "awaiting" as const, response: null, commandId: null };
    const active = conversation([turn({ phase: "running", requests: [request] })]);
    const api = { ...apiFor(withConversation(active)), reply: vi.fn<NonNullable<DirectChatApi["reply"]>>().mockRejectedValueOnce(new Error("lost reply")) };
    api.reply.mockResolvedValue(withConversation(conversation([turn({ phase: "running", requests: [{ ...request, state: "written" }] })])));
    render(<DirectConversation {...propsFor(api)} conversationId={active.id} />);
    await userEvent.click(await screen.findByRole("button", { name: "Allow once" }));
    await screen.findByText(/The answer reply was interrupted/);
    await userEvent.click(screen.getByRole("button", { name: "Allow once" }));
    await screen.findByText("Answer recorded. Waiting for the provider…");
    expect(api.reply).toHaveBeenCalledTimes(2); expect(api.reply.mock.calls[1][0]).toEqual(api.reply.mock.calls[0][0]);
    expect(api.send).not.toHaveBeenCalled();
  });
  it("returns answers to the original inline question", async () => {
    const request = { id: "question-a", kind: "questions" as const, text: "Answer to continue", state: "awaiting" as const, response: null, commandId: null,
      questions: [{ id: "db", header: "Database", question: "Which database?", isOther: true, isSecret: false, options: [{ label: "SQLite", description: "Local" }] }] };
    const active = conversation([turn({ phase: "running", requests: [request] })]);
    const api = { ...apiFor(withConversation(active)), reply: vi.fn<NonNullable<DirectChatApi["reply"]>>().mockResolvedValue(withConversation(active)) };
    render(<DirectConversation {...propsFor(api)} conversationId={active.id} />);
    expect(await screen.findByRole("button", { name: "Send answer" })).toBeDisabled();
    await userEvent.click(screen.getByRole("radio", { name: /SQLite/ }));
    await userEvent.click(screen.getByRole("button", { name: "Send answer" }));
    expect(api.reply).toHaveBeenCalledWith(expect.objectContaining({ conversationId: active.id, turnId: "turn-1", requestId: "question-a", response: { kind: "questions", answers: { db: "SQLite" } } }));
  });
  it.each(["approveOnce", "decline"] as const)("binds provider authorization %s to its displayed original request", async decision => {
    const request = { id: "profile-authorization-a", kind: "profileAuthorization" as const,
      text: "Authorize Claude Code 2.1.283 for Fieldnotes, Local copy, verified account 1234. Existing app limits remain 2 active and 10 total attempts. Unattended settings remain unchanged.",
      questions: [], state: "awaiting" as const, response: null, commandId: null };
    const active = conversation([turn({ phase: "preparing", requests: [request] })]);
    const api = { ...apiFor(withConversation(active)), reply: vi.fn<NonNullable<DirectChatApi["reply"]>>().mockResolvedValue(withConversation(active)) };
    render(<DirectConversation {...propsFor(api)} conversationId={active.id} />);
    const approve = await screen.findByRole("button", { name: "Authorize this provider profile" });
    expect(screen.getByRole("heading", { name: "Authorize a provider for this project" })).toBeInTheDocument();
    expect(screen.getByText(request.text)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Allow once" })).not.toBeInTheDocument();
    expect(api.reply).not.toHaveBeenCalled();
    await userEvent.click(decision === "approveOnce" ? approve : screen.getByRole("button", { name: "Decline" }));
    expect(api.reply).toHaveBeenCalledWith(expect.objectContaining({ projectId: project.id, conversationId: active.id,
      turnId: "turn-1", requestId: request.id, response: { kind: "approval", decision } }));
    expect(api.send).not.toHaveBeenCalled();
  });
  it("recovers provider authorization replies using the original command without repeating Send", async () => {
    const request = { id: "profile-retry", kind: "profileAuthorization" as const, text: "Add only this qualified provider profile; limits remain unchanged.", questions: [], state: "awaiting" as const, response: null, commandId: null };
    const active = conversation([turn({ phase: "preparing", requests: [request] })]);
    const api = { ...apiFor(withConversation(active)), reply: vi.fn<NonNullable<DirectChatApi["reply"]>>().mockRejectedValueOnce(new Error("lost authorization reply")) };
    api.reply.mockResolvedValue(withConversation(conversation([turn({ phase: "preparing", requests: [{ ...request, state: "resolved" }] })])));
    render(<DirectConversation {...propsFor(api)} conversationId={active.id} />);
    await userEvent.click(await screen.findByRole("button", { name: "Authorize this provider profile" }));
    await screen.findByText(/The answer reply was interrupted/);
    await userEvent.click(screen.getByRole("button", { name: "Authorize this provider profile" }));
    await screen.findByText("Resolved");
    expect(api.reply).toHaveBeenCalledTimes(2);
    expect(api.reply.mock.calls[1][0]).toEqual(api.reply.mock.calls[0][0]);
    expect(api.send).not.toHaveBeenCalled();
  });
  it("labels unknown spending as approval for only this exact turn", async () => {
    const request = { id: "usage-a", kind: "spending" as const, text: "Extra charges or credits are unknown. Helpers remain disabled.", questions: [], state: "awaiting" as const, response: null, commandId: null };
    const active = conversation([turn({ phase: "preparing", requests: [request] })]);
    const api = { ...apiFor(withConversation(active)), reply: vi.fn<NonNullable<DirectChatApi["reply"]>>().mockResolvedValue(withConversation(active)) };
    render(<DirectConversation {...propsFor(api)} conversationId={active.id} />);
    await userEvent.click(await screen.findByRole("button", { name: "Approve this turn" }));
    expect(api.reply).toHaveBeenCalledWith(expect.objectContaining({ requestId: request.id, response: { kind: "approval", decision: "approveOnce" } }));
    expect(api.send).not.toHaveBeenCalled();
  });
  it("requires explicit missing finite limits before confirming setup", async () => {
    const request = { id: "enrollment-a", kind: "enrollment" as const, text: "Existing project limits remain unchanged. Choose finite account attempt limits; these are not a money cap.", state: "awaiting" as const, response: null, commandId: null,
      questions: [
        { id: "account-active", header: "account limit", question: "Account simultaneous app attempts", isOther: false, isSecret: false, options: [{ label: "1", description: "One active attempt" }] },
        { id: "account-total", header: "account limit", question: "Account total app attempts", isOther: true, isSecret: false, options: null },
      ] };
    const active = conversation([turn({ phase: "preparing", requests: [request] })]);
    const api = { ...apiFor(withConversation(active)), reply: vi.fn<NonNullable<DirectChatApi["reply"]>>().mockResolvedValue(withConversation(active)) };
    render(<DirectConversation {...propsFor(api)} conversationId={active.id} />);
    const confirm = await screen.findByRole("button", { name: "Confirm limits and enable coding" });
    expect(confirm).toBeDisabled();
    expect(screen.getByRole("radio", { name: /One active attempt/ })).not.toBeChecked();
    await userEvent.click(screen.getByRole("radio", { name: /One active attempt/ }));
    expect(confirm).toBeDisabled();
    await userEvent.type(screen.getByRole("textbox", { name: "Your answer" }), "5");
    await userEvent.click(confirm);
    expect(api.reply).toHaveBeenCalledWith(expect.objectContaining({ requestId: request.id, response: { kind: "questions", answers: { "account-active": "1", "account-total": "5" } } }));
    expect(api.send).not.toHaveBeenCalled();
  });
  it("does not send after a dirty-file dialog resolves in another project", async () => {
    const api = apiFor(); const gate = deferred<boolean>(); const props = propsFor(api);
    const view = render(<DirectConversation {...props} beforeSend={() => gate.promise} />); await ready();
    await userEvent.type(input(), "Original project task{Enter}");
    view.rerender(<DirectConversation {...props} project={{ ...project, id: "project-b" }} beforeSend={() => gate.promise} />);
    await act(async () => gate.resolve(true));
    expect(api.send).not.toHaveBeenCalled();
    view.rerender(<DirectConversation {...props} />); expect(input()).toHaveValue("Original project task");
  });
  it("labels an isolated copy and routes its changes to that exact copy", async () => {
    const c = { ...conversation([turn({ events: [{ sequence: 1, kind: "file" as const, text: "src/app.ts" }] })]),
      workingCopy: { projectId: project.id, workingCopyId: "agent:copy-a", rootGeneration: "generation-a" }, workingCopyRoot: "/managed/copy-a" };
    const onChanges = vi.fn(); render(<DirectConversation {...propsFor(apiFor(withConversation(c)))} conversationId={c.id} onChanges={onChanges} />);
    expect((await screen.findByText("Isolated copy")).closest("button")).toHaveAttribute("title", "/managed/copy-a");
    await userEvent.click(screen.getByRole("button", { name: "Review changes" })); expect(onChanges).toHaveBeenCalledWith("agent:copy-a");
  });
});

it("verifies a reviewed cross-provider checkpoint without sending a coding turn or losing the source draft", async () => {
  const checkpoint:ContinuationPreview={schemaVersion:2,handoffId:"handoff-a",sourceConversationId:"conversation-a",sourceProvider:"codex",targetProvider:"claude",content:"Reviewed saved reference",digest:"d".repeat(64),omittedTurns:0,workingCopyId:"original",verification:{state:"required",reason:null,commandId:null}};
  const source={...conversation(),provider:"codex" as const};const api={...apiFor(withConversation(source)),previewContinuation:vi.fn().mockResolvedValue(checkpoint),verifyContinuation:vi.fn().mockResolvedValue({...checkpoint,verification:{state:"verified",reason:null,commandId:"verified-a"}}),createContinuation:vi.fn()};
  const next={...conversation([]),id:"claude-continuation",provider:"claude" as const,checkpoint:{sourceConversationId:source.id,sourceProvider:"codex" as const,targetProvider:"claude" as const,digest:checkpoint.digest,omittedTurns:0}};api.createContinuation.mockResolvedValue(withConversation(next));
  const props=propsFor(api);render(<DirectConversation {...props} conversationId={source.id}/>);await ready();await userEvent.type(input(),"Keep this draft");
  await openOptions(); await userEvent.click(screen.getByRole("button",{name:"Continue with Claude Code"}));
  await screen.findByRole("heading",{name:"Continue with Claude Code"});expect(api.send).not.toHaveBeenCalled();
  expect(screen.queryByRole("button",{name:"Create continuation"})).not.toBeInTheDocument();
  await userEvent.click(screen.getByRole("button",{name:"Verify checkpoint"}));
  await userEvent.click(await screen.findByRole("button",{name:"Create continuation"}));
  await waitFor(()=>expect(props.onConversationCreated).toHaveBeenCalledWith(next.id));
  expect(api.createContinuation).toHaveBeenCalledWith({projectId:project.id,conversationId:source.id,targetProvider:"claude",digest:"d".repeat(64),commandId:expect.any(String)});
  expect(input()).toHaveValue("Keep this draft");expect(api.send).not.toHaveBeenCalled();
});
it("retries the same reviewed continuation receipt after a lost creation reply", async () => {
  const checkpoint:ContinuationPreview={schemaVersion:2,handoffId:"handoff-a",sourceConversationId:"conversation-a",sourceProvider:"codex",targetProvider:"claude",content:"Reference",digest:"e".repeat(64),omittedTurns:0,workingCopyId:"original",verification:{state:"required",reason:null,commandId:null}};
  const api={...apiFor(withConversation({...conversation(),provider:"codex" as const})),previewContinuation:vi.fn().mockResolvedValue(checkpoint),verifyContinuation:vi.fn().mockResolvedValue({...checkpoint,verification:{state:"verified",reason:null,commandId:"verified-a"}}),createContinuation:vi.fn().mockRejectedValue(new Error("lost reply"))};
  render(<DirectConversation {...propsFor(api)} conversationId="conversation-a"/>);await ready();await openOptions(); await userEvent.click(screen.getByRole("button",{name:"Continue with Claude Code"}));
  await userEvent.click(await screen.findByRole("button",{name:"Verify checkpoint"}));
  await userEvent.click(await screen.findByRole("button",{name:"Create continuation"}));await screen.findByText("lost reply");
  await userEvent.click(screen.getByRole("button",{name:"Create continuation"}));await waitFor(()=>expect(api.createContinuation).toHaveBeenCalledTimes(2));
  expect(api.createContinuation.mock.calls[1][0]).toEqual(api.createContinuation.mock.calls[0][0]);
});
it("selects an exact approved Skill only for the next accepted message", async () => {
  const reference={namespace:"local",name:"review",version:"1",bundleHash:"f".repeat(64)};
  const api={...apiFor(),skills:vi.fn().mockResolvedValue([{reference,unavailableReason:null}])};
  render(<DirectConversation {...propsFor(api)}/>);await ready();
  await openOptions(); await userEvent.click(screen.getByText("Skill",{selector:"summary"}));await screen.findByRole("option",{name:"local/review · 1"});
  await userEvent.selectOptions(screen.getByRole("combobox",{name:"Skill for this message"}),reference.bundleHash);
  await userEvent.type(input(),"Review this function{Enter}");await waitFor(()=>expect(api.send).toHaveBeenCalledOnce());
  expect(api.send.mock.calls[0][0]).toMatchObject({selectedSkill:reference});expect(screen.getByLabelText("Skill for this message")).toHaveValue("");
});

it("binds a new conversation to the explicitly selected copy and keeps follow-ups there",async()=>{
 const api=apiFor(),props=propsFor(api),binding={projectId:project.id,workingCopyId:"agent:chosen",rootGeneration:"chosen-root"};
 api.send.mockImplementation(async request=>withConversation({...conversation([turn({commandId:request.commandId,prompt:request.prompt,workingCopyId:request.workingCopyId})]),workingCopy:binding,workingCopyRoot:"/managed/chosen"}));
 const view=render(<DirectConversation {...props} preferredWorkingCopyId="agent:chosen"/>);await ready();expect(screen.getByText("Isolated copy")).toBeInTheDocument();
 await userEvent.type(input(),"Work in this copy{Enter}");await waitFor(()=>expect(api.send).toHaveBeenCalledTimes(1));expect(api.send.mock.calls[0][0]).toMatchObject({workingCopyId:"agent:chosen",conversationId:null});await waitFor(()=>expect(input()).toHaveValue(""));
 view.rerender(<DirectConversation {...props} preferredWorkingCopyId="other-worktree"/>);
 await userEvent.type(input(),"Continue here{Enter}");await waitFor(()=>expect(api.send).toHaveBeenCalledTimes(2));expect(api.send.mock.calls[1][0]).toMatchObject({workingCopyId:"agent:chosen",conversationId:"conversation-a"});expect(screen.getByText("Isolated copy").closest("button")).toHaveAttribute("title","/managed/chosen");
});
it("omits original selection so native independent-chat admission may choose a peer",async()=>{
 const api=apiFor();render(<DirectConversation {...propsFor(api)} preferredWorkingCopyId="original"/>);await ready();await userEvent.type(input(),"Independent task{Enter}");await waitFor(()=>expect(api.send).toHaveBeenCalledOnce());expect(api.send.mock.calls[0][0]).not.toHaveProperty("workingCopyId");
});
it("does not retarget a new message when the selected working copy changes during Save All",async()=>{
 const api=apiFor(),props=propsFor(api),gate=deferred<boolean>();const view=render(<DirectConversation {...props} preferredWorkingCopyId="agent:first" beforeSend={()=>gate.promise}/>);await ready();await userEvent.type(input(),"Original copy task{Enter}");view.rerender(<DirectConversation {...props} preferredWorkingCopyId="linked:second" beforeSend={()=>gate.promise}/>);await act(async()=>gate.resolve(true));expect(api.send).not.toHaveBeenCalled();expect(input()).toHaveValue("Original copy task");expect(screen.getByText("Linked worktree")).toBeInTheDocument();
});

const modelCatalog = (provider: "codex" | "claude" = "codex") => ({ provider, runtimeVersion: "test", unavailableReason: null,
  models: [{ id: `${provider}-qualified`, label: `${provider} qualified model`, efforts: ["low", "high"], defaultEffort: "low", isDefault: true },
    { id: `${provider}-fast`, label: `${provider} fast model`, efforts: ["low"], defaultEffort: "low", isDefault: false }] });

describe("model and effort controls", () => {
  it("sends the selected model and effort, freezes them while running, and exposes real usage", async () => {
    const api = { ...apiFor(), models: vi.fn().mockResolvedValue(modelCatalog()) };
    render(<DirectConversation {...propsFor(api)} />); await ready();
    await openModels(); await screen.findByRole("radio", { name: "codex qualified model" });
    await chooseModel("codex qualified model");
    fireEvent.change(screen.getByRole("slider", { name: "Reasoning effort" }), { target: { value: "1" } });
    await userEvent.type(input(), "Use these settings{Enter}");
    await screen.findByRole("button", { name: "Stop Codex" });
    expect(api.send).toHaveBeenCalledWith(expect.objectContaining({ settings: { model: "codex-qualified", effort: "high" } }));
    expect(modelTrigger()).toBeDisabled();
    expect(screen.queryByRole("dialog", { name: "Model and reasoning" })).not.toBeInTheDocument();
  });
  it("ignores a stale provider model catalogue and retains provider-specific draft choices", async () => {
    const oldModels = deferred<ReturnType<typeof modelCatalog>>();
    const api = { ...apiFor(), models: vi.fn().mockImplementation(({ provider }) => provider === "codex" ? oldModels.promise : Promise.resolve(modelCatalog("claude"))) };
    api.status.mockImplementation(async request => status({ provider: request.provider }));
    render(<DirectConversation {...propsFor(api)} />); await ready();
    await chooseProvider("claude");
    await openModels(); await screen.findByRole("radio", { name: "claude qualified model" });
    await act(async () => oldModels.resolve(modelCatalog()));
    expect(screen.queryByRole("radio", { name: "codex qualified model" })).not.toBeInTheDocument();
    await chooseModel("claude qualified model");
    await chooseProvider("codex");
    await openModels(); await screen.findByRole("radio", { name: "codex qualified model" });
    expect(screen.getByRole("radio", { name: "Provider default" })).toBeChecked();
    await chooseProvider("claude");
    await openModels(); await screen.findByRole("radio", { name: "claude qualified model" });
    expect(screen.getByRole("radio", { name: "claude qualified model" })).toBeChecked();
  });
  it("keeps Provider default usable when model discovery fails", async () => {
    const api = { ...apiFor(), models: vi.fn().mockRejectedValue(new Error("discovery failed")) };
    render(<DirectConversation {...propsFor(api)} />); await ready();
    await waitFor(() => expect(modelTrigger()).toBeEnabled());
    await userEvent.click(modelTrigger()); expect(await screen.findByText(/Could not load models/)).toBeInTheDocument();
    await userEvent.type(input(), "Use default{Enter}");
    await screen.findByRole("button", { name: "Stop Codex" });
    expect(api.send).toHaveBeenCalledWith(expect.objectContaining({ settings: { model: null, effort: null } }));
  });
  it("never substitutes an unsupported persisted model and allows returning to defaults", async () => {
    const saved = { ...conversation(), settings: { model: "retired-model", effort: "high" } };
    const api = { ...apiFor(withConversation(saved)), models: vi.fn().mockResolvedValue(modelCatalog()) };
    render(<DirectConversation {...propsFor(api)} conversationId={saved.id} />); await ready();
    await openModels(); await screen.findByRole("radio", { name: "codex qualified model" });
    await userEvent.type(input(), "Follow-up");
    expect(modelTrigger()).toHaveTextContent("retired-model");
    expect(screen.getByRole("button", { name: "Send message" })).toBeDisabled();
    await chooseModel("Provider default");
    expect(screen.getByRole("button", { name: "Send message" })).toBeEnabled();
  });
  it("does not silently change the selected model after Save All admission", async () => {
    const { directChatOwner } = await import("./direct-chat-owner");
    const gate = deferred<boolean>(); const api = { ...apiFor(), models: vi.fn().mockResolvedValue(modelCatalog()) };
    render(<DirectConversation {...propsFor(api)} beforeSend={() => gate.promise} />); await ready();
    await openModels(); await screen.findByRole("radio", { name: "codex qualified model" });
    await chooseModel("codex qualified model");
    await userEvent.type(input(), "Original selection{Enter}");
    expect(modelTrigger()).toBeDisabled();
    act(() => directChatOwner(api, { projectId: project.id, conversationId: null }).setSettings({ model: "codex-fast", effort: null }));
    await act(async () => gate.resolve(true));
    expect(api.send).not.toHaveBeenCalled(); expect(input()).toHaveValue("Original selection");
  });
  it("shows per-turn token details and unknown usage without a subscription estimate", async () => {
    render(<DirectConversation {...propsFor(apiFor(withConversation(conversation([turn({ usage: { inputTokens: 42, outputTokens: 7, cachedInputTokens: 12 }, effectiveModel: "reported-model" })]))))} conversationId="conversation-a" />);
    await screen.findByText("49 tokens"); await userEvent.click(screen.getByText("49 tokens"));
    expect(screen.getByLabelText("Turn token usage")).toHaveTextContent("Input42Cached input12Output7");
    expect(screen.getByText("reported-model")).toHaveAttribute("title", "Provider-reported model");
    expect(screen.queryByText(/remaining|balance|percent/i)).not.toBeInTheDocument();
  });
  it("dismisses conversation options with Escape and keeps the draft", async () => {
    render(<DirectConversation {...propsFor(apiFor())} />); await ready(); await userEvent.type(input(), "Keep this draft");
    await openOptions(); fireEvent.keyDown(screen.getByLabelText("Conversation options"), { key: "Escape" });
    expect(screen.getByLabelText("Conversation options").closest("details")).not.toHaveAttribute("open");
    expect(screen.getByLabelText("Conversation options")).toHaveFocus(); expect(input()).toHaveValue("Keep this draft");
  });
});

it("forces model discovery only for the explicit refresh and never forwards that refresh to another provider", async () => {
  const api = { ...apiFor(), models: vi.fn().mockImplementation(async ({ provider }) => modelCatalog(provider)) };
  api.status.mockImplementation(async request => status({ provider: request.provider }));
  render(<DirectConversation {...propsFor(api)} />); await ready(); await openModels(); await screen.findByRole("radio", { name: "codex qualified model" });
  expect(api.models).toHaveBeenLastCalledWith({ provider: "codex" });
  await openModels(); await userEvent.click(screen.getByRole("button", { name: "Refresh models" }));
  await waitFor(() => expect(api.models).toHaveBeenLastCalledWith({ provider: "codex", refresh: true }));
  await chooseProvider("claude");
  await openModels(); await screen.findByRole("radio", { name: "claude qualified model" });
  expect(api.models).toHaveBeenLastCalledWith({ provider: "claude" });
});

it("restores a non-bottom reading position when the retained chat becomes visible again", async () => {
  const props = { ...propsFor(apiFor(withConversation(conversation()))), conversationId: "conversation-a" };
  const view = render(<DirectConversation {...props} />); await ready();
  const transcript = screen.getByLabelText("Conversation history");
  Object.defineProperties(transcript, { scrollHeight: { configurable: true, value: 2000 }, clientHeight: { configurable: true, value: 400 } });
  transcript.scrollTop = 300; fireEvent.scroll(transcript);
  view.rerender(<DirectConversation {...props} active={false} />);
  transcript.scrollTop = 0;
  view.rerender(<DirectConversation {...props} active />);
  expect(transcript.scrollTop).toBe(300);
});

describe("Claude authentication in the composer", () => {
  const idle: ClaudeLoginStatus = { id: null, phase: "idle", message: "Ready", canOpenBrowser: false };
  const complete: ClaudeLoginStatus = { id: "login-1", phase: "completed", message: "Signed in", canOpenBrowser: false };
  const loginApi = () => ({ status: vi.fn().mockResolvedValue(idle), start: vi.fn().mockResolvedValue(complete), cancel: vi.fn().mockResolvedValue(idle), openBrowser: vi.fn().mockResolvedValue(undefined) });

  it("offers official sign-in, then refreshes the same owner and models while preserving its draft", async () => {
    let signedIn = false;
    const api = { ...apiFor(), claudeLogin: loginApi(), models: vi.fn().mockResolvedValue(modelCatalog("claude")) };
    api.status.mockImplementation(async () => status({ provider: "claude", signedIn, error: signedIn ? null : "Claude Code is signed out." }));
    api.claudeLogin.start.mockImplementation(async () => { signedIn = true; return complete; });
    render(<DirectConversation {...propsFor(api)} />);
    const signIn = await screen.findByRole("button", { name: "Sign in with Claude" });
    expect(screen.queryByRole("button", { name: "Refresh" })).not.toBeInTheDocument();
    await userEvent.type(screen.getByRole("textbox", { name: "Message Claude Code" }), "Keep my Claude draft");
    await userEvent.click(signIn);
    await ready();
    expect(screen.getByRole("textbox", { name: "Message Claude Code" })).toHaveValue("Keep my Claude draft");
    expect(api.status).toHaveBeenLastCalledWith({ projectId: project.id, conversationId: null, provider: "claude" });
    await waitFor(() => expect(api.models).toHaveBeenLastCalledWith({ provider: "claude", refresh: true }));
    expect(api.send).not.toHaveBeenCalled(); expect(api.claudeLogin.start).toHaveBeenCalledOnce();
  });

  it.each([
    { runtimeAvailable: false, signedIn: false, error: "Claude Code runtime is not installed." },
    { runtimeAvailable: true, signedIn: true, error: "The working copy is not available." },
  ])("keeps runtime and signed-in failures distinct from authentication: $error", async fields => {
    const api = { ...apiFor(status({ provider: "claude", ...fields })), claudeLogin: loginApi() };
    render(<DirectConversation {...propsFor(api)} />);
    expect(await screen.findByRole("alert")).toHaveTextContent(fields.error);
    expect(screen.getByRole("button", { name: "Refresh" })).toBeEnabled();
    expect(screen.queryByRole("button", { name: "Sign in with Claude" })).not.toBeInTheDocument();
    if (fields.runtimeAvailable) expect(api.claudeLogin.status).toHaveBeenCalledWith(undefined);
    else expect(api.claudeLogin.status).not.toHaveBeenCalled();
    expect(api.claudeLogin.start).not.toHaveBeenCalled();
  });

  it("blocks Send and Enter during signed-in renewal while cancellation stays available", async () => {
    const api = { ...apiFor(status({ provider: "claude" })), claudeLogin: loginApi() };
    const waiting: ClaudeLoginStatus = { id: "renewal-1", phase: "waiting", message: "Waiting for sign-in", canOpenBrowser: true };
    api.claudeLogin.start.mockResolvedValue(waiting);
    api.claudeLogin.status.mockResolvedValue(idle);
    const cancelled = deferred<ClaudeLoginStatus>(); api.claudeLogin.cancel.mockReturnValue(cancelled.promise);
    render(<DirectConversation {...propsFor(api)} />); await ready();
    const composer = await screen.findByRole("textbox", { name: "Message Claude Code" });
    await userEvent.type(composer, "Keep my task");
    await waitFor(() => expect(screen.getByRole("button", { name: "Send message" })).toBeEnabled());
    await openOptions(); await userEvent.click(screen.getByText("Connection", { selector: "summary" }));
    await userEvent.click(screen.getByRole("button", { name: "Sign in again" }));
    await userEvent.click(await screen.findByRole("button", { name: "Sign in with Claude" }));
    expect(api.claudeLogin.start).toHaveBeenCalledWith({ commandId: expect.any(String), reauthenticate: true });
    expect(screen.getByRole("button", { name: "Send message" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Hide sign-in" })).toBeDisabled();
    await userEvent.type(composer, "{Enter}"); expect(api.send).not.toHaveBeenCalled();
    const cancel = await screen.findByRole("button", { name: "Cancel sign-in" }); expect(cancel).toBeEnabled();
    await userEvent.click(cancel); expect(api.claudeLogin.cancel).toHaveBeenCalledWith({ id: "renewal-1" });
    await act(async () => cancelled.resolve({ ...waiting, phase: "cancelled", canOpenBrowser: false }));
    await waitFor(() => expect(screen.getByRole("button", { name: "Send message" })).toBeEnabled());
    expect(composer).toHaveValue("Keep my task"); expect(api.send).not.toHaveBeenCalled();
  });

  it.each([false, true])("rejects a pending file-check Send after another view starts renewal (settled=%s)", async settled => {
    const { claudeLoginState } = await import("./claude-login-state");
    const api = { ...apiFor(status({ provider: "claude" })), claudeLogin: loginApi() };
    const files = deferred<boolean>();
    render(<DirectConversation {...propsFor(api)} beforeSend={() => files.promise} />); await ready();
    const composer = await screen.findByRole("textbox", { name: "Message Claude Code" });
    await userEvent.type(composer, "Task queued before renewal");
    await waitFor(() => expect(screen.getByRole("button", { name: "Send message" })).toBeEnabled());
    await userEvent.click(screen.getByRole("button", { name: "Send message" }));
    const state = claudeLoginState(api.claudeLogin);
    const observed: ClaudeLoginStatus = { id: "other-view-login", phase: settled ? "completed" : "waiting", message: "Other view sign-in", canOpenBrowser: false };
    api.claudeLogin.start.mockResolvedValue(observed);
    api.claudeLogin.status.mockResolvedValue(observed);
    // A second mounted view uses this same API-scoped owner; its authentication
    // action can outlive and fully settle while the first view's save is pending.
    await act(async () => { await state.start(true); });
    if (settled) await waitFor(() => expect(state.snapshot().blocked).toBe(false));
    await act(async () => files.resolve(true));
    expect(api.send).not.toHaveBeenCalled(); expect(composer).toHaveValue("Task queued before renewal");
  });

  it("does not refresh a newly selected owner when an old sign-in reply arrives", async () => {
    const response = deferred<ClaudeLoginStatus>();
    const api = { ...apiFor(), claudeLogin: loginApi() };
    api.status.mockImplementation(async request => status({ provider: request.projectId === project.id ? "claude" : "codex", signedIn: request.projectId !== project.id }));
    api.claudeLogin.start.mockReturnValue(response.promise);
    const props = propsFor(api); const view = render(<DirectConversation {...props} />);
    await userEvent.type(await screen.findByRole("textbox", { name: "Message Claude Code" }), "Original draft");
    await userEvent.click(await screen.findByRole("button", { name: "Sign in with Claude" }));
    view.rerender(<DirectConversation {...props} project={{ id: "project-b", name: "Other" }} />); await ready();
    await userEvent.type(input(), "Other draft");
    const calls = api.status.mock.calls.length;
    await act(async () => response.resolve(complete));
    expect(api.status).toHaveBeenCalledTimes(calls);
    expect(input()).toHaveValue("Other draft");
    expect(api.send).not.toHaveBeenCalled();
  });
});


describe("Codex authentication in the composer", () => {
  const idle: CodexLoginStatus = { id: null, flow: null, phase: "idle", message: "Ready", canOpenBrowser: false, deviceCode: null };
  const loginApi = () => ({ status: vi.fn().mockResolvedValue(idle), start: vi.fn(), cancel: vi.fn(), openBrowser: vi.fn() });

  it("refreshes connection and models after explicit login without changing the draft or selected controls", async () => {
    let signedIn = false;
    const api = { ...apiFor(), codexLogin: loginApi(), models: vi.fn().mockResolvedValue(modelCatalog("codex")) };
    api.status.mockImplementation(async () => status({ provider: "codex", signedIn, error: signedIn ? null : "Codex is signed out." }));
    api.codexLogin.start.mockImplementation(async request => {
      signedIn = true;
      return { id: request.commandId, flow: request.flow, phase: "completed", message: "Signed in", canOpenBrowser: false, deviceCode: null };
    });
    const { directChatOwner } = await import("./direct-chat-owner");
    const owner = directChatOwner(api, { projectId: project.id, conversationId: null });
    const selected = { model: "codex-fast", effort: null };
    owner.setSettings(selected); owner.setParallelEnabled(true);
    const props = { ...propsFor(api), preferredWorkingCopyId: "copy-a" };
    render(<DirectConversation {...props} />);
    const start = await screen.findByRole("button", { name: "Start Codex sign-in" });
    expect(api.codexLogin.start).not.toHaveBeenCalled();
    fireEvent.change(input(), { target: { value: "  keep exact draft\nsecond line  " } });
    await userEvent.click(screen.getByRole("radio", { name: "Browser" }));
    await userEvent.click(start); await ready();
    expect(input()).toHaveValue("  keep exact draft\nsecond line  ");
    expect(owner.snapshot().settings).toEqual(selected);
    expect(owner.snapshot().parallelEnabled).toBe(true);
    await waitFor(() => expect(api.models).toHaveBeenLastCalledWith({ provider: "codex", refresh: true }));
    expect(api.send).not.toHaveBeenCalled(); expect(api.stop).not.toHaveBeenCalled();
    expect(api.codexLogin.start).toHaveBeenCalledOnce();
  });

  it("ignores an old login reply after preferred-copy A to B to A navigation", async () => {
    const response = deferred<CodexLoginStatus>();
    const api = { ...apiFor(status({ signedIn: false })), codexLogin: loginApi() };
    api.codexLogin.start.mockReturnValue(response.promise);
    const props = propsFor(api); const view = render(<DirectConversation {...props} preferredWorkingCopyId="copy-a" />);
    await screen.findByRole("button", { name: "Start Codex sign-in" });
    await userEvent.click(screen.getByRole("radio", { name: "Browser" }));
    await userEvent.click(screen.getByRole("button", { name: "Start Codex sign-in" }));
    const request = api.codexLogin.start.mock.calls[0][0];
    view.rerender(<DirectConversation {...props} preferredWorkingCopyId="copy-b" />);
    await waitFor(() => expect(api.codexLogin.status).toHaveBeenCalledTimes(2));
    view.rerender(<DirectConversation {...props} preferredWorkingCopyId="copy-a" />);
    await waitFor(() => expect(api.codexLogin.status).toHaveBeenCalledTimes(3));
    const calls = api.status.mock.calls.length;
    await act(async () => response.resolve({ ...request, id: request.commandId, phase: "completed", message: "Signed in", canOpenBrowser: false, deviceCode: null }));
    expect(api.status).toHaveBeenCalledTimes(calls); expect(api.send).not.toHaveBeenCalled();
  });

  it("retains setup errors while exposing signed-out controls", async () => {
    const api = { ...apiFor(status({ signedIn: false, error: "Codex runtime version is unsupported." })), codexLogin: loginApi() };
    render(<DirectConversation {...propsFor(api)} />);
    await screen.findByRole("button", { name: "Start Codex sign-in" });
    expect(screen.getByRole("alert")).toHaveTextContent("Codex runtime version is unsupported.");
    expect(api.codexLogin.start).not.toHaveBeenCalled(); expect(api.send).not.toHaveBeenCalled();
  });

  it("does not refresh another owner or replace its draft after a late start reply", async () => {
    const response = deferred<CodexLoginStatus>();
    const api = { ...apiFor(), codexLogin: loginApi() };
    api.status.mockImplementation(async request => status({ signedIn: request.projectId !== project.id }));
    api.codexLogin.start.mockReturnValue(response.promise);
    const props = propsFor(api); const view = render(<DirectConversation {...props} />);
    await screen.findByRole("button", { name: "Start Codex sign-in" });
    await userEvent.click(screen.getByRole("radio", { name: "Browser" }));
    await userEvent.click(screen.getByRole("button", { name: "Start Codex sign-in" }));
    const request = api.codexLogin.start.mock.calls[0][0];
    view.rerender(<DirectConversation {...props} project={{ id: "project-b", name: "Other" }} />); await ready();
    fireEvent.change(input(), { target: { value: "Other draft" } });
    const calls = api.status.mock.calls.length;
    await act(async () => response.resolve({ ...request, id: request.commandId, phase: "completed", message: "Signed in", canOpenBrowser: false, deviceCode: null }));
    expect(api.status).toHaveBeenCalledTimes(calls);
    expect(input()).toHaveValue("Other draft"); expect(api.send).not.toHaveBeenCalled();
  });
});

describe("explicit account reconnection", () => {
  const loginApi = () => ({ status: vi.fn().mockResolvedValue({ id: null, phase: "idle", message: "Ready", canOpenBrowser: false }), start: vi.fn(), cancel: vi.fn(), openBrowser: vi.fn() });
  const openConnection = async () => { await openOptions(); await userEvent.click(screen.getByText("Connection", { selector: "summary" })); };

  it("does not advertise Codex account replacement through its already-connected onboarding check", async () => {
    const api = { ...apiFor(), codexLogin: { ...loginApi(), status: vi.fn().mockResolvedValue({ id: null, flow: null, phase: "idle", message: "Ready", canOpenBrowser: false, deviceCode: null }) } };
    render(<DirectConversation {...propsFor(api)} />); await ready(); await openConnection();
    expect(screen.queryByRole("button", { name: "Sign in again" })).not.toBeInTheDocument();
    expect(api.codexLogin.start).not.toHaveBeenCalled();
  });

  it("offers manual Claude re-auth when status still says signed in, without interpreting or hiding its error", async () => {
    const api = { ...apiFor(status({ provider: "claude", signedIn: true, error: "The last authentication attempt failed." })), claudeLogin: loginApi() };
    render(<DirectConversation {...propsFor(api)} />);
    await screen.findByRole("alert"); await openConnection();
    await userEvent.click(screen.getByRole("button", { name: "Sign in again" }));
    await screen.findByRole("button", { name: "Sign in with Claude" });
    expect(screen.getByRole("alert")).toHaveTextContent("The last authentication attempt failed.");
    expect(api.claudeLogin.start).not.toHaveBeenCalled(); expect(api.send).not.toHaveBeenCalled();
    api.claudeLogin.start.mockResolvedValue({ id: "reauth-1", phase: "waiting", message: "Continue in browser", canOpenBrowser: true });
    await userEvent.click(screen.getByRole("button", { name: "Sign in with Claude" }));
    expect(api.claudeLogin.start).toHaveBeenCalledExactlyOnceWith({ commandId: expect.any(String), reauthenticate: true });
    expect(api.send).not.toHaveBeenCalled();
  });

  it("keeps sign-in initiation disabled during an active turn while Stop remains available", async () => {
    const chat = { ...conversation([turn({ phase: "running" })]), provider: "claude" as const };
    const api = { ...apiFor(withConversation(chat)), claudeLogin: loginApi() };
    render(<DirectConversation {...propsFor(api)} conversationId={chat.id} />);
    await screen.findByRole("button", { name: "Stop Claude Code" }); await openConnection();
    expect(screen.getByRole("button", { name: "Sign in again" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Stop Claude Code" })).toBeEnabled();
    expect(api.claudeLogin.start).not.toHaveBeenCalled(); expect(api.send).not.toHaveBeenCalled();
  });
});

describe("current operation outside a history window", () => {
  it.each([false,true])("only offers retained native Stop for disconnected stopping phase (control=%s)", async retained => {
    const projectId="10000000-0000-4000-8000-000000000001",conversationId="20000000-0000-4000-8000-000000000002";
    const current=turn({id:"30000000-0000-4000-8000-000000000003",commandId:"40000000-0000-4000-8000-000000000004",phase:"stopping",events:[]});
    const value=status({runtimeAvailable:false,signedIn:false,provider:"codex",conversation:{...conversation([]),id:conversationId,projectId,provider:"codex"},
      viewState:{version:2,projectId,conversationId,provider:"codex",active:{state:"held",request:{state:"available",commandId:current.commandId,turnId:current.id,turn:current}},
        ...(retained ? {originalControl:{commandId:current.commandId,turnId:current.id,stopRequested:false,canRequestStop:true,canReply:false}} : {}),
        latest:{state:"available",turn:current},requested:null,history:{state:"available",throughOrdinal:0,nextCursor:null}}});
    const api=apiFor(value);
    api.stop.mockImplementation(async () => value.viewState?.version === 2 && value.viewState.originalControl
      ? {...value,viewState:{...value.viewState,originalControl:{...value.viewState.originalControl,stopRequested:true}}} : value);
    render(<DirectConversation {...propsFor(api)} project={{...project,id:projectId}} conversationId={conversationId} />);
    await screen.findByRole("region",{name:"Current response"});
    if(retained) {
      const stop=screen.getByRole("button",{name:"Stop Codex"});expect(stop).toBeEnabled();await userEvent.click(stop);
      await screen.findByText("Stop requested. The original operation remains held until native settlement is confirmed.");
      expect(stop).toBeDisabled();expect(api.stop).toHaveBeenCalledExactlyOnceWith({projectId,conversationId,turnId:current.id});
    } else {
      expect(screen.queryByRole("button",{name:/Stop/})).not.toBeInTheDocument();expect(screen.getByRole("button",{name:"Send message"})).toBeDisabled();
      expect(api.stop).not.toHaveBeenCalled();
    }
    expect(api.send).not.toHaveBeenCalled();expect(api.prepare).not.toHaveBeenCalled();
  });

  it.each(["terminal", "missing-history", "running"])("makes request controls match original operation eligibility for %s", async kind => {
    const projectId = "10000000-0000-4000-8000-000000000001", conversationId = "20000000-0000-4000-8000-000000000002";
    const current = turn({id:"30000000-0000-4000-8000-000000000003",commandId:"40000000-0000-4000-8000-000000000004",
      phase:kind === "terminal" ? "completed" : "running", requests:[{id:"permission",kind:"command",text:"Run check?",questions:[],state:"awaiting",response:null,commandId:null}]});
    const value = status({provider:"codex",conversation:kind === "missing-history" ? null
      : {...conversation([]),id:conversationId,projectId,provider:"codex"},
      viewState:{version:2,projectId,conversationId,provider:kind === "missing-history" ? null : "codex",
        active:{state:"held",request:{state:"available",turn:current,commandId:current.commandId,turnId:current.id}},
        latest:{state:"available",turn:current},requested:null,history:kind === "missing-history"
          ? {state:"recoveryRequired",reason:"unavailable"} : {state:"available",throughOrdinal:0,nextCursor:null}}});
    const api = {...apiFor(value), reply:vi.fn<NonNullable<DirectChatApi["reply"]>>().mockResolvedValue(value)};
    render(<DirectConversation {...propsFor(api)} project={{...project,id:projectId}} conversationId={conversationId} />);
    const approval = await screen.findByRole("button",{name:"Allow once"});
    expect(approval).toBeDisabled(); expect(screen.getByRole("button",{name:"Decline"})).toBeDisabled();
    await userEvent.click(approval); expect(api.reply).not.toHaveBeenCalled();
  });

  it("shows a latest settled response outside the page without inferring active ownership", async () => {
    const latest = turn({prompt:"Latest task outside this page"}), value = withConversation({...conversation([]),provider:"codex"});
    value.provider = "codex";
    value.viewState = {version:1,projectId:project.id,conversationId:"conversation-a",provider:"codex",activeTurn:null,latestTurn:latest,requestedTurn:null};
    const api = apiFor(value);
    render(<DirectConversation {...propsFor(api)} conversationId="conversation-a" />);
    await screen.findByRole("region",{name:"Latest response"});
    expect(screen.getByText("Latest task outside this page")).toBeInTheDocument();
    expect(screen.queryByRole("button",{name:/Stop/})).not.toBeInTheDocument();
    await userEvent.type(input(),"Follow-up"); expect(screen.getByRole("button",{name:"Send message"})).toBeEnabled();
  });

  it.each(["held", "recoveryRequired"] as const)("keeps %s ownership blocked when the history body cannot be read", async state => {
    const projectId = "10000000-0000-4000-8000-000000000001", conversationId = "20000000-0000-4000-8000-000000000002";
    const turnId = "30000000-0000-4000-8000-000000000003", commandId = "40000000-0000-4000-8000-000000000004";
    // Native original-control attachment preserves provider independently of history.
    const value = status({provider:"codex",viewState:{version:2,projectId,conversationId,provider:state === "held" ? "codex" : null,
      active: state === "held" ? {state,request:{state:"recoveryRequired",commandId,turnId,reason:"unavailable"}}
        : {state,reason:"unavailable"},
      ...(state === "held" ? {originalControl:{commandId,turnId,stopRequested:false,canRequestStop:true,canReply:false}} : {}),
      requested:null, latest:{state:"recoveryRequired",reason:"unavailable"}, history:{state:"recoveryRequired",reason:"unavailable"}}});
    const api = apiFor(value); api.stop.mockImplementation(async () => value.viewState?.version === 2 && value.viewState.originalControl
      ? {...value,viewState:{...value.viewState,originalControl:{...value.viewState.originalControl,stopRequested:true}}} : value);
    render(<DirectConversation {...propsFor(api)} project={{...project,id:projectId}} conversationId={conversationId} />);
    await screen.findByText("The original operation requires recovery. New messages remain blocked while its status is checked.");
    expect(screen.queryByRole("heading", {name:/What should we work on/})).not.toBeInTheDocument();
    expect(screen.queryByText(/is working in your project/)).not.toBeInTheDocument();
    await userEvent.type(input(), "Do not send{Enter}");
    expect(api.prepare).not.toHaveBeenCalled(); expect(api.send).not.toHaveBeenCalled();
    expect(modelTrigger()).toBeDisabled();
    if(state === "held") {
      await userEvent.click(screen.getByRole("button", {name:"Stop original operation"}));
      expect(api.stop).toHaveBeenCalledExactlyOnceWith({projectId,conversationId,turnId});
    } else {
      expect(screen.queryByRole("button", {name:/Stop/})).not.toBeInTheDocument();
      expect(screen.getByRole("button", {name:"Send message"})).toBeDisabled();
      expect(api.stop).not.toHaveBeenCalled();
    }
  });

  it("renders the current response and Stop while the transcript is empty", async () => {
    const active = turn({ phase: "running", events: [], prompt: "Current task outside this page" });
    const value = withConversation({ ...conversation([]), provider: "codex" });
    value.provider = "codex";
    value.viewState = { version: 1, projectId: project.id, conversationId: "conversation-a", provider: "codex", activeTurn: active, latestTurn: active, requestedTurn: null };
    const api = apiFor(value);
    render(<DirectConversation {...propsFor(api)} conversationId="conversation-a" />);
    await screen.findByRole("region", { name: "Current response" });
    expect(screen.getByText("Current task outside this page")).toBeInTheDocument();
    expect(screen.queryByRole("heading", { name: /What should we work on/ })).not.toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Stop Codex" }));
    expect(api.stop).toHaveBeenCalledExactlyOnceWith({ projectId: project.id, conversationId: "conversation-a", turnId: active.id });
    expect(api.send).not.toHaveBeenCalled();
  });
});

describe("paged archived transcript", () => {
  it("keeps the original Stop target while browsing older closed messages", async () => {
    const projectId = "10000000-0000-4000-8000-000000000001", conversationId = "20000000-0000-4000-8000-000000000002";
    const current = turn({id:"30000000-0000-4000-8000-000000000003",commandId:"40000000-0000-4000-8000-000000000004",prompt:"Original live request",phase:"running",events:[]});
    const old = turn({id:"50000000-0000-4000-8000-000000000005",commandId:"60000000-0000-4000-8000-000000000006",prompt:"Older closed request",events:[],
      requests:[{id:"old-permission",kind:"command",text:"Old recorded approval",questions:[],state:"awaiting",response:null,commandId:null}]});
    const identity = {epoch:"70000000-0000-4000-8000-000000000007",lifecycleRevision:0,redactionGeneration:1};
    const value = status({provider:"codex",conversation:{...conversation([]),id:conversationId,projectId,provider:"codex"},
      viewState:{version:2,projectId,conversationId,provider:"codex",active:{state:"held",request:{state:"available",commandId:current.commandId,turnId:current.id,turn:current}},
        originalControl:{commandId:current.commandId,turnId:current.id,stopRequested:false,canRequestStop:true,canReply:false},
        latest:{state:"available",turn:current},requested:null,history:{state:"available",throughOrdinal:100,nextCursor:"older-cursor",identity,pageSize:32}}});
    const api = {...apiFor(value),historyPage:vi.fn<NonNullable<DirectChatApi["historyPage"]>>().mockResolvedValue({projectId,conversationId,provider:"codex",identity,throughOrdinal:100,nextCursor:null,turns:[old]})};
    api.stop.mockImplementation(async () => value.viewState?.version === 2 && value.viewState.originalControl
      ? {...value,viewState:{...value.viewState,originalControl:{...value.viewState.originalControl,stopRequested:true}}} : value);
    render(<DirectConversation {...propsFor(api)} project={{...project,id:projectId}} conversationId={conversationId} />);
    await userEvent.click(await screen.findByRole("button",{name:"Older messages"}));
    await screen.findByText("Older closed request");
    expect(screen.getByText("Original live request")).toBeInTheDocument();
    expect(screen.getByRole("button",{name:"Allow once"})).toBeDisabled();
    await userEvent.click(screen.getByRole("button",{name:"Stop Codex"}));
    expect(api.stop).toHaveBeenCalledExactlyOnceWith({projectId,conversationId,turnId:current.id});
    expect(api.send).not.toHaveBeenCalled();
    await userEvent.click(screen.getByRole("button",{name:"Back to latest"}));
    expect(screen.queryByText("Older closed request")).not.toBeInTheDocument();
    expect(screen.getByText("Original live request")).toBeInTheDocument();
  });
});
