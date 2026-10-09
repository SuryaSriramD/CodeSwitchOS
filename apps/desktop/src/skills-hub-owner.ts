import type {
  SkillsHubApi,
  SkillMutation,
  SkillPreview,
  SkillReceipt,
  SkillRegistryPage,
  SkillSaveView,
  SkillSaveRequest,
} from "@codeswitchos/shared";
export type SkillsApi = SkillsHubApi & {
  transport: "native" | "browser-preview";
};
export interface SkillsOwner {
  epoch: number;
  pending: {
    mutation: SkillMutation;
    projectName: string;
    absent: boolean;
  } | null;
  running: boolean;
  checking: boolean;
  preview: { view: SkillPreview; fileName: string; key: string } | null;
  catalog: { key: string; view: SkillRegistryPage; fresh: boolean } | null;
  last: { receipt: SkillReceipt; projectName: string } | null;
  retired: { projectName: string; commandId: string; projectId: string } | null;
  saving: {
    request: SkillSaveRequest; projectName: string; running: boolean; checking: boolean;
    view: SkillSaveView | null;
  } | null;
  saved: { view: SkillSaveView; projectName: string } | null;
  error: string | null;
  listeners: Set<() => void>;
}
const owners = new WeakMap<object, SkillsOwner>();
export function skillsOwner(api: object): SkillsOwner {
  let owner = owners.get(api);
  if (!owner) {
    owner = {
      epoch: 0,
      pending: null,
      running: false,
      checking: false,
      preview: null,
      catalog: null,
      last: null,
      retired: null,
      saving: null,
      saved: null,
      error: null,
      listeners: new Set(),
    };
    owners.set(api, owner);
  }
  return owner;
}
export const notifySkills = (o: SkillsOwner) => {
  for (const f of o.listeners) f();
};
export const skillsMessage = (e: unknown) => {
  const s =
    e instanceof Error
      ? e.message
      : typeof e === "string"
        ? e
        : "The Skills request could not finish.";
  return s.length <= 600
    ? s
    : "The Skills request could not finish. Check its original saved outcome.";
};
