import { act, renderHook, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { setAppearancePreference } from "./appearance";
import { useNativeAppearance } from "./useNativeAppearance";
const native = vi.hoisted(() => ({ setTheme: vi.fn(), setBackgroundColor: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ isTauri: () => true }));
vi.mock("@tauri-apps/api/window", () => ({ getCurrentWindow: () => native }));
beforeEach(() => {
  native.setTheme.mockReset().mockResolvedValue(undefined);
  native.setBackgroundColor.mockReset().mockResolvedValue(undefined);
  setAppearancePreference("light");
});
describe("native appearance", () => {
  it("serializes rapid changes and leaves the window on the latest preference", async () => {
    let release!: () => void;
    native.setTheme.mockImplementationOnce(() => new Promise<void>(resolve => { release = resolve; }));
    renderHook(() => useNativeAppearance(true));
    await waitFor(() => expect(native.setTheme).toHaveBeenCalledWith("light"));
    act(() => { setAppearancePreference("system"); setAppearancePreference("dark"); });
    await act(async () => { release(); });
    await waitFor(() => expect(native.setBackgroundColor).toHaveBeenLastCalledWith("#303030"));
    expect(native.setTheme.mock.calls.map(call => call[0])).toEqual(["light", "dark"]);
    expect(native.setBackgroundColor).toHaveBeenCalledTimes(1);
  });
  it("reports a window update failure while retaining the workspace appearance", async () => {
    native.setTheme.mockRejectedValueOnce(new Error("Window unavailable"));
    const { result } = renderHook(() => useNativeAppearance(true));
    await waitFor(() => expect(result.current).toContain("window appearance could not update"));
    expect(document.documentElement).toHaveAttribute("data-theme", "light");
    act(() => setAppearancePreference("dark"));
    await waitFor(() => expect(result.current).toBeNull());
  });
});
