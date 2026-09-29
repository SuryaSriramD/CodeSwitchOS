import { fireEvent, render, screen, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { CommitGraph } from "./CommitGraph";
import type { GitHistoryCommit } from "./types";

const id = (letter: string) => letter.repeat(40);
const commits: GitHistoryCommit[] = [
  { id: id("a"), parents: [id("b"), id("c"), id("d")], subject: "Merge completed feature work", author: "Alex Developer", authoredAt: "2026-09-26T09:30:00Z", refs: ["HEAD -> main", "origin/main", "tag: v1.2.3"] },
  { id: id("b"), parents: [id("d")], subject: "Keep existing editor drafts", author: "Sam Developer", authoredAt: "2026-09-25T09:30:00Z", refs: [] },
  { id: id("c"), parents: [id("d")], subject: "Add a source control sidebar", author: "Alex Developer", authoredAt: "2026-09-24T09:30:00Z", refs: ["feature/source-control"] },
  { id: id("d"), parents: [], subject: "Create application", author: "Sam Developer", authoredAt: "2026-09-23T09:30:00Z", refs: [] },
];

const historyButtons = () => within(screen.getByRole("list", { name: "Commit history" })).getAllByRole("button");

describe("Commit graph", () => {
  it("selects the exact immutable commit and exposes its selected state", () => {
    const select = vi.fn();
    const { rerender } = render(<CommitGraph commits={commits} onSelect={select} />);
    const buttons = historyButtons();
    fireEvent.click(buttons[2]);
    expect(select).toHaveBeenCalledExactlyOnceWith(commits[2]);
    rerender(<CommitGraph commits={commits} onSelect={select} selectedId={commits[2].id} />);
    expect(historyButtons()[2]).toHaveAttribute("aria-pressed", "true");
    expect(historyButtons().filter(button => button.getAttribute("aria-pressed") === "true")).toHaveLength(1);
  });

  it("moves a single keyboard tab stop without changing the selected commit", () => {
    const select = vi.fn();
    render(<CommitGraph commits={commits} selectedId={commits[1].id} onSelect={select} />);
    const buttons = historyButtons();
    expect(buttons.map(button => button.tabIndex)).toEqual([-1, 0, -1, -1]);
    buttons[1].focus();

    for (const [key, index] of [["ArrowDown", 2], ["ArrowUp", 1], ["Home", 0], ["ArrowUp", 0], ["End", 3], ["ArrowDown", 3]] as const) {
      fireEvent.keyDown(document.activeElement!, { key });
      expect(buttons[index]).toHaveFocus();
      expect(buttons[index]).toHaveAttribute("tabindex", "0");
      expect(buttons.filter(button => button.tabIndex === 0)).toHaveLength(1);
    }
    expect(select).not.toHaveBeenCalled();
    expect(buttons[1]).toHaveAttribute("aria-pressed", "true");
    fireEvent.click(buttons[3]);
    expect(select).toHaveBeenCalledWith(commits[3]);
  });

  it("keeps branch and tag names readable and identifies the current checkout", () => {
    render(<CommitGraph commits={commits} compact />);
    expect(screen.getByTitle("Current checkout · HEAD -> main")).toHaveTextContent("main");
    expect(screen.getByTitle("origin/main")).toHaveTextContent("origin/main");
    expect(screen.getByTitle("tag: v1.2.3")).toHaveTextContent("v1.2.3");
    expect(screen.getByTitle("feature/source-control")).toHaveTextContent("feature/source-control");
    expect(historyButtons()[0]).toHaveAccessibleName(/Merge completed feature work.*current checkout/);
  });

  it("uses 48-pixel rows and one gutter width for every commit, including narrow roots", () => {
    const { container } = render(<CommitGraph commits={commits} />);
    const graphs = [...container.querySelectorAll<SVGSVGElement>("svg.commit-graph-lines")];
    expect(graphs).toHaveLength(commits.length);
    expect(new Set(graphs.map(graph => graph.getAttribute("width")))).toEqual(new Set(["56"]));
    graphs.forEach(graph => {
      expect(graph).toHaveAttribute("height", "48");
      expect(graph).toHaveAttribute("aria-hidden", "true");
      graph.querySelectorAll("circle").forEach(node => {
        expect(node).toHaveAttribute("cy", "24");
        expect(Number(node.getAttribute("cx"))).toBeLessThan(Number(graph.getAttribute("width")));
      });
    });
  });

  it("preserves full subjects, authors and commit IDs in tooltips when text is truncated", () => {
    const subject = "Preserve every existing editor buffer while switching between several independently running working copies and conversations";
    const commit = { ...commits[0], subject };
    render(<CommitGraph commits={[commit]} compact />);
    expect(screen.getByTitle(subject)).toHaveTextContent(subject);
    expect(screen.getByTitle(commit.author)).toHaveTextContent(commit.author);
    expect(screen.getByTitle(commit.id)).toHaveTextContent(commit.id.slice(0, 8));
    expect(historyButtons()[0]).toHaveAccessibleName(new RegExp(subject));
  });

  it("blocks selection while loading and supports an empty history", () => {
    const select = vi.fn();
    const { rerender } = render(<CommitGraph commits={commits} onSelect={select} disabled />);
    historyButtons().forEach(button => expect(button).toBeDisabled());
    fireEvent.click(historyButtons()[0]);
    expect(select).not.toHaveBeenCalled();
    rerender(<CommitGraph commits={[]} onSelect={select} />);
    expect(within(screen.getByRole("list", { name: "Commit history" })).queryAllByRole("button")).toEqual([]);
  });
});
