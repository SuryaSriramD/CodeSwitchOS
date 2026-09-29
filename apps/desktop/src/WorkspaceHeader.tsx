import { Braces, Code2, GitBranch, PanelLeft, Users } from "lucide-react";
import type { ReactNode } from "react";
import type { Activity } from "./workbench-types";
import type { EditorLayout } from "./useWorkbenchLayout";

export type HeaderTool = "source-control" | "agents" | "context";
export function WorkspaceHeader({ title, subtitle, sidebarOpen, onToggleSidebar, activeTool, editorLayout, onCode, onTool, children }: {
  title: string; subtitle?: string; sidebarOpen: boolean; onToggleSidebar: () => void; activeTool: Activity | null;
  editorLayout: EditorLayout; onCode: () => void; onTool: (tool: HeaderTool) => void; children?: ReactNode;
}) {
  return <header className="codex-workspace-header" data-tauri-drag-region>
    <div className="shell-window-navigation" data-tauri-drag-region><button type="button" className="shell-icon-button" aria-label={sidebarOpen ? "Hide project sidebar" : "Show project sidebar"}
      title={sidebarOpen ? "Hide project sidebar" : "Show project sidebar"} aria-expanded={sidebarOpen} aria-controls="workbench-sidebar" onClick={onToggleSidebar}><PanelLeft size={17} aria-hidden /></button></div>
    <div className="shell-conversation-heading" data-tauri-drag-region><strong title={title} data-tauri-drag-region>{title}</strong>{subtitle && <span title={subtitle} data-tauri-drag-region>{subtitle}</span>}</div>
    <div className="shell-header-actions">{children}<nav className="shell-tool-actions" aria-label="Workspace panels">
      <button type="button" className="shell-tool-button" aria-label="Code" aria-pressed={editorLayout !== "chat"} title="Open code editor" onClick={onCode}><Code2 size={16} aria-hidden /><span>Code</span></button>
      {([{ id: "source-control", label: "Changes", icon: GitBranch }, { id: "agents", label: "Agents", icon: Users }, { id: "context", label: "Context", icon: Braces }] as const).map(({ id, label, icon: Icon }) =>
        <button type="button" key={id} className="shell-tool-button" aria-label={label} title={label} aria-pressed={activeTool === id} onClick={() => onTool(id)}><Icon size={16} aria-hidden /><span>{label}</span></button>)}
    </nav></div>
  </header>;
}
