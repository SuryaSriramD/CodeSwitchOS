import { fireEvent, render, screen } from "@testing-library/react";
import { expect, it } from "vitest";
import { RecallManifestView } from "./RecallManifestView";
import type { RecallManifest } from "./recall";
it("shows exact prepared omissions and preserves provider-claim uncertainty", () => {
  const source = { kind: "nativeObservation" as const, pin: { kind: "ordinaryChat" as const, conversationId: "c", commandId: "q", eventId: "e" } };
  const item = { source, sourceDigest: "a".repeat(64), contentDigest: "b".repeat(64), contentBytes: 123, pinned: false, provenance: {}, omissions: ["Provider statements remain claims."], blob: null };
  const manifest: RecallManifest = { version: 1, projectId: "p", contextBytes: 512, contextDigest: "c".repeat(64), baseInputBytes: 4096, baseInputDigest: "d".repeat(64), inputLimit: 8192, lifecycleGeneration: 1, lifecycleRevision: 1, selection: { maxBytes: 8192, items: [] }, executionAvailable: false, items: [{ ...item, disposition: { kind: "included" } }, { ...item, disposition: { kind: "duplicate", of: 0 } }, { ...item, disposition: { kind: "sizeBudget" } }, { ...item, disposition: { kind: "excluded" } }] };
  render(<RecallManifestView manifest={manifest} />); fireEvent.click(screen.getByText("Prepared recall sources"));
  expect(screen.getByText(/Preparation alone does not confirm provider delivery/)).toBeInTheDocument();
  expect(screen.getByText("Source 2: duplicate of source 1")).toBeInTheDocument(); expect(screen.getByText("Source 3: omitted by budget")).toBeInTheDocument(); expect(screen.getByText("Source 4: excluded")).toBeInTheDocument(); expect(screen.getAllByText("Provider statements remain claims.")).toHaveLength(4);
});
