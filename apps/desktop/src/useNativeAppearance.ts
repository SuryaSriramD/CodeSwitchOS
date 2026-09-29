import { useEffect, useState } from "react";
import { isTauri } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { getAppearanceSnapshot, subscribeAppearance } from "./appearance";

export function useNativeAppearance(enabled: boolean) {
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    if (!enabled || !isTauri()) return;
    let disposed = false, generation = 0;
    let tail = Promise.resolve();
    const sync = () => {
      const current = ++generation;
      const appearance = getAppearanceSnapshot();
      tail = tail.catch(() => {}).then(async () => {
        if (disposed || current !== generation) return;
        const window = getCurrentWindow();
        await window.setTheme(appearance.preference === "system" ? null : appearance.resolved);
        if (disposed || current !== generation) return;
        await window.setBackgroundColor(appearance.resolved === "dark" ? "#303030" : "#f5f5f5");
        if (!disposed && current === generation) setError(null);
      }).catch(() => {
        if (!disposed && current === generation) setError("The workspace theme changed, but the window appearance could not update. Reopen the app to try again.");
      });
    };
    const unsubscribe = subscribeAppearance(sync);
    sync();
    return () => { disposed = true; generation++; unsubscribe(); };
  }, [enabled]);
  return error;
}
