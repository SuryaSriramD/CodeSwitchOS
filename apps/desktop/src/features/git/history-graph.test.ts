import { describe, expect, it } from "vitest";
import { buildHistoryGraph, historyGraphWidth, historyGraphX, type HistoryGraphCommit, type HistoryGraphRow } from "./history-graph";

const commit = (id: string, ...parents: string[]): HistoryGraphCommit => ({ id, parents });
const edges = (row: HistoryGraphRow, kind: "incoming" | "outgoing" | "through") => row.segments.filter(edge => edge.kind === kind);

/** Every bottom boundary must meet the same ancestor at the next top boundary. */
function expectContinuous(rows: HistoryGraphRow[]) {
  rows.slice(0, -1).forEach((row, index) => {
    const bottom = [...new Set(row.segments.filter(edge => edge.kind !== "incoming").map(edge => `${edge.target}:${edge.toLane}`))].sort();
    const top = rows[index + 1].segments.filter(edge => edge.kind !== "outgoing").map(edge => `${edge.target}:${edge.fromLane}`).sort();
    expect(top).toEqual(bottom);
  });
}

describe("Git history lane geometry", () => {
  it("shows only real ancestry, with no line above a tip or below a root", () => {
    const rows = buildHistoryGraph([commit("tip", "middle"), commit("middle", "root"), commit("root")]);
    expect(rows.map(row => [row.lane, row.color, row.width])).toEqual([[0, 0, 1], [0, 0, 1], [0, 0, 1]]);
    expect(edges(rows[0], "incoming")).toEqual([]);
    expect(edges(rows[0], "outgoing")[0].path).toBe("M 12 24 V 48");
    expect(edges(rows[1], "incoming")[0].path).toBe("M 12 0 V 24");
    expect(edges(rows[2], "outgoing")).toEqual([]);
    expectContinuous(rows);
  });

  it("keeps fork and join colors stable across unrelated intervening commits", () => {
    const rows = buildHistoryGraph([
      commit("merge", "main", "feature"),
      commit("main", "base"),
      commit("feature", "feature-older"),
      commit("feature-older", "base"),
      commit("base"),
    ]);
    expect(rows.map(row => [row.lane, row.color])).toEqual([[0, 0], [0, 0], [1, 1], [1, 1], [0, 0]]);
    expect(edges(rows[0], "outgoing").map(edge => [edge.toLane, edge.color])).toEqual([[0, 0], [1, 1]]);
    expect(edges(rows[1], "through")).toMatchObject([{ fromLane: 1, toLane: 1, color: 1, target: "feature" }]);
    expect(edges(rows[3], "outgoing")).toMatchObject([{ fromLane: 1, toLane: 0, color: 1, target: "base" }]);
    expect(edges(rows[3], "outgoing")[0].path).toBe("M 28 24 C 28 36, 12 36, 12 48");
    expectContinuous(rows);
  });

  it("curves passing ancestors below a terminating node and aligns the next row", () => {
    const rows = buildHistoryGraph([
      commit("merge", "root", "branch"),
      commit("root"),
      commit("branch", "older"),
      commit("older"),
    ]);
    expect(edges(rows[1], "through")).toMatchObject([{ fromLane: 1, toLane: 0, color: 1, target: "branch" }]);
    expect(edges(rows[1], "through")[0].path).toBe("M 28 0 V 24 C 28 36, 12 36, 12 48");
    expect(rows[2]).toMatchObject({ lane: 0, color: 1 });
    expectContinuous(rows);
  });

  it("starts independent tips without inventing edges, and reuses emptied space", () => {
    const rows = buildHistoryGraph([commit("tip-a", "base-a"), commit("tip-b", "base-b"), commit("base-a"), commit("base-b"), commit("separate-root")]);
    expect(rows.map(row => [row.lane, row.color])).toEqual([[0, 0], [1, 1], [0, 0], [0, 1], [0, 2]]);
    expect(edges(rows[1], "incoming")).toEqual([]);
    expect(rows[4].segments).toEqual([]);
    expectContinuous(rows);
  });

  it("merges an existing parent without duplicating its active lane", () => {
    const rows = buildHistoryGraph([
      commit("tip-a", "base"),
      commit("tip-b", "branch", "base"),
      commit("branch", "base"),
      commit("base"),
    ]);
    expect(rows[1].width).toBe(2);
    expect(edges(rows[1], "outgoing").map(edge => [edge.target, edge.toLane, edge.color])).toEqual([["branch", 1, 1], ["base", 0, 0]]);
    expectContinuous(rows);
  });

  it("keeps octopus merges and every paginated prefix stable, including off-page stubs", () => {
    const commits = [
      commit("merge", "left", "middle", "right"),
      commit("middle", "base"),
      commit("left", "base"),
      commit("right", "base"),
      commit("base", "off-page-parent"),
    ];
    const complete = buildHistoryGraph(commits);
    for (let end = 1; end <= commits.length; end++) expect(buildHistoryGraph(commits.slice(0, end))).toEqual(complete.slice(0, end));
    expect(complete[0].width).toBe(3);
    expect(edges(complete.at(-1)!, "outgoing")).toMatchObject([{ target: "off-page-parent", fromLane: 0, toLane: 0 }]);
    expectContinuous(complete);
  });

  it("deduplicates parent edges and keeps every lane within its row bounds", () => {
    const rows = buildHistoryGraph([commit("merge", "left", "left", "right"), commit("right"), commit("left")]);
    expect(edges(rows[0], "outgoing")).toHaveLength(2);
    rows.forEach(row => row.segments.forEach(edge => {
      expect(edge.fromLane).toBeGreaterThanOrEqual(0);
      expect(edge.fromLane).toBeLessThan(row.width);
      expect(edge.toLane).toBeGreaterThanOrEqual(0);
      expect(edge.toLane).toBeLessThan(row.width);
      expect(historyGraphX(edge.toLane)).toBeLessThan(historyGraphWidth(row.width));
    }));
    expectContinuous(rows);
    expect(buildHistoryGraph([])).toEqual([]);
  });
});
