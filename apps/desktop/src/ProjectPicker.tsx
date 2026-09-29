import { useEffect, useRef } from "react";
import { X } from "lucide-react";
import type { AppSnapshot, CoordinatorApi } from "@codeswitchos/shared";
import { Projects } from "./Projects";
import "./ProjectPicker.css";

export function ProjectPicker({ api, snapshot, onSnapshot, onOpened, onClose, onManage }: {
  api: CoordinatorApi;
  snapshot: AppSnapshot;
  onSnapshot: (snapshot: AppSnapshot) => void;
  onOpened: (changed: boolean) => void;
  onClose: () => void;
  onManage: () => void;
}) {
  const panel = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const previous = document.activeElement as HTMLElement | null;
    const input = panel.current?.querySelector<HTMLInputElement>('input[type="search"]');
    (input ?? panel.current)?.focus();
    return () => { if (previous?.isConnected) previous.focus(); };
  }, []);
  return <div className="project-picker-backdrop" onMouseDown={event => { if (event.target === event.currentTarget) onClose(); }}>
    <div ref={panel} className="project-picker-dialog" role="dialog" aria-modal="true" aria-labelledby="project-picker-title" tabIndex={-1}
      onKeyDown={event => {
        if (event.key === "Escape") { event.preventDefault(); event.stopPropagation(); onClose(); }
        if (event.key !== "Tab") return;
        const controls = Array.from(panel.current?.querySelectorAll<HTMLElement>('button:not([disabled]), input:not([disabled]), summary, [href], [tabindex="0"]') ?? [])
          .filter(element => !element.closest('[hidden]') && element.getClientRects().length > 0);
        const first = controls[0], last = controls.at(-1);
        if (!first) { event.preventDefault(); panel.current?.focus(); }
        else if (event.shiftKey && (document.activeElement === first || document.activeElement === panel.current)) { event.preventDefault(); last?.focus(); }
        else if (!event.shiftKey && document.activeElement === last) { event.preventDefault(); first.focus(); }
      }}>
      <header className="project-picker-heading"><div><h2 id="project-picker-title">Open project</h2><p>Choose a project or open a folder on your Mac.</p></div>
        <button type="button" className="icon-button" aria-label="Close project picker" onClick={onClose}><X size={18} aria-hidden /></button>
      </header>
      <div className="project-picker-content"><Projects compact api={api} snapshot={snapshot} onSnapshot={onSnapshot} onOpened={onOpened} /></div>
      <footer className="project-picker-footer"><button type="button" onClick={onManage}>Manage projects &amp; imports</button><span>⌘O to open a folder</span></footer>
    </div>
  </div>;
}
