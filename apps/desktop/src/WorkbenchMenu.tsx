import { useEffect, useId, useRef, useState, type KeyboardEvent } from "react";
import { BarChart3, BookOpen, Blocks, ChevronDown, Network, Settings } from "lucide-react";
export type WorkbenchMenuAction = "settings" | "connections" | "usage" | "skills" | "extensions";
const actions = [
  { id: "settings", label: "Settings", icon: Settings }, { id: "connections", label: "Connections", icon: Network },
  { id: "usage", label: "Usage", icon: BarChart3 }, { id: "skills", label: "Skills", icon: BookOpen },
  { id: "extensions", label: "Extensions", icon: Blocks },
] as const;
export function WorkbenchMenu({ onSelect, disabled = false, compact = false }: { onSelect: (action: WorkbenchMenuAction) => void; disabled?: boolean; compact?: boolean }) {
  const [open, setOpen] = useState(false), id = useId();
  const root = useRef<HTMLDivElement>(null), trigger = useRef<HTMLButtonElement>(null);
  const close = (focus = false) => { setOpen(false); if (focus) trigger.current?.focus(); };
  useEffect(() => {
    if (!open) return;
    root.current?.querySelector<HTMLButtonElement>('[role="menuitem"]')?.focus();
    const outside = (event: PointerEvent) => { if (!root.current?.contains(event.target as Node)) close(); };
    document.addEventListener("pointerdown", outside);
    return () => document.removeEventListener("pointerdown", outside);
  }, [open]);
  const keyboard = (event: KeyboardEvent) => {
    if (event.key === "Escape") { event.preventDefault(); event.stopPropagation(); close(true); return; }
    if (event.key === "Tab") { close(true); return; }
    if (!["ArrowDown", "ArrowUp", "Home", "End"].includes(event.key)) return;
    const buttons = Array.from(root.current?.querySelectorAll<HTMLButtonElement>('[role="menuitem"]') ?? []);
    if (!buttons.length) return;
    const index = buttons.indexOf(document.activeElement as HTMLButtonElement);
    const next = event.key === "Home" ? 0 : event.key === "End" ? buttons.length - 1 : (index + (event.key === "ArrowDown" ? 1 : buttons.length - 1)) % buttons.length;
    event.preventDefault(); buttons[next]?.focus();
  };
  return <div className={`workbench-menu${compact ? " workbench-menu-compact" : ""}`} ref={root} onKeyDown={keyboard}>
    <button type="button" className="workbench-menu-trigger" ref={trigger} disabled={disabled} aria-label="Application menu" aria-haspopup="menu"
      aria-expanded={open} aria-controls={open ? id : undefined} onClick={() => setOpen(value => !value)} onKeyDown={event => {
        if (!open && ["ArrowDown", "ArrowUp"].includes(event.key)) { event.preventDefault(); setOpen(true); }
      }} title="Application menu"><span className="shell-brand-mark" aria-hidden>CS</span>{!compact && <><span>CodeSwitchOS</span><ChevronDown size={14} aria-hidden /></>}</button>
    {open && <div id={id} className="workbench-menu-popover" role="menu" aria-label="Application">{actions.map(({ id: action, label, icon: Icon }) =>
      <button key={action} type="button" role="menuitem" onClick={() => { close(true); onSelect(action); }}><Icon size={16} aria-hidden />{label}</button>)}</div>}
  </div>;
}
