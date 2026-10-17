import { webcrypto } from "node:crypto";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { DirectChatApi, DirectChatStatus, DirectChatSubmission } from "./direct-chat-api";
import { directChatOwner } from "./direct-chat-owner";
import { preparationCodec, preparationDigest, RetainedDirectPreparation, type DirectPreparationApi, type DirectPreparationRequest, type DirectPreparationView } from "./direct-chat-preparation";
const sessionId = "11111111-1111-4111-8111-111111111111";
const scope = { projectId: "22222222-2222-4222-8222-222222222222", conversationId: null };
const conversationId = "33333333-3333-4333-8333-333333333333";
const ready = (): DirectChatStatus => ({ runtimeAvailable: true, signedIn: true, runtimeVersion: "test", provider: "codex", error: null, conversations: [], conversation: null });
function accepted(input: DirectChatSubmission): DirectChatStatus {
  return { ...ready(), conversation: { id: conversationId, projectId: scope.projectId, title: "Original", updatedAt: 1, provider: "codex", turns: [{ id: "turn", commandId: input.commandId, prompt: input.prompt, phase: "completed", events: [], usage: null, error: null }] } };
}
async function publication(request: DirectPreparationRequest): Promise<DirectPreparationView> {
  return { ...structuredClone(request), requestDigest: await preparationDigest(request), returned: true, joined: true, stopped: false, recoveryRequired: false, error: null, publication: crypto.randomUUID(), consumed: false,
    result: { intentId: crypto.randomUUID(), input: { ...structuredClone(request.request), commandId: crypto.randomUUID() } } };
}
function fixture() {
  let view: DirectPreparationView | null = null;
  let receipt = ready();
  const preparation = {
    session: vi.fn<DirectPreparationApi["session"]>().mockResolvedValue({ sessionId }),
    submit: vi.fn<DirectPreparationApi["submit"]>().mockImplementation(async request => structuredClone(view = await publication(request))),
    status: vi.fn<DirectPreparationApi["status"]>().mockImplementation(async () => { if (!view) throw Error("Missing original"); return structuredClone(view); }),
    list: vi.fn<DirectPreparationApi["list"]>().mockImplementation(async () => view ? [structuredClone(view)] : []),
    stop: vi.fn<DirectPreparationApi["stop"]>().mockImplementation(async () => { if (!view) throw Error("Missing original"); view.stopped = true; return structuredClone(view); }),
    acknowledge: vi.fn<DirectPreparationApi["acknowledge"]>().mockResolvedValue(undefined),
  };
  const api = { preparation,
    prepare: vi.fn<DirectChatApi["prepare"]>().mockRejectedValue(Error("Legacy path forbidden")),
    send: vi.fn<DirectChatApi["send"]>().mockImplementation(async input => { view!.consumed = true; receipt = accepted(input); return receipt; }),
    status: vi.fn<DirectChatApi["status"]>().mockImplementation(async () => receipt),
    stop: vi.fn<DirectChatApi["stop"]>().mockResolvedValue(ready()),
  };
  const owner = directChatOwner(api, scope); owner.adopt(ready()); owner.setDraft("Original task");
  return { api, owner, preparation, get view() { return view; }, set view(value) { view = value; }, set receipt(value: DirectChatStatus) { receipt = value; } };
}
beforeEach(() => { vi.stubGlobal("crypto", webcrypto); localStorage.clear(); });
afterEach(() => vi.unstubAllGlobals());

