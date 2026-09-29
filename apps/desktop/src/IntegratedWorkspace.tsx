import { useEffect, useRef, type CSSProperties, type ReactNode, type PointerEvent } from "react";
import { Code2, Columns2, MessageSquare } from "lucide-react";
import type { EditorLayout } from "./useWorkbenchLayout";
import "./IntegratedWorkspace.css";

/** Both owners stay mounted: hiding a pane never discards a conversation or editor draft. */
export function IntegratedWorkspace({ layout, codePercent, onLayout, onResize, code, conversation, codeTools }: {
  layout: EditorLayout; codePercent: number; onLayout: (layout: EditorLayout) => void;
  onResize: (percent: number) => void; code: ReactNode; conversation: ReactNode; codeTools?: ReactNode;
}) {
  const body = useRef<HTMLDivElement>(null);
  const resizeCleanup = useRef<(() => void) | null>(null);
  useEffect(() => () => resizeCleanup.current?.(), [layout]);
  const resize = (event: PointerEvent<HTMLDivElement>) => {
    if (event.button !== 0) return;
    event.preventDefault();
    const element = event.currentTarget, rect = body.current?.getBoundingClientRect();
    if (!rect?.width) return;
    resizeCleanup.current?.();
    const startX = event.clientX;
    const visibleCode = body.current?.querySelector<HTMLElement>(".iw-code");
    const initialPercent = visibleCode?.getBoundingClientRect().width
      ? visibleCode.getBoundingClientRect().width / rect.width * 100 : codePercent;
    element.setPointerCapture(event.pointerId);
    const move = (next: globalThis.PointerEvent) => {
      if (next.pointerId !== event.pointerId) return;
      onResize(Math.max(35, Math.min(70, initialPercent + (startX - next.clientX) / rect.width * 100)));
    };
    const end = (next?: Event) => {
      if (next && "pointerId" in next && next.pointerId !== event.pointerId) return;
      element.removeEventListener("pointermove", move);
      element.removeEventListener("pointerup", end);
      element.removeEventListener("pointercancel", end);
      element.removeEventListener("lostpointercapture", end);
      resizeCleanup.current = null;
    };
    resizeCleanup.current = end;
    element.addEventListener("pointermove", move);
    element.addEventListener("pointerup", end);
    element.addEventListener("pointercancel", end);
    element.addEventListener("lostpointercapture", end);
  };
  return <section className={`integrated-workspace iw-${layout}`} aria-label="Coding workspace">
    <div className="iw-body" ref={body} style={{ "--code-percent": `${codePercent}%` } as CSSProperties}>
      <div className="iw-chat" hidden={layout === "code"}>{conversation}</div>
      {layout === "split" && <div className="iw-separator" role="separator" aria-label="Editor and chat split" tabIndex={0}
        aria-orientation="vertical" aria-valuemin={35} aria-valuemax={70} aria-valuenow={Math.round(codePercent)}
        onPointerDown={resize} onDoubleClick={() => onResize(55)} onKeyDown={event => {
          if (!["ArrowLeft", "ArrowRight", "Home", "End"].includes(event.key)) return;
          event.preventDefault(); onResize(event.key === "Home" ? 35 : event.key === "End" ? 70 : Math.max(35, Math.min(70, codePercent + (event.key === "ArrowLeft" ? 2 : -2))));
        }} />}
      {layout === "split" && <button type="button" className="iw-drawer-backdrop" aria-label="Close code panel" onClick={() => onLayout("chat")} />}
      <div className="iw-code" hidden={layout === "chat"}>
        <header className="iw-toolbar">{codeTools && <div className="iw-code-tools">{codeTools}</div>}<div className="iw-layout-switcher" role="group" aria-label="Workspace layout">
          {([{ id: "chat", label: "Chat", icon: MessageSquare }, { id: "code", label: "Code", icon: Code2 },
            { id: "split", label: "Split", icon: Columns2 }] as const).map(({ id, label, icon: Icon }) =>
            <button type="button" key={id} aria-pressed={layout === id} title={`${label} layout`} onClick={() => onLayout(id)}><Icon size={14} aria-hidden />{label}</button>)}
        </div></header>
        <div className="iw-code-surface">{code}</div>
      </div>
    </div>
  </section>;
}
