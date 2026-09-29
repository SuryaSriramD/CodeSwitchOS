import { BookOpen, Blocks, FolderOpen, MessageCircle } from "lucide-react";
import type { ReactNode, KeyboardEvent } from "react";

export type AppDestination = "conversation" | "projects" | "skills" | "extensions";
const destinations = [
  { id: "conversation", label: "Chats", icon: MessageCircle },
  { id: "projects", label: "Project library", icon: FolderOpen },
  { id: "skills", label: "Skills library", icon: BookOpen },
  { id: "extensions", label: "Extension library", icon: Blocks },
] as const;

/** App destinations stay separate from the tools belonging to the current chat. */
export function AppNavigationRail({ selected, onSelect, children }: {
  selected: AppDestination | null; onSelect: (destination: AppDestination) => void; children?: ReactNode;
}) {
  const navigate = (event: KeyboardEvent<HTMLElement>) => {
    if (!["ArrowUp", "ArrowDown", "Home", "End"].includes(event.key)) return;
    const buttons = [...event.currentTarget.querySelectorAll<HTMLButtonElement>(".app-rail-button")];
    const index = buttons.indexOf(document.activeElement as HTMLButtonElement);
    if (index < 0) return;
    event.preventDefault();
    const next = event.key === "Home" ? 0 : event.key === "End" ? buttons.length - 1
      : (index + (event.key === "ArrowDown" ? 1 : buttons.length - 1)) % buttons.length;
    buttons[next]?.focus();
  };
  return <nav className="app-navigation-rail" aria-label="Application navigation" onKeyDown={navigate}>
    <div className="app-rail-destinations">{destinations.map(({ id, label, icon: Icon }) =>
      <button type="button" key={id} className="app-rail-button" title={label} aria-label={label}
        aria-current={selected === id ? "page" : undefined} onClick={() => onSelect(id)}>
        <Icon size={19} strokeWidth={1.65} aria-hidden />
      </button>)}</div>
    <div className="app-rail-bottom">{children}</div>
  </nav>;
}
