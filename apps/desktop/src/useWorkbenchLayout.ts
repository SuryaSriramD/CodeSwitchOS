import { useCallback, useEffect, useState } from "react";
import type { Activity } from "./workbench-types";

export type EditorLayout = "chat" | "code" | "split";
export type WorkbenchLayout = { selected: Activity | null; sidebarOpen: boolean; sidebarWidth: number; reviewWidth: number; editorLayout: EditorLayout; codePercent: number };
const defaults: WorkbenchLayout = { selected: null, sidebarOpen: true, sidebarWidth: 280, reviewWidth: 420, editorLayout: "chat", codePercent: 55 };
const activities = ["projects", "explorer", "search", "source-control", "agents", "context", "extensions", "connections", "settings"];
const key = "codeswitchos.workbench.layout.v2";
const legacyKey = "codeswitchos.workbench.layout.v1";
const clamp = (value: number, min: number, max: number) => Math.max(min, Math.min(max, value));
function read(): WorkbenchLayout {
  try {
    const saved = localStorage.getItem(key);
    const value = JSON.parse(saved ?? localStorage.getItem(legacyKey) ?? "null");
    if (!value || (value.selected !== null && !activities.includes(value.selected))) return defaults;
    return { selected: value.selected === "projects" ? null : value.selected,
      sidebarOpen: saved && typeof value.sidebarOpen === "boolean" ? value.sidebarOpen : value.selected !== null,
      editorLayout: ["chat", "code", "split"].includes(value.editorLayout) ? value.editorLayout : "chat",
      codePercent: typeof value.codePercent === "number" && Number.isFinite(value.codePercent) ? clamp(value.codePercent, 35, 70) : 55,
      sidebarWidth: typeof value.sidebarWidth === "number" && Number.isFinite(value.sidebarWidth) ? clamp(value.sidebarWidth, 224, 400) : 280,
      reviewWidth: typeof value.reviewWidth === "number" && Number.isFinite(value.reviewWidth) ? clamp(value.reviewWidth, 300, 680) : 420 };
  } catch { return defaults; }
}
export function useWorkbenchLayout() {
  const [layout, setLayout] = useState<WorkbenchLayout>(read);
  useEffect(() => { try { localStorage.setItem(key, JSON.stringify(layout)); } catch { /* Layout preferences are optional. */ } }, [layout]);
  // The projects sidebar and a workspace tool can now be visible independently.
  const select = useCallback((selected: Activity | null) => setLayout(value => selected === "projects"
    ? { ...value, selected: null, sidebarOpen: true } : { ...value, selected }), []);
  const setSidebarOpen = useCallback((sidebarOpen: boolean) => setLayout(value => ({ ...value, sidebarOpen })), []);
  const toggleSidebar = useCallback(() => setLayout(value => ({ ...value, sidebarOpen: !value.sidebarOpen })), []);
  const resize = useCallback((kind: "sidebar" | "review", width: number) => {
    if (!Number.isFinite(width)) return;
    setLayout(value => ({ ...value, [kind === "sidebar" ? "sidebarWidth" : "reviewWidth"]: clamp(width, kind === "sidebar" ? 224 : 300, kind === "sidebar" ? 400 : 680) }));
  }, []);
  const reset = useCallback(() => setLayout(defaults), []);
  const setEditorLayout = useCallback((editorLayout: EditorLayout) => setLayout(value => ({ ...value, editorLayout })), []);
  const setCodePercent = useCallback((codePercent: number) => {
    if (Number.isFinite(codePercent)) setLayout(value => ({ ...value, codePercent: clamp(codePercent, 35, 70) }));
  }, []);
  return { ...layout, select, setSidebarOpen, toggleSidebar, resize, reset, setEditorLayout, setCodePercent };
}
