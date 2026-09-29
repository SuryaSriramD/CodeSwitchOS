import { act, fireEvent, render, screen } from "@testing-library/react";
import { beforeAll, beforeEach, afterAll, describe, expect, it, vi } from "vitest";
import { AppearanceSettings } from "./AppearanceSettings";
import { getAppearanceSnapshot, initializeAppearance, setAppearancePreference, subscribeAppearance } from "./appearance";

const handlers = new Set<() => void>();
const media = { matches: false, addEventListener: (_: string, listener: () => void) => handlers.add(listener), removeEventListener: (_: string, listener: () => void) => handlers.delete(listener) };
function systemDark(dark: boolean) { act(() => { media.matches = dark; handlers.forEach(listener => listener()); }); }
beforeAll(() => { vi.stubGlobal("matchMedia", () => media); initializeAppearance(); });
beforeEach(() => { systemDark(false); setAppearancePreference("system"); });
afterAll(() => vi.unstubAllGlobals());

describe("workspace appearance", () => {
  it("commits a new palette before publishing it without waiting on background animation frames", () => {
    setAppearancePreference("dark");
    const root = document.documentElement;
    const commits: string[] = [];
    const layout = vi.spyOn(root, "offsetWidth", "get").mockImplementation(() => {
      expect(root).toHaveAttribute("data-appearance-changing", "true");
      commits.push(root.dataset.theme!);
      return 900;
    });
    const unsubscribe = subscribeAppearance(() => {
      expect(commits).toEqual(["dark", "light"]);
      expect(root).not.toHaveAttribute("data-appearance-changing");
      expect(root).toHaveAttribute("data-theme", "light");
    });
    try {
      setAppearancePreference("light");
      expect(commits).toEqual(["dark", "light"]);
      expect(root).not.toHaveAttribute("data-appearance-changing");
    } finally {
      unsubscribe();
      layout.mockRestore();
    }
  });
  it("applies and saves a selected theme without remounting the settings", () => {
    render(<AppearanceSettings />);
    const select = screen.getByRole("combobox", { name: "Appearance" });
    fireEvent.change(select, { target: { value: "dark" } });
    expect(document.documentElement).toHaveAttribute("data-theme", "dark");
    expect(document.documentElement.style.colorScheme).toBe("dark");
    expect(localStorage.getItem("codeswitch.appearance.v1")).toBe("dark");
    fireEvent.change(select, { target: { value: "light" } });
    expect(screen.getByRole("combobox", { name: "Appearance" })).toBe(select);
    expect(document.documentElement).toHaveAttribute("data-theme", "light");
  });
  it("follows system changes only while System is selected", () => {
    render(<AppearanceSettings />);
    systemDark(true);
    expect(screen.getByText("Following system appearance · Dark")).toBeVisible();
    fireEvent.change(screen.getByRole("combobox", { name: "Appearance" }), { target: { value: "light" } });
    systemDark(false); systemDark(true);
    expect(getAppearanceSnapshot()).toEqual({ preference: "light", resolved: "light" });
    fireEvent.change(screen.getByRole("combobox", { name: "Appearance" }), { target: { value: "system" } });
    expect(document.documentElement).toHaveAttribute("data-theme", "dark");
  });
  it("synchronizes saved appearance changes and safely handles invalid saved values", () => {
    render(<AppearanceSettings />);
    act(() => window.dispatchEvent(new StorageEvent("storage", { key: "codeswitch.appearance.v1", newValue: "dark" })));
    expect(screen.getByRole("combobox", { name: "Appearance" })).toHaveValue("dark");
    act(() => window.dispatchEvent(new StorageEvent("storage", { key: "codeswitch.appearance.v1", newValue: "invalid" })));
    expect(getAppearanceSnapshot()).toEqual({ preference: "system", resolved: "light" });
  });
  it("keeps theme controls usable if browser storage is unavailable", () => {
    const save = vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => { throw new Error("Storage unavailable"); });
    render(<AppearanceSettings />);
    fireEvent.change(screen.getByRole("combobox", { name: "Appearance" }), { target: { value: "dark" } });
    expect(document.documentElement).toHaveAttribute("data-theme", "dark");
    save.mockRestore();
  });
});
