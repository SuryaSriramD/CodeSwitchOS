import { fireEvent, render, screen } from "@testing-library/react";
import { useState } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { IntegratedWorkspace } from "./IntegratedWorkspace";
import { useWorkbenchLayout } from "./useWorkbenchLayout";

function Draft({ name }: { name: string }) {
  const [text, setText] = useState("");
  return <input aria-label={name} value={text} onChange={event => setText(event.target.value)} />;
}
function Workspace() {
  const layout = useWorkbenchLayout();
  return <><button onClick={() => layout.setEditorLayout("split")}>Open code editor</button><IntegratedWorkspace layout={layout.editorLayout} codePercent={layout.codePercent}
    onLayout={layout.setEditorLayout} onResize={layout.setCodePercent}
    code={<Draft name="Editor draft" />} conversation={<Draft name="Chat draft" />} /></>;
}
beforeEach(() => localStorage.removeItem("codeswitchos.workbench.layout.v2"));

describe("embedded workspace layout", () => {
  it("keeps editor and conversation buffers mounted across all layouts and remembers the layout", () => {
    const first = render(<Workspace />);
    fireEvent.change(screen.getByRole("textbox", { name: "Chat draft" }), { target: { value: "Fix this function" } });
    fireEvent.click(screen.getByRole("button", { name: "Open code editor" }));
    fireEvent.click(screen.getByRole("button", { name: "Code" }));
    fireEvent.change(screen.getByRole("textbox", { name: "Editor draft" }), { target: { value: "unsaved source" } });
    fireEvent.click(screen.getByRole("button", { name: "Split" }));
    expect(screen.getByRole("textbox", { name: "Chat draft" })).toHaveValue("Fix this function");
    expect(screen.getByRole("textbox", { name: "Editor draft" })).toHaveValue("unsaved source");
    fireEvent.keyDown(screen.getByRole("separator"), { key: "ArrowLeft" });
    expect(screen.getByRole("separator")).toHaveAttribute("aria-valuenow", "57");
    fireEvent.click(screen.getByRole("button", { name: "Chat" }));
    expect(screen.queryByRole("textbox", { name: "Editor draft" })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Open code editor" }));
    expect(screen.getByRole("textbox", { name: "Editor draft" })).toHaveValue("unsaved source");
    first.unmount(); render(<Workspace />);
    expect(screen.getByRole("button", { name: "Split" })).toHaveAttribute("aria-pressed", "true");
    expect(screen.getByRole("separator")).toHaveAttribute("aria-valuenow", "57");
  });
  it("constrains keyboard resizing", () => {
    const resize = vi.fn();
    render(<IntegratedWorkspace layout="split" codePercent={70} onLayout={vi.fn()} onResize={resize} code="code" conversation="chat" />);
    fireEvent.keyDown(screen.getByRole("separator"), { key: "ArrowLeft" });
    expect(resize).toHaveBeenLastCalledWith(70);
    fireEvent.keyDown(screen.getByRole("separator"), { key: "Home" });
    expect(resize).toHaveBeenLastCalledWith(35);
  });
  it("tracks splitter movement from the grab point and stops after cancellation", () => {
    class TestPointerEvent extends MouseEvent {
      pointerId: number;
      constructor(type: string, init: MouseEventInit & { pointerId?: number } = {}) { super(type, init); this.pointerId = init.pointerId ?? 1; }
    }
    vi.stubGlobal("PointerEvent", TestPointerEvent);
    try {
      const resize = vi.fn();
      const mounted = render(<IntegratedWorkspace layout="split" codePercent={55} onLayout={vi.fn()} onResize={resize} code="code" conversation="chat" />);
      const separator = screen.getByRole("separator");
      const body = mounted.container.querySelector<HTMLElement>(".iw-body")!;
      const editor = mounted.container.querySelector<HTMLElement>(".iw-body > .iw-code")!;
      vi.spyOn(body, "getBoundingClientRect").mockReturnValue({ left: 0, right: 1000, width: 1000 } as DOMRect);
      vi.spyOn(editor, "getBoundingClientRect").mockReturnValue({ width: 550 } as DOMRect);
      separator.setPointerCapture = vi.fn();
      fireEvent.pointerDown(separator, { pointerId: 1, button: 0, clientX: 447 });
      fireEvent.pointerMove(separator, { pointerId: 1, clientX: 447 });
      expect(resize.mock.lastCall?.[0]).toBeCloseTo(55);
      fireEvent.pointerMove(separator, { pointerId: 1, clientX: 347 });
      expect(resize.mock.lastCall?.[0]).toBeCloseTo(65);
      fireEvent.pointerMove(separator, { pointerId: 2, clientX: 100 });
      expect(resize).toHaveBeenCalledTimes(2);
      fireEvent.pointerCancel(separator, { pointerId: 1 });
      fireEvent.pointerMove(separator, { pointerId: 1, clientX: 400 });
      expect(resize).toHaveBeenCalledTimes(2);
      fireEvent.pointerDown(separator, { pointerId: 1, button: 0, clientX: 447 });
      mounted.unmount();
      fireEvent.pointerMove(separator, { pointerId: 1, clientX: 400 });
      expect(resize).toHaveBeenCalledTimes(2);
    } finally { vi.unstubAllGlobals(); }
  });

});
