import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { createRef } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { UnsavedEditorGuard, type EditorLifecycleBarrier } from "./UnsavedEditorGuard";

const native = vi.hoisted(() => ({
  invoke: vi.fn(), isTauri: vi.fn(), close: vi.fn(), unlisten: vi.fn(),
  windowClose: undefined as ((event: { preventDefault(): void }) => void) | undefined,
  applicationQuit: undefined as (() => void) | undefined,
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke: native.invoke, isTauri: native.isTauri }));
vi.mock("@tauri-apps/api/window", () => ({ getCurrentWindow: () => ({ close: native.close,
  onCloseRequested: (callback: typeof native.windowClose) => { native.windowClose = callback; return Promise.resolve(native.unlisten); },
}) }));
vi.mock("@tauri-apps/api/event", () => ({ listen: (event: string, callback: () => void) => {
  if (event === "codeswitch-editor-close-requested") native.applicationQuit = callback;
  return Promise.resolve(native.unlisten);
} }));

beforeEach(() => {
  native.isTauri.mockReturnValue(true);
  native.invoke.mockImplementation(async (command: string) => command === "register_editor_lifecycle" ? { generation: 3 } : undefined);
  native.windowClose = undefined; native.applicationQuit = undefined;
});

describe("native editor quit protection", () => {
  it("opens the same draft dialog for Cmd+Q and only authorizes explicit discard", async () => {
    render(<UnsavedEditorGuard dirty />);
    await waitFor(() => expect(native.invoke).toHaveBeenCalledWith("set_editor_dirty", { request: { generation: 3, sequence: 2, dirty: true } }));
    act(() => native.applicationQuit?.());
    expect(screen.getByRole("alertdialog")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Keep editing" }));
    expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
    expect(native.invoke.mock.calls.some(call => call[0] === "confirm_editor_exit")).toBe(false);
    act(() => native.applicationQuit?.());
    fireEvent.click(screen.getByRole("button", { name: "Discard drafts and close" }));
    fireEvent.click(screen.getByRole("button", { name: "Discard drafts and close" }));
    await waitFor(() => expect(native.invoke).toHaveBeenCalledWith("confirm_editor_exit", { request: { generation: 3, sequence: 2 } }));
    expect(native.invoke.mock.calls.filter(call => call[0] === "confirm_editor_exit")).toHaveLength(1);
    expect(native.close).not.toHaveBeenCalled();
  });

  it("still prevents ordinary dirty window-close requests", async () => {
    const mounted = render(<UnsavedEditorGuard dirty />);
    const preventDefault = vi.fn(); act(() => native.windowClose?.({ preventDefault }));
    expect(preventDefault).toHaveBeenCalledOnce();
    expect(screen.getByRole("alertdialog")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Keep editing" }));
    mounted.rerender(<UnsavedEditorGuard dirty={false} />);
    await waitFor(() => expect(native.invoke).toHaveBeenCalledWith("set_editor_dirty", { request: { generation: 3, sequence: 3, dirty: false } }));
    preventDefault.mockClear(); act(() => native.windowClose?.({ preventDefault }));
    expect(preventDefault).not.toHaveBeenCalled();
  });

  it("waits for ordered dirty synchronization before confirming exit", async () => {
    let release!: () => void;
    const pending = new Promise<void>(resolve => { release = resolve; });
    native.invoke.mockImplementation(async (command: string) => {
      if (command === "register_editor_lifecycle") return { generation: 3 };
      if (command === "set_editor_dirty") await pending;
    });
    render(<UnsavedEditorGuard dirty />);
    act(() => native.applicationQuit?.());
    fireEvent.click(screen.getByRole("button", { name: "Discard drafts and close" }));
    expect(native.invoke.mock.calls.some(call => call[0] === "confirm_editor_exit")).toBe(false);
    await act(async () => release());
    await waitFor(() => expect(native.invoke).toHaveBeenCalledWith("confirm_editor_exit", { request: { generation: 3, sequence: 2 } }));
  });

  it("keeps the app open when native draft confirmation fails", async () => {
    native.invoke.mockImplementation(async (command: string) => {
      if (command === "register_editor_lifecycle") return { generation: 3 };
      if (command === "confirm_editor_exit") throw new Error("Editor drafts changed");
    });
    render(<UnsavedEditorGuard dirty />);
    act(() => native.applicationQuit?.());
    fireEvent.click(screen.getByRole("button", { name: "Discard drafts and close" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Editor drafts changed");
    expect(screen.getByRole("alertdialog")).toBeInTheDocument();
    expect(native.close).not.toHaveBeenCalled();
  });

  it("does not call native lifecycle APIs in the browser preview", () => {
    native.isTauri.mockReturnValue(false);
    render(<UnsavedEditorGuard dirty />);
    expect(native.invoke).not.toHaveBeenCalled();
  });

  it("waits for the exact native clean acknowledgment before fresh handoff", async () => {
    const syncRef = createRef<EditorLifecycleBarrier>(); let dirty = true;
    const view = render(<UnsavedEditorGuard syncRef={syncRef} dirty />);
    await waitFor(() => expect(native.invoke).toHaveBeenCalledWith("set_editor_dirty", { request: { generation: 3, sequence: 2, dirty: true } }));
    let release!: () => void; const held = new Promise<void>(resolve => { release = resolve; });
    native.invoke.mockImplementation(async (command, args) => {
      if (command === "set_editor_dirty" && !args.request.dirty) await held;
    });
    dirty = false; view.rerender(<UnsavedEditorGuard syncRef={syncRef} dirty={false} />);
    let settled = false;
    const admission = syncRef.current!.confirmSaved(() => dirty).then(value => { settled = true; return value; });
    await waitFor(() => expect(native.invoke).toHaveBeenCalledWith("set_editor_dirty", { request: { generation: 3, sequence: 3, dirty: false } }));
    expect(settled).toBe(false);
    await act(async () => release());
    expect(await admission).toBe(true);
    expect(native.invoke).toHaveBeenLastCalledWith("set_editor_dirty", { request: { generation: 3, sequence: 4, dirty: false } });
  });

  it("rejects handoff when any project gains a draft during clean acknowledgment", async () => {
    const syncRef = createRef<EditorLifecycleBarrier>(); let dirty = false;
    render(<UnsavedEditorGuard syncRef={syncRef} dirty={false} />);
    await waitFor(() => expect(native.invoke).toHaveBeenCalledWith("set_editor_dirty", { request: { generation: 3, sequence: 2, dirty: false } }));
    let release!: () => void; const held = new Promise<void>(resolve => { release = resolve; });
    native.invoke.mockImplementation(async () => { await held; });
    const admission = syncRef.current!.confirmSaved(() => dirty);
    await waitFor(() => expect(native.invoke).toHaveBeenCalledWith("set_editor_dirty", { request: { generation: 3, sequence: 3, dirty: false } }));
    dirty = true;
    await act(async () => release());
    expect(await admission).toBe(false);
  });

  it("does not grant handoff after a failed native clean acknowledgment", async () => {
    const syncRef = createRef<EditorLifecycleBarrier>();
    render(<UnsavedEditorGuard syncRef={syncRef} dirty={false} />);
    await waitFor(() => expect(native.invoke).toHaveBeenCalledWith("set_editor_dirty", { request: { generation: 3, sequence: 2, dirty: false } }));
    native.invoke.mockRejectedValueOnce(new Error("Native editor reply lost"));
    await expect(syncRef.current!.confirmSaved(() => false)).rejects.toThrow("Native editor reply lost");
  });
});
