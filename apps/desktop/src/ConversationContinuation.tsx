import { useEffect, useRef, useState } from "react";
import type { ChatProvider, ContinuationPreview, ContinuationRequest, DirectChatApi, DirectChatStatus } from "./direct-chat-api";

type Review = { value: ContinuationPreview; verifyId: string; createId: string; cancelId: string };
type Action = "preview" | "verify" | "create" | "cancel";

export function ConversationContinuation({ api, projectId, conversationId, provider, disabled, beforeHandoff, onCreated }: {
  api: DirectChatApi; projectId: string; conversationId: string; provider: ChatProvider; disabled: boolean;
  beforeHandoff?: () => Promise<boolean>; onCreated: (value: DirectChatStatus) => void;
}) {
  const [review, setReview] = useState<Review | null>(null);
  const [busy, setBusy] = useState<Action | null>(null);
  const [error, setError] = useState<string | null>(null);
  const dialog = useRef<HTMLDialogElement>(null), alive = useRef(true), epoch = useRef(0);
  const action = useRef<Action | null>(null);
  const submitted = useRef(new Set<string>());
  const target: ChatProvider = provider === "codex" ? "claude" : "codex";
  const label = target === "claude" ? "Claude Code" : "Codex";
  useEffect(() => { alive.current = true; return () => { alive.current = false; epoch.current++; }; }, []);
  useEffect(() => {
    if (review && !dialog.current?.open) {
      if (dialog.current?.showModal) dialog.current.showModal();
      else dialog.current?.setAttribute("open", "");
    }
  }, [review]);
  if (!api.previewContinuation || !api.createContinuation) return null;
  const current = (operation: number) => alive.current && epoch.current === operation;
  const request = (item: Review, commandId: string): ContinuationRequest => ({ projectId, conversationId, targetProvider: item.value.targetProvider, digest: item.value.digest, commandId });
  function validate(value: ContinuationPreview) {
    if (value.sourceConversationId !== conversationId || value.sourceProvider !== provider || value.targetProvider !== target) throw new Error("The checkpoint response did not match this conversation and provider.");
  }
  function failure(commandId: string, error: unknown) {
    const message = error instanceof Error ? error.message : String(error);
    // This native refusal follows receipt lookup, proving that this request
    // still needs fresh editor admission. Ambiguous replies remain recoverable.
    if (message === "Save all editor buffers before continuing with another provider.") submitted.current.delete(commandId);
    return message;
  }
  async function editorReady(operation: number) {
    if (!beforeHandoff) return true;
    // The app's Save All prompt must be reachable above this native modal.
    // Keep the checkpoint and request IDs while temporarily yielding its focus.
    const modal = dialog.current, wasOpen = modal?.open;
    if (modal && wasOpen) {
      if (modal.close) modal.close(); else modal.removeAttribute("open");
    }
    try { return await beforeHandoff(); }
    finally {
      if (modal && wasOpen && current(operation) && dialog.current === modal && !modal.open) {
        if (modal.showModal) modal.showModal(); else modal.setAttribute("open", "");
      }
    }
  }
  async function inspect() {
    if (action.current) return;
    const operation = ++epoch.current; action.current = "preview"; setBusy("preview"); setError(null);
    try {
      const scope = { projectId, conversationId, targetProvider: target };
      let value = await api.continuationReceipt?.(scope);
      if (!current(operation)) return;
      if (!value) {
        if (!await editorReady(operation)) return;
        if (!current(operation)) return;
        value = await api.previewContinuation!(scope);
      }
      validate(value);
      if (current(operation)) {
        const retainedId = value.verification?.commandId;
        // A retained command reads its original result; a new identity could
        // neither resume that attempt nor safely start another inference.
        if (retainedId) submitted.current.add(retainedId);
        if (value.activation) submitted.current.add(value.activation.commandId);
        setReview({ value, verifyId: retainedId || crypto.randomUUID(), createId: value.activation?.commandId || crypto.randomUUID(), cancelId: crypto.randomUUID() });
      }
    } catch (e) { if (current(operation)) setError(e instanceof Error ? e.message : String(e)); }
    finally { if (current(operation)) { action.current = null; setBusy(null); } }
  }
  async function verify() {
    if (!review || action.current || !api.verifyContinuation) return;
    const item = review, operation = ++epoch.current; action.current = "verify"; setBusy("verify"); setError(null);
    try {
      if (!submitted.current.has(item.verifyId) && !await editorReady(operation)) return;
      if (!current(operation)) return;
      submitted.current.add(item.verifyId);
      const value = await api.verifyContinuation(request(item, item.verifyId)); validate(value);
      if (value.digest !== item.value.digest) throw new Error("The checkpoint changed. Cancel and review a fresh checkpoint.");
      if (current(operation)) setReview({ ...item, value });
    } catch (e) { if (current(operation)) setError(failure(item.verifyId, e)); }
    finally { if (current(operation)) { action.current = null; setBusy(null); } }
  }
  async function create() {
    if (!review || action.current || (!review.value.activation && review.value.verification?.state !== "verified")) return;
    const item = review, operation = ++epoch.current; action.current = "create"; setBusy("create"); setError(null);
    try {
      if (!submitted.current.has(item.createId) && !await editorReady(operation)) return;
      if (!current(operation)) return;
      submitted.current.add(item.createId);
      const value = await api.createContinuation!(request(item, item.createId));
      if (!value.conversation || value.conversation.projectId !== projectId || value.conversation.provider !== target) throw new Error("The continuation response did not match this project and provider.");
      if (item.value.activation && value.conversation.id !== item.value.activation.conversationId) throw new Error("The continuation response did not match the retained destination.");
      const checkpoint = value.conversation.checkpoint;
      if (!checkpoint || checkpoint.sourceConversationId !== conversationId || checkpoint.sourceProvider !== provider || checkpoint.targetProvider !== target || checkpoint.digest !== item.value.digest) throw new Error("The destination did not confirm this exact source checkpoint. Retry to recover its receipt.");
      if (current(operation)) { setReview(null); onCreated(value); }
    } catch (e) { if (current(operation)) setError(failure(item.createId, e)); }
    finally { if (current(operation)) { action.current = null; setBusy(null); } }
  }
  async function cancel() {
    if (!review || action.current === "create" || action.current === "cancel") return;
    if (review.value.activation) { setReview(null); return; }
    const item = review, operation = ++epoch.current; action.current = "cancel"; setBusy("cancel"); setError(null);
    try {
      if (item.value.handoffId && !api.cancelContinuation) throw new Error("Native cancellation is unavailable. This checkpoint is retained until its status can be recovered.");
      if (api.cancelContinuation && item.value.handoffId) {
        const value = await api.cancelContinuation(request(item, item.cancelId)); validate(value);
        if (value.digest !== item.value.digest) throw new Error("The cancellation response did not match this checkpoint. Retry to recover its receipt.");
        if (value.verification?.state !== "cancelled") {
          if (current(operation)) setReview({ ...item, value });
          throw new Error(value.verification?.reason || "Cancellation is not confirmed. The original checkpoint is retained.");
        }
      }
      if (current(operation)) setReview(null);
    } catch (e) { if (current(operation)) setError(e instanceof Error ? e.message : String(e)); }
    finally { if (current(operation)) { action.current = null; setBusy(null); } }
  }
  const value = review?.value, verification = value?.verification;
  const supported = value?.schemaVersion === 2 && !!api.verifyContinuation;
  const blocked = !!value?.blockedReasons?.length;
  return <>
    <button type="button" className="dc-review" disabled={disabled || !!busy} onClick={() => void inspect()}>Continue with {label}</button>
    {error && !review && <p role="alert" className="dc-error">{error}</p>}
    {review && <dialog ref={dialog} className="dc-continuation-dialog" aria-labelledby="dc-continuation-title" onCancel={event => { event.preventDefault(); void cancel(); }}>
      <h2 id="dc-continuation-title">Continue with {label}</h2>
      <p>{value!.activation ? "This checkpoint already created a continuation. Open its saved conversation to review its current status." : `Review the checkpoint, then let ${label} verify it with read-only access. Verification uses your connected provider account. Continuing requires unchanged files and permissions.`}</p>
      <p>The original conversation keeps its saved history. {value!.omittedTurns > 0 && `${value!.omittedTurns} older turns are omitted.`}</p>
      {value!.omissions?.length ? <ul aria-label="Checkpoint omissions">{value!.omissions.map((item, i) => <li key={i}>{item}</li>)}</ul> : null}
      {blocked && <div role="status"><strong>Handoff needs attention</strong><ul>{value!.blockedReasons!.map((item, i) => <li key={i}>{item}</li>)}</ul></div>}
      {!supported && <p role="status">This checkpoint is a historical reference. Verified handoff requires the updated native runtime.</p>}
      <details><summary>Review checkpoint</summary><pre>{value!.content}</pre></details>
      {verification && <p role="status">{busy === "verify" ? "Verifying checkpoint…" : verification.state === "verified" ? "Checkpoint verified. Ready to continue." : verification.reason || "Checkpoint verification is required."}</p>}
      {error && <p role="alert" className="dc-error">{error}</p>}
      <footer>
        <button type="button" disabled={busy === "create" || busy === "cancel"} onClick={() => void cancel()}>{busy === "cancel" ? "Cancelling…" : value!.activation ? "Close" : "Cancel"}</button>
        {value!.activation
          ? <button type="button" disabled={!!busy} onClick={() => void create()}>{busy === "create" ? "Opening…" : "Open continuation"}</button>
          : verification?.state === "verified"
          ? <button type="button" disabled={!!busy || blocked} onClick={() => void create()}>{busy === "create" ? "Creating…" : "Create continuation"}</button>
          : <button type="button" disabled={!!busy || blocked || !supported || (verification?.state === "running" && !verification.commandId) || !!(verification && ["disagreed", "cancelled", "unavailable", "recoveryRequired"].includes(verification.state))} onClick={() => void verify()}>{busy === "verify" ? "Verifying…" : verification?.state === "running" ? "Refresh verification" : "Verify checkpoint"}</button>}
      </footer>
    </dialog>}
  </>;
}
