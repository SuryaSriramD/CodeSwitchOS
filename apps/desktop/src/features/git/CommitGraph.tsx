import { useEffect, useMemo, useRef, useState, type CSSProperties, type KeyboardEvent } from "react";
import { GitBranch, GitCommitHorizontal, Tag, X } from "lucide-react";
import { buildHistoryGraph, historyGraphWidth, historyGraphX, HISTORY_GRAPH_ROW_HEIGHT } from "./history-graph";
import type { GitHistoryCommit } from "./types";
import "./CommitGraph.css";

const palette = ["#4988db", "#a16bce", "#23a08c", "#cd8850", "#d66c91", "#799c45"];
const color = (index: number) => palette[index % palette.length];
const dateLabel = (value: string) => {
  const date = new Date(value);
  return Number.isNaN(date.valueOf()) ? value : date.toLocaleDateString(undefined, { month: "short", day: "numeric" });
};

function CommitRefs({ refs }: { refs: string[] }) {
  return <span className="commit-graph-refs">{refs.map(ref => {
    const current = ref === "HEAD" || ref.startsWith("HEAD -> ");
    const tag = ref.startsWith("tag: ");
    const label = ref.replace(/^HEAD -> /, "").replace(/^tag: /, "");
    return <span key={ref} className={`commit-graph-ref${current ? " is-current" : ""}${tag ? " is-tag" : ""}`} title={current ? `Current checkout · ${ref}` : ref}>
      {tag ? <Tag size={10} /> : <GitBranch size={10} />}<span>{label}</span>
    </span>;
  })}</span>;
}

/** One renderer for the workbench and Source Control: real parent links, no terminal art. */
export function CommitGraph({ commits, selectedId, onSelect, disabled = false, compact = false }: {
  commits: readonly GitHistoryCommit[];
  selectedId?: string | null;
  onSelect?: (commit: GitHistoryCommit) => void;
  disabled?: boolean;
  compact?: boolean;
}) {
  const rows = useMemo(() => buildHistoryGraph(commits), [commits]);
  const buttons = useRef<(HTMLButtonElement | null)[]>([]);
  const [focusedId, setFocusedId] = useState(selectedId);
  useEffect(() => setFocusedId(selectedId), [selectedId]);
  const width = historyGraphWidth(Math.max(1, ...rows.map(row => row.width)));
  const focusIndex = Math.max(0, commits.findIndex(commit => commit.id === focusedId));
  function navigate(event: KeyboardEvent<HTMLButtonElement>, index: number) {
    const next = event.key === "ArrowDown" ? Math.min(commits.length - 1, index + 1)
      : event.key === "ArrowUp" ? Math.max(0, index - 1)
      : event.key === "Home" ? 0 : event.key === "End" ? commits.length - 1 : null;
    if (next === null) return;
    event.preventDefault();
    buttons.current[next]?.focus();
  }
  return <div className={`commit-graph${compact ? " commit-graph-compact" : ""}`} style={{ "--graph-width": `${width}px` } as CSSProperties}>
    {!compact && <div className="commit-graph-columns" aria-hidden="true"><span>Graph</span><span>Commit</span><span>Author</span><span>Commit ID</span><span>Date</span></div>}
    <ol className="commit-graph-list" aria-label="Commit history">
      {commits.map((commit, index) => {
        const row = rows[index], current = commit.refs.some(ref => ref === "HEAD" || ref.startsWith("HEAD -> "));
        return <li key={commit.id}>
          <button type="button" className="commit-graph-row" ref={element => { buttons.current[index] = element; }}
            aria-pressed={selectedId === commit.id} tabIndex={index === focusIndex ? 0 : -1} onFocus={() => setFocusedId(commit.id)}
            disabled={disabled} onClick={() => onSelect?.(commit)} onKeyDown={event => navigate(event, index)}
            aria-label={`${commit.subject || "Untitled commit"}, ${commit.id.slice(0, 8)}, ${commit.author}${current ? ", current checkout" : ""}`}>
            <svg className="commit-graph-lines" width={width} height={HISTORY_GRAPH_ROW_HEIGHT} aria-hidden="true">
              {row.segments.map((segment, i) => <path key={i} d={segment.path} stroke={color(segment.color)} />)}
              {current && <circle cx={historyGraphX(row.lane)} cy={24} r={7.5} className="commit-graph-head" stroke={color(row.color)} />}
              <circle cx={historyGraphX(row.lane)} cy={24} r={current ? 4 : 4.5} fill={commit.parents.length > 1 ? "var(--surface, #fff)" : color(row.color)} stroke={color(row.color)} />
            </svg>
            <span className="commit-graph-message"><span className="commit-graph-subject" title={commit.subject}>{commit.subject || "Untitled commit"}</span>
              {!!commit.refs.length && <CommitRefs refs={commit.refs} />}
              <span className="commit-graph-mobile-meta">{commit.author}<span>·</span>{commit.id.slice(0, 8)}<span>·</span>{dateLabel(commit.authoredAt)}</span>
            </span>
            <span className="commit-graph-author" title={commit.author}>{commit.author}</span>
            <span className="commit-graph-sha" title={commit.id}>{commit.id.slice(0, 8)}</span>
            <time className="commit-graph-date" dateTime={commit.authoredAt} title={commit.authoredAt}>{dateLabel(commit.authoredAt)}</time>
          </button>
        </li>;
      })}
    </ol>
  </div>;
}

export function CommitSummary({ commit, onClose }: { commit: GitHistoryCommit; onClose: () => void }) {
  return <section className="commit-summary" aria-label="Selected commit">
    <header><span><GitCommitHorizontal size={15} />Commit details</span><button type="button" className="commit-summary-close" aria-label="Close commit details" title="Close commit details" onClick={onClose}><X size={15} /></button></header>
    <h4>{commit.subject || "Untitled commit"}</h4>
    <CommitRefs refs={commit.refs} />
    <dl><div><dt>Author</dt><dd>{commit.author}</dd></div><div><dt>Date</dt><dd>{new Date(commit.authoredAt).toLocaleString()}</dd></div>
      <div><dt>Commit</dt><dd className="commit-summary-id">{commit.id}</dd></div>
      {!!commit.parents.length && <div><dt>{commit.parents.length > 1 ? "Parents" : "Parent"}</dt><dd className="commit-summary-id">{commit.parents.map(parent => <span key={parent} title={parent}>{parent.slice(0, 8)}</span>)}</dd></div>}
    </dl>
  </section>;
}
