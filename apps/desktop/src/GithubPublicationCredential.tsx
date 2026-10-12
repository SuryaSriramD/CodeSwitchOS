import { GithubPublicationConsent } from "./GithubPublicationConsent";
import { useCallback, useEffect, useState, useSyncExternalStore } from "react";
import type { CoordinatorApi, GithubPublicationCredentialApi, GithubPublicationCredentialView } from "@codeswitchos/shared";

type Snapshot = { rows: GithubPublicationCredentialView[]; pending: ReadonlySet<string>; uncertain: boolean; failure: string | null };
type Cache = { signature: unknown[]; epoch: number; serial: number; rowSerial: Map<string, number>; attempted: Set<string>; stopped: Set<string>; known: Map<string, string>; snapshot: Snapshot; listeners: Set<() => void> };
const caches = new WeakMap<CoordinatorApi, Cache>();
const signature = (api: CoordinatorApi) => { const a = api.githubPublicationCredentials; return [api.transport, a, a?.prepare, a?.submit, a?.status, a?.list, a?.stop]; };
function cacheFor(api: CoordinatorApi): Cache {
  const next = signature(api); let cache = caches.get(api);
  if (!cache) { cache = { signature: next, epoch: 0, serial: 0, rowSerial: new Map(), attempted: new Set(), stopped: new Set(), known: new Map(), snapshot: { rows: [], pending: new Set(), uncertain: false, failure: null }, listeners: new Set() }; caches.set(api, cache); }
  else if (cache.signature.some((v, i) => v !== next[i])) { cache.signature = next; cache.epoch++; cache.snapshot = { ...cache.snapshot, pending: new Set(), failure: "The native connection changed. Refresh the original setup before continuing." }; }
  return cache;
}
function update(cache: Cache, patch: Partial<Snapshot>) { cache.snapshot = { ...cache.snapshot, ...patch }; for (const fn of cache.listeners) fn(); }
const identity = (v: GithubPublicationCredentialView) => [v.original, v.connection, v.owner, v.repository].join("/");
function merge(cache: Cache, values: GithubPublicationCredentialView[], serial: number) {
  for (const v of values) {
    const known = cache.known.get(v.original);
    if ((known && known !== identity(v)) || [...cache.known].some(([original, key]) => original !== v.original && key.split("/")[1] === v.connection)) throw new Error("binding changed");
  }
  const rows = new Map(cache.snapshot.rows.map(v => [v.original, v]));
  for (const v of values) {
    cache.known.set(v.original, identity(v));
    if ((cache.rowSerial.get(v.original) ?? 0) <= serial) {
      cache.rowSerial.set(v.original, serial);
      rows.set(v.original, cache.stopped.has(v.original) ? { ...v, stopped: true, registeredInThisApp: false } : v);
    }
  }
  // Missing rows are not proof that a previously submitted attempt was unused.
  update(cache, { rows: [...rows.values()] });
}
const labels: Record<GithubPublicationCredentialView["phase"], string> = { retained: "Ready for native token entry", intentAttempted: "Saving original setup", awaitingEntry: "Waiting for token entry", promptIssued: "Native token entry opened", credentialRetained: "Token retained for this setup", nativeAttempted: "Saving token in Keychain", registrationAttempted: "Saving connection metadata", registered: "Credential saved on this Mac", recoveryRequired: "Original outcome needs inspection" };
export function GithubPublicationCredential({ api, browser }: { api: CoordinatorApi; browser: boolean }) {
  const cache = cacheFor(api);
  const subscribe = useCallback((listener: () => void) => { cache.listeners.add(listener); return () => { cache.listeners.delete(listener); }; }, [cache]);
  const getSnapshot = useCallback(() => cacheFor(api).snapshot, [api]);
  const snapshot = useSyncExternalStore(subscribe, getSnapshot);
  const [owner, setOwner] = useState(""); const [repository, setRepository] = useState("");
  const available = !browser && api.transport === "native" && api.githubPublicationCredentials !== null;
  const run = useCallback(async (key: string, work: (native: GithubPublicationCredentialApi) => Promise<GithubPublicationCredentialView[]>, isPrepare = false) => {
    const source = cacheFor(api); const native = api.githubPublicationCredentials;
    if (browser || api.transport !== "native" || !native || source.snapshot.pending.has(key)) return;
    const epoch = source.epoch; const serial = ++source.serial;
    const row = key.startsWith("status:") ? key.slice(7) : key;
    if (source.known.has(row)) source.rowSerial.set(row, serial);
    const current = () => cacheFor(api).epoch === epoch;
    update(source, { pending: new Set([...source.snapshot.pending, key]), failure: null, ...(isPrepare ? { uncertain: true } : {}) });
    try { const values = await work(native); if (!current()) return; merge(source, values, serial); if (isPrepare) update(source, { uncertain: false }); }
    catch { if (current()) update(source, { failure: isPrepare ? "The setup reply is uncertain. Refresh publication setups before starting another one." : "The original setup could not be verified. Refresh its status or stop it." }); }
    finally { if (current()) { const pending = new Set(source.snapshot.pending); pending.delete(key); update(source, { pending }); } }
  }, [api, browser]);
  const refresh = useCallback(() => { void run("list", native => native.list()); }, [run]);
  useEffect(() => { if (available) refresh(); }, [available, refresh]);
  const submit = (row: GithubPublicationCredentialView) => {
    const source = cacheFor(api); if (source.attempted.has(row.original) || row.stopped) return;
    source.attempted.add(row.original);
    void run(row.original, async native => [await native.submit(row.original)]);
  };
  const stop = (row: GithubPublicationCredentialView) => {
    const source = cacheFor(api); const native = api.githubPublicationCredentials;
    if (!available || !native) return;
    const epoch = source.epoch; source.stopped.add(row.original); source.attempted.add(row.original);
    update(source, { rows: source.snapshot.rows.map(v => v.original === row.original ? { ...v, stopped: true, registeredInThisApp: false } : v) });
    // Independent from a pending submit/status promise and persisted across remount.
    void native.stop(row.original).catch(() => { if (cacheFor(api).epoch === epoch) update(source, { failure: "Stop could not be confirmed. The original setup remains retained; refresh its status." }); });
  };
  return <section className="connection-card" aria-labelledby="github-publication-credential-title">
    <h2 id="github-publication-credential-title">GitHub publication credential</h2>
    <p>Use a separate credential for publishing. Read credentials cannot publish changes.</p>
    <p>Save a separate token for publishing a new branch and draft pull request. Project consent, exact publication approval, and release qualification are required before publishing.</p>
    {!available ? <p>Open the native desktop app to set up a publication credential.</p> : <>
      <label>Publication GitHub owner <input value={owner} onChange={e => setOwner(e.target.value)} autoComplete="off" /></label>
      <label>Publication repository <input value={repository} onChange={e => setRepository(e.target.value)} autoComplete="off" /></label>
      <button className="button secondary" disabled={!owner.trim() || !repository.trim() || snapshot.pending.has("prepare") || snapshot.uncertain} onClick={() => { void run("prepare", async native => [await native.prepare({ owner, repository })], true); }}>Review publication setup</button>
      <button className="button secondary" disabled={snapshot.pending.has("list")} onClick={refresh}>Refresh publication setups</button>
    </>}
    {snapshot.failure && <p role="alert">{snapshot.failure}</p>}
    {snapshot.uncertain && <p>Keep this setup open while its original reply is uncertain. An empty refresh does not establish that no setup was created.</p>}
    {snapshot.rows.map(row => <article key={row.original} aria-label={`GitHub setup ${row.owner}/${row.repository}`}>
      <h3>{row.owner}/{row.repository}</h3><p>{row.stopped ? "Stop requested; original native outcome remains retained" : labels[row.phase]}</p>
      <small>Setup reference: {row.original}</small>
      {available && <div className="workspace-section-actions">
        <button className="button primary" disabled={row.phase !== "retained" || row.stopped || cache.attempted.has(row.original)} onClick={() => submit(row)}>Enter publication token on this Mac</button>
        <button className="button secondary" disabled={snapshot.pending.has(`status:${row.original}`)} onClick={() => { void run(`status:${row.original}`, async native => [await native.status(row.original)]); }}>Refresh publication setup status</button>
        <button className="button secondary" onClick={() => stop(row)}>{row.stopped ? "Request Stop again" : "Stop publication setup"}</button>
      </div>}
      <GithubPublicationConsent api={api} browser={browser} setup={row} />
    </article>)}
  </section>;
}
