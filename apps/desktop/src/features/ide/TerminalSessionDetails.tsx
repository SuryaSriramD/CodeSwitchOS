import type { IdeTerminal } from "./api";

/** The process result belongs to the shell; PTY prose never establishes a command/check outcome. */
export function TerminalSessionDetails({ session }: { session: IdeTerminal }) {
  const observed = session.observation;
  const outcome = observed?.signal ? `Shell ended by signal: ${observed.signal}`
    : observed?.exitCode !== null && observed?.exitCode !== undefined ? `Shell exit code: ${observed.exitCode}`
      : session.phase === "unknown" ? "Shell outcome unknown"
        : session.phase === "exited" ? "Shell exit status unavailable" : `Shell session ${session.phase}`;
  const timestamp = (value: number) => <time dateTime={new Date(value).toISOString()}>{new Date(value).toLocaleString()}</time>;
  return <section className="ide-terminal-observation" aria-label="Shell session observation">
    <p role="status">{outcome}{session.phase === "unknown" && " · Process ownership unresolved"}{observed?.durationMs !== null && observed?.durationMs !== undefined && ` · Observed duration: ${(observed.durationMs / 1000).toFixed(2)} s`}</p>
    {session.evidence && <p>Process evidence: {session.evidence.persistence}{session.evidence.pendingObservations > 0 && ` · ${session.evidence.pendingObservations} observations pending`} · Request {session.evidence.requestId} · Run {session.evidence.processRunId}</p>}
    {session.evidence?.detail && <p role="status">{session.evidence.detail}</p>}
    <details><summary>Session timing and coverage</summary>
      {observed ? <dl><dt>Started</dt><dd>{timestamp(observed.startedAtMs)}</dd><dt>Ended</dt><dd>{observed.endedAtMs === null ? "Not observed" : timestamp(observed.endedAtMs)}</dd></dl>
        : <p>Shell-session timing is unavailable.</p>}
      <p>Partial, unstructured PTY output. Individual command boundaries and check results are not recorded by this shell session.</p>
    </details>
  </section>;
}
