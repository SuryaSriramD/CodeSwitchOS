import { useEffect, useImperativeHandle, useRef, useState, type Ref } from "react";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";

interface DraftOwner { generation: Promise<number>; sequence: number; tail: Promise<void>; }
export interface EditorLifecycleBarrier { confirmSaved(readDirty: () => boolean): Promise<boolean>; }

export function UnsavedEditorGuard({ dirty, onPreserveDrafts, syncRef }: { dirty: boolean; onPreserveDrafts?: () => Promise<boolean>; syncRef?: Ref<EditorLifecycleBarrier> }) {
  const hasDraft = useRef(dirty), allowClose = useRef(false);
  const owner = useRef<DraftOwner | null>(null);
  const publish = useRef<((value: boolean) => void) | null>(null);
  hasDraft.current = dirty;
  const [requested, setRequested] = useState(false);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    if (!isTauri()) return;
    let disposed = false;
    const listeners: (() => void)[] = [];
    const state: DraftOwner = { generation: invoke<{ generation: number }>("register_editor_lifecycle").then(value => value.generation), sequence: 0, tail: Promise.resolve() };
    owner.current = state;
    const sync = (value: boolean) => {
      const sequence = ++state.sequence;
      state.tail = state.tail.catch(() => {}).then(async () => {
        const generation = await state.generation;
        if (disposed) return;
        await invoke("set_editor_dirty", { request: { generation, sequence, dirty: value } });
      });
      void state.tail.catch(() => {
        if (!disposed) setError("Close protection is unavailable. Save your editor changes before quitting the app.");
      });
    };
    publish.current = sync;
    sync(hasDraft.current);
    const registerListener = (promise: Promise<() => void>) => {
      void promise.then(stop => { if (disposed) stop(); else listeners.push(stop); }).catch(() => {
        if (!disposed) setError("Close protection is unavailable. Save your editor changes before quitting the app.");
      });
    };
    registerListener(getCurrentWindow().onCloseRequested(event => {
      if (hasDraft.current) { event.preventDefault(); setRequested(true); }
    }));
    registerListener(listen("codeswitch-editor-close-requested", () => { setRequested(true); }));
    return () => { disposed = true; listeners.forEach(stop => stop()); if (owner.current === state) { owner.current = null; publish.current = null; } };
  }, []);
  useEffect(() => { publish.current?.(dirty); }, [dirty]);
  useImperativeHandle(syncRef, () => ({ async confirmSaved(readDirty) {
    if (readDirty()) return false;
    if (!isTauri()) return true;
    const state = owner.current;
    if (!state || !publish.current) throw new Error("Editor protection is still connecting. Try again.");
    // Publish the actual workspace owner's current state, including changes
    // that have not reached this component's next render yet.
    publish.current(false);
    for (;;) {
      const acknowledged = state.tail;
      await acknowledged;
      if (owner.current !== state || readDirty()) return false;
      if (state.tail === acknowledged) return true;
    }
  } }), []);
  if (!requested) return dirty && error ? <p className="iw-close-error" role="alert">{error}</p> : null;
  return <div className="iw-close-backdrop"><section className="iw-close-dialog" role="alertdialog" aria-modal="true" aria-labelledby="unsaved-editor-heading">
    <h2 id="unsaved-editor-heading">Keep your unsaved changes?</h2>
    <p>{onPreserveDrafts ? "Your files have unsaved changes. Keep editing, or save an encrypted draft for recovery when you reopen." : "Editor drafts will be lost when this window closes. Keep editing to save them first."}</p>
    {error && <p role="alert">{error}</p>}
    <div><button type="button" autoFocus onClick={() => setRequested(false)}>Keep editing</button>
      <button type="button" onClick={() => {
        const state = owner.current;
        if (!state || allowClose.current) return;
        allowClose.current = true;
        void state.tail.then(async () => {
          if (onPreserveDrafts && !await onPreserveDrafts()) throw new Error("Draft recovery could not be saved. Keep editing and save your files before closing.");
          const generation = await state.generation;
          await invoke("confirm_editor_exit", { request: { generation, sequence: state.sequence } });
        }).catch(failure => { allowClose.current = false; setError(String(failure)); });
      }}>{onPreserveDrafts ? "Keep drafts and close" : "Discard drafts and close"}</button></div>
  </section></div>;
}
