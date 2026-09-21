import { describe, expect, it } from "vitest";
import type { ConversationCatalogView, ConversationReceipt } from "@codeswitchos/shared";
import { conversationObjective, conversationTitle, validateConversationCatalog, validateConversationReceipt, validateConversationRequest } from "./project-conversations-validation";
import { catalog, FIRST, FIRST_TEAM, OTHER_PROJECT, receipt, request, scope, SECOND } from "./project-conversations-test-fixtures";

describe("conversation strict decoding", () => {
  it("accepts an authenticated empty or legacy unmaterialized catalog", () => {
    expect(validateConversationCatalog(catalog({ revision: 0, selectionRevision: 0, conversations: [], selectedConversationId: null }), scope).conversations).toHaveLength(0);
    expect(validateConversationCatalog(catalog({ revision: 0, selectionRevision: 1, conversations: [catalog().conversations[0]] }), scope).revision).toBe(0);
  });
  it("rejects changed project, project revision and positive authority", () => {
    for (const change of [{ projectId: OTHER_PROJECT }, { projectRevision: 8 }, { executionAvailable: true }])
      expect(() => validateConversationCatalog({ ...catalog(), ...change } as ConversationCatalogView, scope)).toThrow();
  });
  it("rejects duplicate conversation or team identities", () => {
    for (const change of [{ conversationId: FIRST }, { teamId: FIRST_TEAM }]) {
      const value = catalog(); Object.assign(value.conversations[1], change);
      expect(() => validateConversationCatalog(value, scope)).toThrow();
    }
  });
  it("rejects selected identity absent from the complete bounded list", () => {
    expect(() => validateConversationCatalog(catalog({ selectedConversationId: OTHER_PROJECT }), scope)).toThrow();
    expect(() => validateConversationCatalog(catalog({ selectedConversationId: null }), scope)).toThrow();
  });
  it("accepts 64 distinct rows and rejects 65 without silent truncation", () => {
    const rows = Array.from({ length: 64 }, (_, i) => ({ ...catalog().conversations[0],
      conversationId: `20000000-0000-4000-8000-${String(i + 1).padStart(12, "0")}`,
      teamId: `30000000-0000-4000-8000-${String(i + 1).padStart(12, "0")}` }));
    const value = catalog({ conversations: rows });
    expect(validateConversationCatalog(value, scope).conversations).toHaveLength(64);
    value.conversations.push({ ...rows[0] });
    expect(() => validateConversationCatalog(value, scope)).toThrow();
  });
  it("requires exact fields and rejects unsafe counters and unknown plan states", () => {
    const omitted = { ...catalog() }; delete (omitted as Partial<ConversationCatalogView>).selectedConversationId;
    for (const value of [omitted, { ...catalog(), extra: false }, catalog({ revision: Number.MAX_SAFE_INTEGER + 1 }),
      { ...catalog(), conversations: [{ ...catalog().conversations[0], planState: "approved" }] }])
      expect(() => validateConversationCatalog(value as ConversationCatalogView, scope)).toThrow();
  });
  it("checks UTF-8 title and objective limits without narrowing multiline objectives", () => {
    expect(conversationTitle("é".repeat(128))).toBe(true);
    expect(conversationTitle("é".repeat(129))).toBe(false);
    expect(conversationTitle(" padded ")).toBe(false);
    expect(conversationTitle("line\nbreak")).toBe(false);
    expect(conversationObjective("a\n\tb")).toBe(true);
    expect(conversationObjective("x".repeat(16384))).toBe(true);
    expect(conversationObjective("x".repeat(16385))).toBe(false);
    expect(conversationObjective("a\u0000b")).toBe(false);
  });
  it("binds receipt to full operation, target, original selected identity and both revisions", () => {
    const original = request();
    expect(validateConversationReceipt(receipt(original), original)).toEqual(receipt(original));
    for (const change of [{ operation: "rename" }, { conversationId: FIRST }, { selectedConversationId: FIRST },
      { catalogRevision: 2 }, { selectionRevision: 2 }, { selectedConversationId: null }, { commandId: "other" }, { reservationPersisted: false }])
      expect(() => validateConversationReceipt({ ...receipt(original), ...change } as ConversationReceipt, original)).toThrow();
  });
  it("rename keeps original selection while changing an unselected conversation", () => {
    const original = request({ operation: { kind: "rename", conversationId: SECOND, title: "Changed" } });
    const saved = receipt(original);
    expect(validateConversationReceipt(saved, original).selectedConversationId).toBe(FIRST);
    expect(saved.selectionRevision).toBe(original.expectedSelectionRevision);
    expect(() => validateConversationReceipt({ ...saved, teamId: FIRST_TEAM }, original, catalog().conversations[1].teamId)).toThrow();
  });
  it("accepts inert duplicate historical receipts with the same original counters", () => {
    const original = request();
    expect(validateConversationReceipt(receipt(original, { duplicate: true }), original).duplicate).toBe(true);
  });
  it("rejects impossible mutation counter arithmetic and changed operation payload keys", () => {
    expect(() => validateConversationRequest(request({ expectedCatalogRevision: Number.MAX_SAFE_INTEGER }))).toThrow();
    expect(() => validateConversationRequest(request({ expectedSelectionRevision: Number.MAX_SAFE_INTEGER }))).toThrow();
    const wrong = request(); Object.assign(wrong.operation, { title: "extra" });
    expect(() => validateConversationRequest(wrong)).toThrow();
  });
});