it("sends one joined native result and ACKs only after exact Send incorporation", async () => {
  const f = fixture();
  f.preparation.acknowledge.mockImplementation(async () => { expect(f.owner.snapshot().pending).toBeNull(); expect(f.owner.snapshot().value?.conversation?.id).toBe(conversationId); });
  await f.owner.send();
  expect(f.api.prepare).not.toHaveBeenCalled(); expect(f.preparation.submit).toHaveBeenCalledOnce(); expect(f.api.send).toHaveBeenCalledOnce();
  expect(f.preparation.acknowledge).toHaveBeenCalledExactlyOnceWith({ sessionId, requestId: f.view!.requestId, publication: f.view!.publication });
  expect(f.owner.snapshot()).toMatchObject({ pending: null, preparation: null, uncertain: false, draft: "" });
  expect(localStorage.getItem(`codeswitchos.chat-preparation.v1:${JSON.stringify([scope.projectId, null])}`)).toBeNull();
});
it("recovers a lost preparation reply without resubmission and requires explicit Continue", async () => {
  const f = fixture();
  f.preparation.submit.mockImplementationOnce(async request => { f.view = await publication(request); throw Error("lost reply"); });
  await f.owner.send(); const original = f.preparation.submit.mock.calls[0][0];
  await f.owner.send(); await f.owner.refresh();
  expect(f.owner.snapshot()).toMatchObject({ preparation: { ready: true }, uncertain: true, pending: null });
  expect(f.preparation.submit).toHaveBeenCalledOnce(); expect(f.api.send).not.toHaveBeenCalled();
  expect(f.preparation.status).toHaveBeenLastCalledWith({ sessionId, requestId: original.requestId });
  f.owner.setDraft("New unsent draft"); await f.owner.continuePreparation();
  expect(f.api.send).toHaveBeenCalledOnce(); expect(f.api.send.mock.calls[0][0].prompt).toBe("Original task");
  expect(f.owner.snapshot().draft).toBe("New unsent draft");
});
it("does not send a returned result until its original worker has joined", async () => {
  const f = fixture();
  f.preparation.submit.mockImplementationOnce(async request => {
    const complete = await publication(request); f.view = complete;
    return { ...complete, returned: true, joined: false, result: null, publication: null };
  });
  const sending = f.owner.send();
  await vi.waitFor(() => expect(f.preparation.submit).toHaveBeenCalledOnce());
  expect(f.api.send).not.toHaveBeenCalled(); expect(f.preparation.acknowledge).not.toHaveBeenCalled();
  await sending; expect(f.api.send).toHaveBeenCalledOnce(); expect(f.preparation.status).toHaveBeenCalled();
});
it("Stop remains available while Send IPC is unresolved before a turn appears", async () => {
  const f = fixture(); let resolve!: (v: DirectChatStatus) => void;
  f.api.send.mockImplementationOnce(() => new Promise(done => { resolve = done; }));
  const sending = f.owner.send(); await vi.waitFor(() => expect(f.api.send).toHaveBeenCalledOnce());
  await f.owner.stop(); expect(f.preparation.stop).toHaveBeenCalledExactlyOnceWith({ sessionId, requestId: f.view!.requestId });
  expect(f.api.stop).not.toHaveBeenCalled(); expect(f.preparation.acknowledge).not.toHaveBeenCalled();
  const input = f.api.send.mock.calls[0][0]; f.view!.consumed = true; resolve(accepted(input)); await sending;
  expect(f.api.send).toHaveBeenCalledOnce();
});
it("joined stopped preparation releases metadata without sending or clearing the draft", async () => {
  const f = fixture();
  f.preparation.submit.mockImplementationOnce(async request => { f.view = { ...await publication(request), returned: false, joined: false, publication: null, result: null }; return structuredClone(f.view); });
  f.preparation.stop.mockImplementationOnce(async () => {
    f.view = { ...f.view!, returned: true, joined: true, stopped: true, error: "Preparation stopped", publication: crypto.randomUUID() }; return structuredClone(f.view);
  });
  const sending = f.owner.send();
  await vi.waitFor(() => expect(f.preparation.submit).toHaveBeenCalledOnce());
  await f.owner.stopPreparation(); await sending;
  expect(f.api.send).not.toHaveBeenCalled(); expect(f.preparation.acknowledge).toHaveBeenCalledOnce();
  expect(f.owner.snapshot()).toMatchObject({ preparation: null, uncertain: false, draft: "Original task" });
});
it.each(["scope", "input", "digest", "unjoined"])("refuses a mismatched %s without Send or ACK", async mode => {
  const f = fixture();
  f.preparation.submit.mockImplementationOnce(async request => {
    const view = await publication(request); f.view = view;
    if (mode === "scope") view.request.projectId = crypto.randomUUID();
    if (mode === "input") view.result!.input.prompt = "Changed task";
    if (mode === "digest") view.requestDigest = "0".repeat(64);
    if (mode === "unjoined") view.joined = false;
    return structuredClone(view);
  });
  await f.owner.send(); expect(f.api.send).not.toHaveBeenCalled(); expect(f.preparation.acknowledge).not.toHaveBeenCalled();
  expect(f.owner.snapshot().uncertain).toBe(true); await f.owner.send(); expect(f.preparation.submit).toHaveBeenCalledOnce();
});
it("recovers consumed Send through status and never sends the preparation again", async () => {
  const f = fixture();
  f.api.send.mockImplementationOnce(async input => { f.view!.consumed = true; f.receipt = accepted(input); throw Error("lost send reply"); });
  await f.owner.send(); await f.owner.refresh(); await f.owner.continuePreparation();
  expect(f.api.send).toHaveBeenCalledOnce(); expect(f.preparation.submit).toHaveBeenCalledOnce();
  expect(f.preparation.acknowledge).toHaveBeenCalledOnce(); expect(f.owner.snapshot().pending).toBeNull();
});
it("a stale app-session original never falls back to a new preparation", async () => {
  const f = fixture();
  localStorage.setItem(`codeswitchos.chat-preparation.v1:${JSON.stringify([scope.projectId, null])}`, JSON.stringify({ sessionId: crypto.randomUUID(), requestId: crypto.randomUUID() }));
  await f.owner.refresh(); await f.owner.send(); await f.owner.refresh();
  expect(f.preparation.session).not.toHaveBeenCalled(); expect(f.preparation.submit).not.toHaveBeenCalled(); expect(f.api.send).not.toHaveBeenCalled();
  expect(f.owner.snapshot().uncertain).toBe(true);
});
it("reload on an accepted new conversation recovers and ACKs its original preparation", async () => {
  const f = fixture(); f.preparation.acknowledge.mockRejectedValueOnce(Error("lost ACK"));
  await f.owner.send();
  const api = { ...f.api }; const reopened = directChatOwner(api, { ...scope, conversationId });
  await reopened.refresh();
  expect(f.api.send).toHaveBeenCalledOnce(); expect(f.preparation.submit).toHaveBeenCalledOnce();
  expect(f.preparation.acknowledge).toHaveBeenCalledTimes(2);
  expect(reopened.snapshot()).toMatchObject({ pending: null, preparation: null, uncertain: false });
});
it("same-identity helper retries only status and rejects changed publications", async () => {
  const f = fixture();
  const request = { sessionId, requestId: crypto.randomUUID(), request: { ...scope, prompt: "Original" } };
  const owner = new RetainedDirectPreparation(f.preparation, request);
  request.request.prompt = "Mutated caller";
  await owner.submit(); await owner.submit(); expect(f.preparation.submit).toHaveBeenCalledOnce();
  expect(f.view!.request.prompt).toBe("Original");
  f.view!.publication = crypto.randomUUID(); await expect(owner.status()).rejects.toThrow(/original message preparation/);
  expect(f.preparation.acknowledge).not.toHaveBeenCalled();
});

