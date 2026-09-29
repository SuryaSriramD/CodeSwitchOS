import { useEffect, useMemo, useSyncExternalStore } from "react";
import { ArrowLeft, ArrowUpRight, Bot, Check, Circle, Code2, FileCode2, Folder, Play, RefreshCw, Square, Terminal } from "lucide-react";
import type { CodexDemoApi, CodexDemoPhase } from "./codex-demo-api";
import { codexDemoOwner, codexDemoRunning } from "./codex-demo-owner";
import "./CodexDemo.css";

const phaseLabel: Record<CodexDemoPhase, string> = { preparing: "Preparing sample project", running: "Codex is working",
  completed: "Run completed", failed: "Run failed", stopping: "Stopping…", stopped: "Run stopped", interrupted: "Run needs attention" };
const task = "Implement the All / Open / Done task filter. Preserve the task data and ordering, keep the existing interface, and run the six supplied checks.";

export function CodexDemo({ api, active = true, onBack }: { api: CodexDemoApi; active?: boolean; onBack: () => void }) {
  const owner = useMemo(() => codexDemoOwner(api), [api]);
  const { value, busy, error, uncertain } = useSyncExternalStore(owner.subscribe, owner.snapshot, owner.snapshot);
  const run = value?.run;
  const running = codexDemoRunning(value);
  useEffect(() => {
    if (!active) return;
    void owner.refresh();
  }, [owner, active]);
  useEffect(() => {
    if (!active || (!running && !uncertain)) return;
    // Poll only status; this never starts or repeats model work.
    const timer = window.setInterval(() => { void owner.refresh(); }, 1500);
    return () => window.clearInterval(timer);
  }, [owner, active, running, uncertain]);
  const ready = !!value?.runtimeAvailable && value.signedIn && !run && !busy && !uncertain;
  return <section className="codex-demo" aria-label="Live Codex demo">
    <header className="cd-heading"><div><button className="cd-back" onClick={onBack}><ArrowLeft size={15} />Back to conversation</button>
      <div className="cd-title"><span className="cd-logo"><Code2 size={24} /></span><div><h1>A small task. Real code.</h1><p>Try a single Codex turn in a fresh sample project.</p></div></div>
    </div><span className="cd-badge">Local demo · Codex</span></header>

    <div className="cd-layout"><div className="cd-main">
      <section className="cd-task" aria-label="Demo task"><div className="cd-task-label"><span>You</span><span>Prepared task</span></div><p>{task}</p></section>
      <div className="cd-project"><Folder size={16} /><div><strong>Fieldnotes task board</strong><span>{run?.directory ?? "A fresh copy is created when you start."}</span></div></div>
      {!run && <section className="cd-empty"><Bot size={30} strokeWidth={1.4} /><h2>Watch Codex fix a missing feature</h2>
        <p>The sample board already has filter buttons. Codex will implement their behavior and report the test result.</p>
        <ol><li><span>1</span>Read the sample project</li><li><span>2</span>Implement the task filter</li><li><span>3</span>Run checks and review the diff</li></ol>
      </section>}
      {run && <section className="cd-activity" aria-label="Codex activity"><h2><span className={running ? "cd-live-dot" : "cd-dot"} />{phaseLabel[run.phase]}</h2>
        <div className="cd-events" role="log" aria-label="Demo progress" aria-live="polite" aria-relevant="additions">
          {run.events.map(event => <article key={event.sequence} className={`cd-event cd-event-${event.kind}`}>
            <span className="cd-event-icon">{event.kind === "command" ? <Terminal size={16} /> : event.kind === "file" ? <FileCode2 size={16} /> : event.kind === "message" ? <Bot size={16} /> : <Circle size={12} />}</span>
            <div><span className="cd-event-label">{event.kind === "message" ? "Codex" : event.kind === "command" ? "Command reported by Codex" : event.kind === "file" ? "File update reported by Codex" : "Demo status"}</span><pre>{event.text}</pre></div>
          </article>)}
        </div>
      </section>}
      {(error || value?.error || run?.error) && <div className="cd-error" role="alert">{error || run?.error || value?.error}</div>}
      {run?.check && <section className="cd-check" aria-label="Tests reported by Codex"><h2>{run.check.success ? <Check size={17} /> : <Circle size={17} />}Tests reported by Codex</h2>
        <p>{run.check.success ? "The reported test command passed." : "The reported test command failed."} Tests run inside Codex’s sandbox.</p><pre>{run.check.output}</pre></section>}
      {run?.diff !== null && run?.diff !== undefined && <section className="cd-diff" aria-label="Demo changes"><h2><FileCode2 size={17} />Changes in the sample project</h2>
        {run.diff ? <pre>{run.diff.split("\n").map((line, index) => <span key={index} className={line.startsWith("+") && !line.startsWith("+++") ? "cd-add" : line.startsWith("-") && !line.startsWith("---") ? "cd-remove" : ""}>{line}{"\n"}</span>)}</pre> : <p>No tracked changes were observed.</p>}</section>}
    </div><aside className="cd-details" aria-label="Demo details">
      <section><h2>Connection</h2><div className="cd-connection"><span className={value?.signedIn ? "cd-connected" : "cd-dot"} /><strong>{!value ? "Checking Codex…" : !value.runtimeAvailable ? "Codex unavailable" : value.signedIn ? "Signed in with ChatGPT" : "Sign in to Codex"}</strong></div>
        <p>{value?.runtimeVersion ? `Installed runtime: ${value.runtimeVersion}` : "Uses the official Codex installation on this Mac."}</p>
        {value?.runtimeAvailable && !value.signedIn && <p>Run <code>codex login</code> in Terminal, then refresh.</p>}
        <button className="cd-refresh" disabled={busy} onClick={() => void owner.refresh()}><RefreshCw size={14} />Refresh demo</button>
      </section>
      <section><h2>This demo</h2><dl><div><dt>Agent</dt><dd>One Codex session</dd></div><div><dt>Project</dt><dd>Disposable sample</dd></div><div><dt>Edits</dt><dd>Codex workspace sandbox</dd></div><div><dt>Run limit</dt><dd>10 minutes</dd></div></dl>
        <p>The task uses your Codex allowance. Credentials stay with Codex. Only the sample project is supplied as the task.</p>
        <p>CodeSwitchOS records this demo’s output locally. It does not add the run to your project conversations.</p>
      </section>
      {run?.usage && <section aria-label="Reported token usage"><h2>Reported token usage</h2><dl><div><dt>Input</dt><dd>{run.usage.inputTokens.toLocaleString()}</dd></div><div><dt>Cached input</dt><dd>{run.usage.cachedInputTokens.toLocaleString()}</dd></div><div><dt>Output</dt><dd>{run.usage.outputTokens.toLocaleString()}</dd></div></dl></section>}
      <a className="cd-doc-link" href="https://learn.chatgpt.com/docs/non-interactive-mode" target="_blank" rel="noreferrer">How Codex runs tasks<ArrowUpRight size={13} /></a>
    </aside></div>
    <footer className="cd-footer"><p>{uncertain ? "Start outcome is unknown. Refresh to recover the original run." : run ? "This run is retained for review. Refresh never repeats the task." : "Starts a real Codex request using the existing ChatGPT login."}</p>
      {running ? <button className="button secondary" disabled={busy || run?.phase === "stopping"} onClick={() => void owner.stop()}><Square size={15} />Stop demo</button>
        : !run ? <button className="button primary" disabled={!ready} onClick={() => void owner.start()}><Play size={15} />{busy ? "Starting…" : "Run demo with Codex"}</button>
          : <button className="button secondary" onClick={onBack}>Back to conversation<ArrowUpRight size={15} /></button>}
    </footer>
  </section>;
}
