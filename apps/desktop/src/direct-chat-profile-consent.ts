import type { DirectChatStatus, DirectRequest } from "./direct-chat-api";
export interface OriginalProfileAuthorization {
  version: 1;
  projectId: string; conversationId: string; turnId: string; originalCommandId: string;
  preview: {
    id: string; projectId: string; projectName: string; workingCopyId: string; provider: "codex" | "claude";
    accountLabel: string | null; accountFingerprint: string; runtimeVersion: string; runtimeSha256: string;
    policyProfileId: string; policyRevision: number;
    projectLimits: { maxActiveAttempts: number; maxTotalAttempts: number };
    accountLimits: { maxActiveAttempts: number; maxTotalAttempts: number };
    allowUnattended: boolean;
  };
  state: "pending" | "queued" | "applied" | "declined" | "recoveryRequired";
  replyCommandId: string | null; decision: "approveOnce" | "decline" | null;
}
const id = (v: unknown): v is string => typeof v === "string" && /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(v);
const text = (v: unknown, cap: number): v is string => typeof v === "string" && !!v.trim() && new TextEncoder().encode(v).length <= cap;
const digest = (v: unknown) => typeof v === "string" && /^[0-9a-f]{64}$/.test(v);
const finite = (v: unknown): v is number => Number.isSafeInteger(v) && Number(v) > 0 && Number(v) <= 0xffffffff;
const limits = (v: OriginalProfileAuthorization["preview"]["projectLimits"]) => v && finite(v.maxActiveAttempts) && finite(v.maxTotalAttempts) && v.maxActiveAttempts <= v.maxTotalAttempts;
export function originalProfileAuthorization(value: DirectChatStatus | null | undefined): OriginalProfileAuthorization | null {
  const c = value?.originalProfileAuthorization;
  if (c === undefined) return null;
  const v = value?.viewState, p = c?.preview;
  const response = c && ((c.replyCommandId === null && c.decision === null)
    || (id(c.replyCommandId) && (c.decision === "approveOnce" || c.decision === "decline")));
  if (!c || c.version !== 1 || !p || v?.version !== 2 || v.active.state !== "held"
    || ![c.projectId,c.conversationId,c.turnId,c.originalCommandId,p.id,p.projectId,p.policyProfileId].every(id)
    || c.projectId !== v.projectId || c.conversationId !== v.conversationId
    || c.turnId !== v.active.request.turnId || c.originalCommandId !== v.active.request.commandId
    || p.projectId !== c.projectId || p.provider !== v.provider || p.provider !== value?.provider
    || !text(p.projectName,16384) || !text(p.workingCopyId,16384) || !text(p.runtimeVersion,512)
    || !(p.accountLabel === null || text(p.accountLabel,2048)) || !digest(p.accountFingerprint) || !digest(p.runtimeSha256)
    || !(Number.isSafeInteger(p.policyRevision) && p.policyRevision > 0) || !limits(p.projectLimits) || !limits(p.accountLimits) || typeof p.allowUnattended !== "boolean"
    || !["pending","queued","applied","declined","recoveryRequired"].includes(c.state) || !response
    || (c.state === "pending" && c.replyCommandId !== null)
    || (["queued","applied"].includes(c.state) && (c.replyCommandId === null || c.decision !== "approveOnce"))
    || (c.state === "declined" && (c.replyCommandId === null || c.decision !== "decline"))) {
    throw new Error("The provider authorization does not match its original message.");
  }
  return {version:1,projectId:c.projectId,conversationId:c.conversationId,turnId:c.turnId,originalCommandId:c.originalCommandId,
    preview:{id:p.id,projectId:p.projectId,projectName:p.projectName,workingCopyId:p.workingCopyId,provider:p.provider,
      accountLabel:p.accountLabel,accountFingerprint:p.accountFingerprint,runtimeVersion:p.runtimeVersion,runtimeSha256:p.runtimeSha256,
      policyProfileId:p.policyProfileId,policyRevision:p.policyRevision,projectLimits:{maxActiveAttempts:p.projectLimits.maxActiveAttempts,maxTotalAttempts:p.projectLimits.maxTotalAttempts},accountLimits:{maxActiveAttempts:p.accountLimits.maxActiveAttempts,maxTotalAttempts:p.accountLimits.maxTotalAttempts},allowUnattended:p.allowUnattended},
    state:c.state,replyCommandId:c.replyCommandId,decision:c.decision};
}
export function profileAuthorizationRequest(c: OriginalProfileAuthorization): DirectRequest {
  const p = c.preview;
  return {id:p.id,kind:"profileAuthorization",questions:[],state:c.state === "pending" ? "awaiting" : "expired",response:null,commandId:c.replyCommandId,
    text:`Project: ${p.projectName}\nWorking copy: ${p.workingCopyId}\nProvider: ${p.provider === "codex" ? "Codex" : "Claude Code"}\nAccount: ${p.accountLabel ?? p.accountFingerprint}\nAccount fingerprint: ${p.accountFingerprint}\nRuntime: ${p.runtimeVersion}\nRuntime SHA-256: ${p.runtimeSha256}\nPolicy revision: ${p.policyRevision}\nProject attempts: ${p.projectLimits.maxActiveAttempts} active, ${p.projectLimits.maxTotalAttempts} total\nAccount attempts: ${p.accountLimits.maxActiveAttempts} active, ${p.accountLimits.maxTotalAttempts} total\nUnattended work: ${p.allowUnattended ? "enabled" : "disabled"}\n\nOnly this qualified provider profile will be added. Usage approval, when required, appears separately.`};
}
export const profileConsentKey = (c: OriginalProfileAuthorization) => JSON.stringify([c.projectId,c.conversationId,c.turnId,c.originalCommandId,c.preview]);
