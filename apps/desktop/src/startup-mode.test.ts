import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createStartupModeReader, requestRecoveryOnNextLaunch, startupModeFromSearch } from "./startup-mode";

beforeEach(() => {
  window.localStorage.clear();
  window.history.replaceState(null, "", "/");
});
afterEach(() => {
  vi.restoreAllMocks();
  window.localStorage.clear();
  window.history.replaceState(null, "", "/");
});

describe("startup preference", () => {
  it("defaults to automatic opening and requires the exact recovery query", () => {
    const consumeStartupMode = createStartupModeReader();
    expect(startupModeFromSearch("")).toBe("automatic");
    expect(startupModeFromSearch("?startup=other&recovery=1")).toBe("automatic");
    expect(startupModeFromSearch("?startup=recovery")).toBe("recovery");
    expect(consumeStartupMode()).toBe("automatic");
  });

  it("consumes the next-launch recovery preference once and keeps it across remounts", () => {
    window.localStorage.setItem("codeswitchos.startup.recovery", "1");
    const consumeStartupMode = createStartupModeReader();
    expect(consumeStartupMode()).toBe("recovery");
    expect(window.localStorage.getItem("codeswitchos.startup.recovery")).toBeNull();
    expect(consumeStartupMode()).toBe("recovery");
  });

  it("queues recovery for a later launch without changing the current launch or URL", () => {
    const consumeStartupMode = createStartupModeReader();
    expect(consumeStartupMode()).toBe("automatic");
    const url = window.location.href;
    expect(requestRecoveryOnNextLaunch()).toBe(true);
    expect(window.localStorage.getItem("codeswitchos.startup.recovery")).toBe("1");
    expect(consumeStartupMode()).toBe("automatic");
    expect(window.location.href).toBe(url);
  });

  it("honors explicit recovery URL even when preference storage is inaccessible", () => {
    window.history.replaceState(null, "", "/?startup=recovery");
    vi.spyOn(Storage.prototype, "getItem").mockImplementation(() => { throw new Error("unavailable"); });
    vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => { throw new Error("unavailable"); });
    const consumeStartupMode = createStartupModeReader();
    expect(consumeStartupMode()).toBe("recovery");
    expect(requestRecoveryOnNextLaunch()).toBe(false);
  });

  it("does not block normal startup when preference storage fails", () => {
    vi.spyOn(Storage.prototype, "getItem").mockImplementation(() => { throw new Error("unavailable"); });
    const consumeStartupMode = createStartupModeReader();
    expect(consumeStartupMode()).toBe("automatic");
  });
});
