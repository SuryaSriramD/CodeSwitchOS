import { act, renderHook } from "@testing-library/react";
import { beforeEach, describe, expect, it } from "vitest";
import { useWorkbenchLayout } from "./useWorkbenchLayout";
const key = "codeswitchos.workbench.layout.v2", legacy = "codeswitchos.workbench.layout.v1";
beforeEach(() => { localStorage.removeItem(key); localStorage.removeItem(legacy); });
describe("Codex shell layout preferences", () => {
  it("starts with an independent 280px projects sidebar and no tool pane", () => {
    const { result } = renderHook(useWorkbenchLayout);
    expect(result.current).toMatchObject({ sidebarOpen: true, sidebarWidth: 280, selected: null, reviewWidth: 420, editorLayout: "chat" });
    act(() => result.current.select("source-control"));
    act(() => result.current.toggleSidebar());
    expect(result.current).toMatchObject({ sidebarOpen: false, selected: "source-control" });
    act(() => result.current.select(null));
    expect(result.current.sidebarOpen).toBe(false);
  });
  it("migrates projects to an open sidebar while preserving widths and editor layout", () => {
    localStorage.setItem(legacy, JSON.stringify({ selected: "projects", sidebarWidth: 305, reviewWidth: 480, editorLayout: "split", codePercent: 63 }));
    const { result } = renderHook(useWorkbenchLayout);
    expect(result.current).toMatchObject({ selected: null, sidebarOpen: true, sidebarWidth: 305, reviewWidth: 480, editorLayout: "split", codePercent: 63 });
    expect(JSON.parse(localStorage.getItem(key)!)).toMatchObject({ sidebarOpen: true, selected: null });
  });
  it("restores new preferences instead of reusing legacy navigation", () => {
    localStorage.setItem(key, JSON.stringify({ selected: "agents", sidebarOpen: false, sidebarWidth: 281, reviewWidth: 421, editorLayout: "code", codePercent: 62 }));
    localStorage.setItem(legacy, JSON.stringify({ selected: "projects" }));
    const { result } = renderHook(useWorkbenchLayout);
    expect(result.current).toMatchObject({ selected: "agents", sidebarOpen: false, editorLayout: "code", codePercent: 62 });
    act(() => result.current.resize("sidebar", Number.NaN));
    expect(result.current.sidebarWidth).toBe(281);
    act(() => result.current.resize("review", 900));
    expect(result.current.reviewWidth).toBe(680);
    act(() => result.current.select("projects"));
    expect(result.current).toMatchObject({ selected: null, sidebarOpen: true });
  });
  it("handles corrupt local preferences and keeps defaults resettable", () => {
    localStorage.setItem(key, "{oops");
    const { result } = renderHook(useWorkbenchLayout);
    act(() => result.current.setEditorLayout("code"));
    act(() => result.current.reset());
    expect(result.current).toMatchObject({ selected: null, sidebarOpen: true, sidebarWidth: 280, editorLayout: "chat" });
  });
});
