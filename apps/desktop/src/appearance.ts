export type AppearancePreference = "system" | "light" | "dark";
export type ResolvedAppearance = "light" | "dark";
export interface AppearanceSnapshot { preference: AppearancePreference; resolved: ResolvedAppearance; }
const key = "codeswitch.appearance.v1";
const listeners = new Set<() => void>();
let snapshot: AppearanceSnapshot = { preference: "system", resolved: "light" };
let initialized = false;
let media: MediaQueryList | undefined;

function preference(value: unknown): AppearancePreference {
  return value === "light" || value === "dark" ? value : "system";
}
function readPreference() {
  try { return preference(localStorage.getItem(key)); } catch { return "system" as const; }
}
function apply(value: AppearancePreference) {
  const resolved = value === "system" ? media?.matches ? "dark" : "light" : value;
  const changed = snapshot.preference !== value || snapshot.resolved !== resolved;
  if (changed) snapshot = { preference: value, resolved };
  const root = document.documentElement;
  const paletteChanged = root.dataset.theme !== resolved;
  // Commit the palette atomically. A background WKWebView can pause transition
  // timelines indefinitely, leaving old button colors against a new surface.
  // Flush synchronously rather than waiting for a frame that may never arrive.
  if (paletteChanged) {
    root.dataset.appearanceChanging = "true";
    void root.offsetWidth;
  }
  try {
    root.dataset.appearance = value;
    root.dataset.theme = resolved;
    root.style.colorScheme = resolved;
    if (paletteChanged) void root.offsetWidth;
  } finally {
    if (paletteChanged) delete root.dataset.appearanceChanging;
  }
  document.querySelector('meta[name="theme-color"]')?.setAttribute("content", resolved === "dark" ? "#303030" : "#f5f5f5");
  if (changed) {
    listeners.forEach(listener => listener());
    window.dispatchEvent(new CustomEvent("codeswitch:appearance-change", { detail: snapshot }));
  }
}
function systemChanged() { apply(snapshot.preference); }
function storageChanged(event: StorageEvent) {
  if (event.key === key || event.key === null) apply(event.key === null ? readPreference() : preference(event.newValue));
}

/** One application-lifetime store; changing appearance never remounts workspace owners. */
export function initializeAppearance() {
  if (initialized || typeof window === "undefined") return;
  initialized = true;
  media = typeof window.matchMedia === "function" ? window.matchMedia("(prefers-color-scheme: dark)") : undefined;
  media?.addEventListener("change", systemChanged);
  window.addEventListener("storage", storageChanged);
  apply(readPreference());
}
export function getAppearanceSnapshot(): AppearanceSnapshot { initializeAppearance(); return snapshot; }
export function subscribeAppearance(listener: () => void) {
  initializeAppearance(); listeners.add(listener);
  return () => { listeners.delete(listener); };
}
export function setAppearancePreference(value: AppearancePreference) {
  initializeAppearance();
  const next = preference(value);
  try { localStorage.setItem(key, next); } catch { /* Appearance still works for this session. */ }
  apply(next);
}
if (import.meta.hot) import.meta.hot.dispose(() => {
  media?.removeEventListener("change", systemChanged);
  window.removeEventListener("storage", storageChanged);
  listeners.clear();
});
