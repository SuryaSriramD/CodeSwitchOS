/** Geometry shared by the compact and full Git history views. */
export const HISTORY_GRAPH_ROW_HEIGHT = 48;
export const HISTORY_GRAPH_LANE_WIDTH = 16;
export const HISTORY_GRAPH_PADDING = 12;

export type HistoryGraphCommit = { id: string; parents: readonly string[] };
export type HistoryGraphSegment = {
  kind: "incoming" | "outgoing" | "through";
  fromLane: number;
  toLane: number;
  color: number;
  /** The ancestor this line is travelling towards, independent of its lane. */
  target: string;
  path: string;
};
export type HistoryGraphRow = {
  lane: number;
  color: number;
  /** Number of lanes occupied at either boundary or by this row's node. */
  width: number;
  segments: HistoryGraphSegment[];
};

type Lane = { target: string; color: number };

export const historyGraphX = (lane: number) => HISTORY_GRAPH_PADDING + lane * HISTORY_GRAPH_LANE_WIDTH;
export const historyGraphWidth = (lanes: number) => HISTORY_GRAPH_PADDING * 2 + Math.max(0, lanes - 1) * HISTORY_GRAPH_LANE_WIDTH;

function segment(kind: HistoryGraphSegment["kind"], fromLane: number, toLane: number, color: number, target: string): HistoryGraphSegment {
  const fromX = historyGraphX(fromLane);
  const toX = historyGraphX(toLane);
  const middle = HISTORY_GRAPH_ROW_HEIGHT / 2;
  const bend = middle + HISTORY_GRAPH_ROW_HEIGHT / 4;
  const start = `M ${fromX} ${kind === "outgoing" ? middle : 0}`;
  let path: string;
  if (kind === "incoming") {
    path = `${start} V ${middle}`;
  } else if (fromLane === toLane) {
    path = `${start} V ${HISTORY_GRAPH_ROW_HEIGHT}`;
  } else {
    // Keep the upper half in its incoming lane. Collapse and branch only below
    // the node, so a passing ancestor never cuts through the current commit.
    path = `${start}${kind === "through" ? ` V ${middle}` : ""} C ${fromX} ${bend}, ${toX} ${bend}, ${toX} ${HISTORY_GRAPH_ROW_HEIGHT}`;
  }
  return { kind, fromLane, toLane, color, target, path };
}

/**
 * Lay out a newest-first, child-before-parent history in one forward pass.
 *
 * A lane represents a pending ancestor, not the current row number. Lane
 * identities and colors survive intervening commits and change positions only
 * at row boundaries. Parents outside the loaded page retain real downward
 * stubs; appending that page never changes geometry already shown.
 */
export function buildHistoryGraph(commits: readonly HistoryGraphCommit[]): HistoryGraphRow[] {
  let active: Lane[] = [];
  let nextColor = 0;

  return commits.map(commit => {
    const incomingLane = active.findIndex(lane => lane.target === commit.id);
    const lane = incomingLane < 0 ? active.length : incomingLane;
    const color = incomingLane < 0 ? nextColor++ : active[incomingLane].color;
    const before = active;
    const after = before.filter(entry => entry.target !== commit.id);
    const parents = [...new Set(commit.parents)];
    let insertAt = Math.min(lane, after.length);
    const outgoing: { parent: string; color: number }[] = [];

    parents.forEach((parent, index) => {
      const existing = after.find(entry => entry.target === parent);
      if (existing) {
        // A first-parent join closes this branch. Additional parents use the
        // existing ancestor's branch color, including an already-open merge.
        outgoing.push({ parent, color: index === 0 ? color : existing.color });
      } else {
        const parentColor = index === 0 ? color : nextColor++;
        after.splice(insertAt++, 0, { target: parent, color: parentColor });
        outgoing.push({ parent, color: parentColor });
      }
    });

    const segments: HistoryGraphSegment[] = [];
    before.forEach((entry, fromLane) => {
      if (entry.target === commit.id) {
        segments.push(segment("incoming", fromLane, lane, color, commit.id));
      } else {
        segments.push(segment("through", fromLane, after.findIndex(next => next.target === entry.target), entry.color, entry.target));
      }
    });
    outgoing.forEach(edge => {
      segments.push(segment("outgoing", lane, after.findIndex(entry => entry.target === edge.parent), edge.color, edge.parent));
    });
    active = after;
    return { lane, color, width: Math.max(lane + 1, before.length, after.length), segments };
  });
}
