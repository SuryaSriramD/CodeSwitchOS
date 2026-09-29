import { StrictMode } from "react";
import { act, cleanup, render, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { StartupStatus } from "@codeswitchos/shared";
import { OfflineBackupOwner, offlineOwner } from "./offline-backup-owner";
import { choice, deferred, fixture, maintenance } from "./offline-backup-test-fixtures";
import { createStartupModeReader, type StartupMode } from "./startup-mode";
import { useAutomaticWorkspaceStartup } from "./useAutomaticWorkspaceStartup";

afterEach(cleanup);

function Harness({ owner, mode = "automatic", onOpen }: {
  owner: OfflineBackupOwner; mode?: StartupMode; onOpen: () => Promise<unknown> | void;
}) {
  const state = useAutomaticWorkspaceStartup({ owner, mode, onOpen });
  return <output>{state}</output>;
}

describe("automatic workspace startup", () => {
  it("waits for an authenticated cold choice, then opens exactly once under StrictMode and remount", async () => {
    const f = fixture(), owner = offlineOwner(f.api), pending = deferred<StartupStatus>();
    f.api.retryStartup = vi.fn(() => pending.promise);
    const onOpen = vi.fn(() => owner.startupAction("open"));
    const mounted = render(<StrictMode><Harness owner={owner} onOpen={onOpen} /></StrictMode>);
    expect(onOpen).not.toHaveBeenCalled();
    act(() => { owner.adoptStartup(choice()); });
    await waitFor(() => expect(f.api.retryStartup).toHaveBeenCalledOnce());
    mounted.unmount();
    render(<StrictMode><Harness owner={offlineOwner(f.api)} onOpen={onOpen} /></StrictMode>);
    expect(onOpen).toHaveBeenCalledOnce();
    await act(async () => pending.resolve({ phase: "ready", attempt: 1, error: null }));
    expect(f.api.retryStartup).toHaveBeenCalledOnce();
    expect(f.api.enterOfflineBackup).not.toHaveBeenCalled();
  });

  it("never repeats an uncertain open after a fresh choice observation or remount", async () => {
    const f = fixture(), owner = offlineOwner(f.api);
    owner.adoptStartup(choice());
    f.api.retryStartup = vi.fn().mockRejectedValue(new Error("reply lost"));
    const onOpen = vi.fn(() => owner.startupAction("open"));
    const mounted = render(<Harness owner={owner} onOpen={onOpen} />);
    await waitFor(() => expect(owner.error).toMatch(/not confirmed/));
    mounted.unmount();
    owner.adoptStartup(choice());
    render(<Harness owner={owner} onOpen={onOpen} />);
    expect(onOpen).toHaveBeenCalledOnce();
    expect(f.api.retryStartup).toHaveBeenCalledOnce();
  });

  it("never initializes storage on the native cold-recovery URL, including before its first status reply", async () => {
    const previous = window.location.href;
    window.history.replaceState(null, "", "/index.html?startup=recovery");
    const reader = createStartupModeReader();
    const f = fixture(), owner = offlineOwner(f.api);
    const onOpen = vi.fn(() => owner.startupAction("open"));
    try {
      const mounted = render(<StrictMode><Harness owner={owner} mode={reader()} onOpen={onOpen} /></StrictMode>);
      act(() => { owner.adoptStartup(choice()); });
      expect(onOpen).not.toHaveBeenCalled();
      act(() => { owner.adoptStartup(maintenance()); });
      mounted.unmount();
      render(<StrictMode><Harness owner={owner} mode={reader()} onOpen={onOpen} /></StrictMode>);
      expect(f.api.retryStartup).not.toHaveBeenCalled();
      expect(f.api.enterOfflineBackup).not.toHaveBeenCalled();
    } finally { window.history.replaceState(null, "", previous); }
  });

  it("leaves recovery mode manual even if mode changes during the same API lifetime", () => {
    const f = fixture(), owner = offlineOwner(f.api); owner.adoptStartup(choice());
    const onOpen = vi.fn();
    const mounted = render(<Harness owner={owner} mode="recovery" onOpen={onOpen} />);
    mounted.rerender(<Harness owner={owner} mode="automatic" onOpen={onOpen} />);
    expect(onOpen).not.toHaveBeenCalled();
  });

  it.each(["maintenance", "failed", "starting", "ready"] as const)("does not open from %s", phase => {
    const f = fixture(), owner = offlineOwner(f.api);
    owner.adoptStartup(phase === "maintenance" ? maintenance() : { phase, attempt: 1, error: phase === "failed" ? "Failed" : null });
    const onOpen = vi.fn(); render(<Harness owner={owner} onOpen={onOpen} />);
    expect(onOpen).not.toHaveBeenCalled();
  });

  it("does not auto-open after leaving maintenance", () => {
    const f = fixture(), owner = offlineOwner(f.api); owner.adoptStartup(maintenance());
    const onOpen = vi.fn(); render(<Harness owner={owner} onOpen={onOpen} />);
    act(() => { owner.adoptStartup(choice()); });
    expect(onOpen).not.toHaveBeenCalled();
  });

  it("does not race a pending offline entry or open after its lost reply", async () => {
    const f = fixture(), owner = offlineOwner(f.api), pending = deferred<StartupStatus>();
    owner.adoptStartup(choice()); f.api.enterOfflineBackup = vi.fn(() => pending.promise);
    const entering = owner.startupAction("enter");
    const onOpen = vi.fn(); render(<Harness owner={owner} onOpen={onOpen} />);
    expect(onOpen).not.toHaveBeenCalled();
    await act(async () => { pending.reject(new Error("lost")); await entering; });
    act(() => { owner.adoptStartup(choice()); });
    expect(onOpen).not.toHaveBeenCalled();
    expect(f.api.retryStartup).not.toHaveBeenCalled();
  });

  it("requires manual action after unknown startup status even when a later read succeeds", () => {
    const f = fixture(), owner = offlineOwner(f.api); owner.error = "Status unavailable";
    const onOpen = vi.fn(); render(<Harness owner={owner} onOpen={onOpen} />);
    act(() => { owner.adoptStartup(choice()); });
    expect(onOpen).not.toHaveBeenCalled();
  });

  it("waits for an in-flight status read rather than using its retained choice", async () => {
    const f = fixture(), owner = offlineOwner(f.api), pending = deferred<StartupStatus>();
    owner.adoptStartup(choice()); f.api.getStartupStatus = vi.fn(() => pending.promise);
    const reading = owner.readStartup();
    const onOpen = vi.fn(); render(<Harness owner={owner} onOpen={onOpen} />);
    expect(onOpen).not.toHaveBeenCalled();
    await act(async () => { pending.resolve(maintenance()); await reading; });
    expect(onOpen).not.toHaveBeenCalled();
  });

  it("does not transfer an old API completion to a replacement API", async () => {
    const first = fixture(), oldOwner = offlineOwner(first.api), pending = deferred<void>();
    oldOwner.adoptStartup(choice());
    const oldOpen = vi.fn(() => pending.promise);
    const mounted = render(<Harness owner={oldOwner} onOpen={oldOpen} />);
    expect(oldOpen).toHaveBeenCalledOnce();
    const next = fixture(), nextOwner = offlineOwner(next.api); nextOwner.adoptStartup(choice());
    const nextOpen = vi.fn(); mounted.rerender(<Harness owner={nextOwner} onOpen={nextOpen} />);
    await act(async () => pending.resolve());
    expect(nextOpen).toHaveBeenCalledOnce();
    mounted.rerender(<Harness owner={nextOwner} onOpen={nextOpen} />);
    expect(nextOpen).toHaveBeenCalledOnce();
  });

  it("keeps browser preview inert", () => {
    const f = fixture();
    const owner = offlineOwner({ ...f.api, transport: "browser-preview" }); owner.adoptStartup(choice());
    const onOpen = vi.fn(); render(<Harness owner={owner} onOpen={onOpen} />);
    expect(onOpen).not.toHaveBeenCalled();
    expect(f.api.retryStartup).not.toHaveBeenCalled();
  });
});
