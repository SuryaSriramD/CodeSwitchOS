import { createLearningApi } from "./learning-api";
import type { SkillsHubApi, SkillDirectoryApi } from "@codeswitchos/shared";
type Invoke = <T>(
  command: string,
  args?: Record<string, unknown>,
) => Promise<T>;
export function createSkillsHubApi(invoke: Invoke | null): SkillsHubApi & SkillDirectoryApi {
  const call = <T>(command: string, request: unknown): Promise<T> =>
    invoke
      ? invoke<T>(command, { request })
      : Promise.reject(
          new Error(
            "Skills Hub requires the native desktop app. Browser preview cannot import or approve bundles.",
          ),
        );
  return {
    ...createLearningApi(invoke),
    chooseSkillDirectory: (r) => call("choose_skill_directory", r),
    previewSkillDirectory: (r) => call("preview_skill_directory", r),
    previewSkillBundle: (r) => call("preview_skill_bundle", r),
    importSkillBundle: (r) => call("import_skill_bundle", r),
    getSkills: (r) => call("get_skills", r),
    inspectSkill: (r) => call("inspect_skill", r),
    changeSkillScope: (r) => call("change_skill_scope", r),
    getSkillReceipt: (r) => call("get_skill_receipt", r),
    saveSkillBundle: (r) => call("save_skill_bundle", r),
    inspectSkillBundleSave: (r) => call("inspect_skill_bundle_save", r),
    getSkillSaveHistory: (r) => call("get_skill_save_history", r),
    inspectSkillSaveHistory: (r) => call("inspect_skill_save_history", r),
  };
}
