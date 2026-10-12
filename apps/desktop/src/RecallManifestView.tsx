import type { RecallManifest } from "./recall";
export function RecallManifestView({ manifest }: { manifest: RecallManifest }) {
  return <details className="dc-recall-manifest"><summary>Prepared recall sources</summary>
    <p>{manifest.contextBytes} recall bytes; {manifest.baseInputBytes} bytes reserved for required input. Preparation alone does not confirm provider delivery.</p>
    <ol>{manifest.items.map((item, index) => <li key={`${index}:${item.sourceDigest}`}>
      <strong>Source {index + 1}: {item.disposition.kind === "sizeBudget" ? "omitted by budget" : item.disposition.kind === "duplicate" ? `duplicate of source ${item.disposition.of + 1}` : item.disposition.kind}</strong>
      {item.pinned && " · pinned"}<p>{item.contentBytes} source bytes</p>
      {item.omissions.map((omission, i) => <p key={i}>{omission}</p>)}
      <details><summary>Original source</summary><pre>{JSON.stringify({ source: item.source, provenance: item.provenance, contentDigest: item.contentDigest }, null, 2)}</pre></details>
    </li>)}</ol>
  </details>;
}
