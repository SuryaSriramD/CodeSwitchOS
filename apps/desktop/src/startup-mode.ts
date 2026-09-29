export type StartupMode = "automatic" | "recovery";

const recoveryKey = "codeswitchos.startup.recovery";

export function startupModeFromSearch(search: string): StartupMode {
  return new URLSearchParams(search).getAll("startup").includes("recovery") ? "recovery" : "automatic";
}

/** A reader represents one renderer launch and retains its consumed choice. */
export function createStartupModeReader(): () => StartupMode {
  let launchMode: StartupMode | undefined;
  return () => {
    if (launchMode) return launchMode;
    let mode: StartupMode = "automatic";
    if (typeof window !== "undefined") {
      mode = startupModeFromSearch(window.location.search);
      try {
        const requested = window.localStorage.getItem(recoveryKey);
        if (requested === "1") mode = "recovery";
        if (requested !== null) window.localStorage.removeItem(recoveryKey);
      } catch {
        // Storage preferences must not prevent ordinary startup.
      }
    }
    launchMode = mode;
    return mode;
  };
}

/** Consume the next-launch preference once, including across React remounts. */
export const consumeStartupMode = createStartupModeReader();

/** The caller explains that the user must quit and reopen the native app. */
export function requestRecoveryOnNextLaunch(): boolean {
  if (typeof window === "undefined") return false;
  try {
    window.localStorage.setItem(recoveryKey, "1");
    return true;
  } catch {
    return false;
  }
}
