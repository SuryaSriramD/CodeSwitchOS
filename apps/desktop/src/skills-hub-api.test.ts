import { describe, it, expect, vi } from "vitest";
import { createSkillsHubApi } from "./skills-hub-api";
import { readSkillFile, SKILL_PORTABLE_MAX } from "./skills-hub-file";
import { selectedFile } from "./skills-hub-test-fixtures";
const methods = [
  ["chooseSkillDirectory", "choose_skill_directory"],
  ["previewSkillDirectory", "preview_skill_directory"],
  ["previewSkillBundle", "preview_skill_bundle"],
  ["importSkillBundle", "import_skill_bundle"],
  ["getSkills", "get_skills"],
  ["inspectSkill", "inspect_skill"],
  ["changeSkillScope", "change_skill_scope"],
  ["getSkillReceipt", "get_skill_receipt"],
  ["saveSkillBundle", "save_skill_bundle"],
  ["inspectSkillBundleSave", "inspect_skill_bundle_save"],
] as const;
describe("Skills native API and exact file input", () => {
  it("maps every explicit request without navigation calls or export paths", async () => {
    const invoke = vi.fn().mockResolvedValue({});
    const api = createSkillsHubApi(invoke);
    expect(invoke).not.toHaveBeenCalled();
    for (const [method, command] of methods) {
      const request = { original: method };
      await (api[method] as (r: unknown) => Promise<unknown>)(request);
      expect(invoke).toHaveBeenLastCalledWith(command, { request });
    }
  });
  it("rejects all browser actions without effects", async () => {
    const api = createSkillsHubApi(null);
    for (const [method] of methods)
      await expect(
        (api[method] as (r: unknown) => Promise<unknown>)({}),
      ).rejects.toThrow("native desktop");
  });
  it.each(["\ufeffBOM\r\n雪", "a\r\nb", "café e\u0301 🙂"])(
    "preserves accepted file bytes %s",
    async (s) => {
      expect(await readSkillFile(selectedFile(s))).toBe(s);
    },
  );
  it("rejects oversize before allocation and malformed UTF-8 or changed bytes", async () => {
    const read = vi.fn();
    await expect(
      readSkillFile({
        size: SKILL_PORTABLE_MAX + 1,
        arrayBuffer: read,
      } as unknown as File),
    ).rejects.toThrow("24 MiB");
    expect(read).not.toHaveBeenCalled();
    await expect(
      readSkillFile({
        size: 2,
        arrayBuffer: async () => new Uint8Array([0xc3, 0x28]).buffer,
      } as File),
    ).rejects.toThrow("UTF-8");
    await expect(
      readSkillFile({
        size: 5,
        arrayBuffer: async () => new ArrayBuffer(2),
      } as File),
    ).rejects.toThrow("changed");
  });
});
