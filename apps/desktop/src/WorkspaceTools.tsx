import { useRef, useState } from "react";
import { Activity, ArrowUpRight, BookOpen, Database, FileCheck2, GitBranch, Layers, LockKeyhole, Network, RefreshCw, Search, ShieldCheck, X } from "lucide-react";

const groups = [
  { title: "Code & review", description: "Follow work, review changes and decide what can run.", tools: [
    { view: "project-diff", title: "Changes", detail: "Browse changed files and inspect the exact patch.", Icon: GitBranch },
    { view: "plan", title: "Plan review", detail: "Review saved assignments, approvals and project checks.", Icon: FileCheck2 },
    { view: "approvals", title: "Tool requests", detail: "Answer questions and review permission requests.", Icon: LockKeyhole },
    { view: "worker-turns", title: "Worker turns", detail: "Inspect prepared input, execution status and Stop controls.", Icon: Activity },
  ] },
  { title: "Project knowledge", description: "Understand the work and the context available to agents.", tools: [
    { view: "context", title: "Shared context", detail: "Inspect included sources and per-agent delivery state.", Icon: Layers },
    { view: "evidence", title: "Evidence", detail: "Search recorded actions, decisions and check results.", Icon: Search },
    { view: "workspace", title: "Workspace", detail: "Inspect saved assignments and observed agent activity.", Icon: Network },
    { view: "skills", title: "Skills Hub", detail: "Review and manage reusable skill packages.", Icon: BookOpen },
  ] },
  { title: "Setup & recovery", description: "Manage providers, storage and interrupted work.", tools: [
    { view: "connections", title: "Connections", detail: "Inspect Claude Code and Codex accounts and runtime readiness.", Icon: Network },
    { view: "managed-workspaces", title: "Managed workspaces", detail: "Prepare and inspect isolated working directories.", Icon: Database },
    { view: "recovery", title: "Recovery", detail: "Review saved state and recover interrupted operations.", Icon: RefreshCw },
    { view: "capabilities", title: "Capabilities", detail: "See what this build supports and what remains unavailable.", Icon: ShieldCheck },
  ] },
] as const;
export type WorkspaceToolView = typeof groups[number]["tools"][number]["view"];

export function WorkspaceTools({ onNavigate }: { onNavigate: (view: WorkspaceToolView) => void }) {
  const [query, setQuery] = useState("");
  const input = useRef<HTMLInputElement>(null);
  const search = query.trim().toLocaleLowerCase();
  const visible = groups.map(group => ({ ...group,
    tools: group.tools.filter(tool => `${tool.title} ${tool.detail} ${tool.view.replaceAll("-", " ")} ${tool.view === "connections" ? "provider providers subscriptions accounts" : ""}`.toLocaleLowerCase().includes(search)),
  })).filter(group => group.tools.length);
  const count = visible.reduce((total, group) => total + group.tools.length, 0);
  return <section className="workspace-tools" aria-label="Workspace tools directory">
    <label className="tools-search"><Search size={17} aria-hidden />
      <span className="sr-only">Find a workspace tool</span>
      <input ref={input} aria-label="Find a workspace tool" value={query} onChange={event => setQuery(event.target.value)} placeholder="Find a tool…" />
      {query && <button className="icon-button" aria-label="Clear tool search" onClick={() => { setQuery(""); input.current?.focus(); }}><X size={15} /></button>}
      <span className="tools-search-hint">{count} {count === 1 ? "tool" : "tools"}</span>
    </label>
    {visible.map(group => <section key={group.title} className="tool-group" aria-label={group.title}>
      <header><h2>{group.title}</h2><p>{group.description}</p></header>
      <div className="tool-grid">{group.tools.map(({ view, title, detail, Icon }) =>
        <button key={view} className="tool-link" onClick={() => onNavigate(view)}>
          <span className="tool-link-icon"><Icon size={20} strokeWidth={1.5} /></span>
          <span><strong>{title}</strong><small>{detail}</small></span>
          <ArrowUpRight className="tool-link-arrow" size={15} aria-hidden />
        </button>)}</div>
    </section>)}
    {!visible.length && <div className="tools-empty" role="status"><Search size={24} /><h2>No matching tools</h2><p>Try searching for changes, context, providers or recovery.</p></div>}
  </section>;
}