it("matches the native canonical codec for Unicode and nested typed fields", async () => {
  const original: DirectPreparationRequest = { sessionId,
    requestId: "22222222-2222-4222-8222-222222222222",
    request: { projectId: "33333333-3333-4333-8333-333333333333", conversationId: null, prompt: "hello\n世界", provider: "codex", parallelEnabled: false,
      recall: { maxBytes: 1024, items: [] }, settings: { model: "x", effort: null } } };
  expect(preparationCodec(original)).toBe(JSON.stringify([1, sessionId, original.requestId, original.request.projectId, null, "hello\n世界", "codex", false, null, null, { items: [], maxBytes: 1024 }, { effort: null, model: "x" }]));
  expect(await preparationDigest(original)).toBe("3caf4fd00d5f1aa01e8c05af931fb28410b650a98163cc73197a876a9cc801df");
});

it("discovers a consumed first Send after a lost reply without a conversation alias", async () => {
  const f = fixture();
  f.api.send.mockImplementationOnce(async input => { f.view!.consumed = true; f.receipt = accepted(input); throw Error("lost first Send reply"); });
  await f.owner.send();
  expect(localStorage.getItem(`codeswitchos.chat-preparation.v1:${JSON.stringify([scope.projectId, conversationId])}`)).toBeNull();
  const reopened = directChatOwner({ ...f.api }, { ...scope, conversationId });
  await reopened.refresh();
  expect(f.api.send).toHaveBeenCalledOnce(); expect(f.preparation.submit).toHaveBeenCalledOnce();
  expect(f.preparation.acknowledge).toHaveBeenCalledOnce();
  expect(reopened.snapshot()).toMatchObject({ pending: null, preparation: null, uncertain: false });
});

it("retries a lost metadata ACK after native status has already retired", async () => {
  const f = fixture();
  f.preparation.acknowledge.mockImplementationOnce(async () => { f.preparation.status.mockRejectedValue(Error("retired")); throw Error("lost ACK reply"); });
  await f.owner.send();
  const statusCalls = f.preparation.status.mock.calls.length;
  const reopened = directChatOwner({ ...f.api }, { ...scope, conversationId });
  await reopened.refresh();
  expect(f.preparation.status).toHaveBeenCalledTimes(statusCalls);
  expect(f.preparation.acknowledge).toHaveBeenCalledTimes(2);
  expect(f.api.send).toHaveBeenCalledOnce(); expect(f.preparation.submit).toHaveBeenCalledOnce();
  expect(reopened.snapshot().uncertain).toBe(false);
});
