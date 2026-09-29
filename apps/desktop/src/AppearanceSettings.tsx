import { useSyncExternalStore } from "react";
import { getAppearanceSnapshot, setAppearancePreference, subscribeAppearance, type AppearancePreference } from "./appearance";

export function AppearanceSettings({ nativeError }: { nativeError?: string | null }) {
  const appearance = useSyncExternalStore(subscribeAppearance, getAppearanceSnapshot, getAppearanceSnapshot);
  return <section className="appearance-settings" aria-labelledby="appearance-heading">
    <h3 id="appearance-heading">Appearance</h3>
    <p>Choose a look for your workspace, menus and default editor theme.</p>
    <label className="appearance-choice"><span>Theme</span>
      <select aria-label="Appearance" value={appearance.preference} onChange={event => setAppearancePreference(event.target.value as AppearancePreference)}>
        <option value="system">System</option><option value="light">Light</option><option value="dark">Dark</option>
      </select>
    </label>
    {appearance.preference === "system" && <p className="appearance-following">Following system appearance · {appearance.resolved === "dark" ? "Dark" : "Light"}</p>}
    {nativeError && <p role="status">{nativeError}</p>}
  </section>;
}
