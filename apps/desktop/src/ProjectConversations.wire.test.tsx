import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { createHash } from "node:crypto";
import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import type { ConversationCatalogView, ConversationListRequest, ConversationReceipt, ConversationRequest } from "@codeswitchos/shared";
import { ProjectConversations } from "./ProjectConversations";
import { validateConversationCatalog, validateConversationReceipt, validateConversationRequest } from "./project-conversations-validation";
import { apiFixture } from "./project-conversations-test-fixtures";

// Filled with the exact original producer hash only after its successful native run.
const producerSha256 = "77d663f0f149abae061dfad7e81cf78ff70a988638e77b5933ca656b6517cecd";
function wire() {
  const bytes = readFileSync(resolve(process.cwd(), "src/__fixtures__/project-conversations-wire.json"));
  expect(createHash("sha256").update(bytes).digest("hex")).toBe(producerSha256);
  const value = JSON.parse(bytes.toString()) as { schema: number; source: string;
    cases: { name: string; request: ConversationListRequest | ConversationRequest;
      response: ConversationCatalogView | ConversationReceipt | null }[] };
  expect(value.schema).toBe(1);
  expect(value.source).toBe("encrypted-native-conversation-test");
  expect(value.cases.map(sample => sample.name)).toEqual(["emptyCatalog", "createFirst", "firstCatalog", "createSecond",
    "secondCatalog", "selectFirst", "renameSecond", "duplicateSecondCreate", "recoverSecondCreate", "finalCatalog", "absentReceipt"]);
  return value;
}
describe("actual Rust conversation wire", () => {
  it("decodes every actual catalog, original receipt and absent lookup with exact request bindings", () => {
    for (const sample of wire().cases) {
      if (sample.name.endsWith("Catalog")) {
        validateConversationCatalog(sample.response as ConversationCatalogView, sample.request);
      } else {
        const original = validateConversationRequest(sample.request as ConversationRequest);
        if (sample.name === "absentReceipt") expect(sample.response).toBeNull();
        else validateConversationReceipt(sample.response as ConversationReceipt, original);
      }
    }
  });
  it("preserves actual historical second-create receipts while the final catalog selects first", () => {
    const samples = wire().cases;
    const first = samples.find(sample => sample.name === "createFirst")!.response as ConversationReceipt;
    const second = samples.find(sample => sample.name === "createSecond")!.response as ConversationReceipt;
    const duplicate = samples.find(sample => sample.name === "duplicateSecondCreate")!.response as ConversationReceipt;
    const recovered = samples.find(sample => sample.name === "recoverSecondCreate")!.response as ConversationReceipt;
    const final = samples.find(sample => sample.name === "finalCatalog")!.response as ConversationCatalogView;
    expect(second.teamId).not.toBe(first.teamId);
    expect(duplicate).toEqual({ ...second, duplicate: true }); expect(recovered).toEqual(duplicate);
    expect(final.selectedConversationId).toBe(first.conversationId);
    expect(recovered.selectedConversationId).toBe(second.conversationId);
    expect(final.executionAvailable).toBe(false);
  });
  it("renders actual saved titles and selected identity without preparing or executing a model", async () => {
    const sample = wire().cases.find(value => value.name === "finalCatalog")!;
    const value = sample.response as ConversationCatalogView;
    render(<ProjectConversations api={apiFixture({ getConversationCatalog: async () => value })}
      projectId={value.projectId} projectRevision={value.projectRevision} />);
    for (const row of value.conversations) {
      expect(await screen.findByRole("button", { name: `Rename ${row.title}, conversation ${row.conversationId}` })).toBeInTheDocument();
      expect(screen.getByRole("button", { name: `Switch to ${row.title}, conversation ${row.conversationId}` }).hasAttribute("disabled"))
        .toBe(row.conversationId === value.selectedConversationId);
    }
    expect(screen.queryByRole("button", { name: /approve|execute|run model/i })).not.toBeInTheDocument();
  });
});
