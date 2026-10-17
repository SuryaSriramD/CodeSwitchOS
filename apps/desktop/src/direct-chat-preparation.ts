import type { DirectChatInput, PreparedDirectMessage } from "./direct-chat-api";

export interface DirectPreparationIdentity { sessionId: string; requestId: string; }
export interface DirectPreparationRequest extends DirectPreparationIdentity { request: DirectChatInput; }
export interface DirectPreparationView extends DirectPreparationRequest {
  requestDigest: string;
  returned: boolean;
  joined: boolean;
  stopped: boolean;
  recoveryRequired: boolean;
  result: PreparedDirectMessage | null;
  error: string | null;
  publication: string | null;
  consumed: boolean;
}
export interface DirectPreparationApi {
  session(): Promise<{ sessionId: string }>;
  submit(request: DirectPreparationRequest): Promise<DirectPreparationView>;
  status(request: DirectPreparationIdentity): Promise<DirectPreparationView>;
  list(): Promise<DirectPreparationView[]>;
  stop(request: DirectPreparationIdentity): Promise<DirectPreparationView>;
  acknowledge(request: DirectPreparationIdentity & { publication: string }): Promise<void>;
}
export const preparationUuid = (value: unknown): value is string => typeof value === "string"
  && /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(value);
function canonical(value: unknown): unknown {
  if (Array.isArray(value)) return value.map(canonical);
  if (value !== null && typeof value === "object") return Object.fromEntries(Object.entries(value)
    .sort(([a], [b]) => a < b ? -1 : a > b ? 1 : 0).map(([key, value]) => [key, canonical(value)]));
  return value;
}
export function preparationInput(input: DirectChatInput): unknown[] {
  return [input.projectId, input.conversationId ?? null, input.prompt, input.provider ?? "codex", input.parallelEnabled ?? false,
    input.workingCopyId ?? null, canonical(input.selectedSkill ?? null), canonical(input.recall ?? null),
    input.settings == null ? null : canonical({ model: input.settings.model ?? null, effort: input.settings.effort ?? null })];
}
export function preparationCodec(request: DirectPreparationRequest): string {
  return JSON.stringify([1, request.sessionId, request.requestId, ...preparationInput(request.request)]);
}
export async function preparationDigest(request: DirectPreparationRequest): Promise<string> {
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(preparationCodec(request)));
  return Array.from(new Uint8Array(digest), byte => byte.toString(16).padStart(2, "0")).join("");
}
const invalid = () => Error("The original message preparation could not be verified. Check its status before continuing.");
export async function validatePreparation(value: DirectPreparationView, original: DirectPreparationRequest): Promise<DirectPreparationView> {
  // Freeze before hashing: a mutable response cannot change after verification.
  const view = structuredClone(value);
  if (!view || !preparationUuid(view.sessionId) || !preparationUuid(view.requestId)
    || view.sessionId !== original.sessionId || view.requestId !== original.requestId
    || !view.request || preparationCodec(view) !== preparationCodec(original)
    || view.requestDigest !== await preparationDigest(original)
    || [view.returned, view.joined, view.stopped, view.recoveryRequired, view.consumed].some(flag => typeof flag !== "boolean")
    || !(view.error === null || typeof view.error === "string")
    || !(view.publication === null || preparationUuid(view.publication))
    || (view.joined && !view.returned) || (view.result !== null && (!view.joined || view.recoveryRequired))
    || (view.consumed && view.result === null)) throw invalid();
  if (view.result !== null) {
    const prepared = view.result;
    if (!prepared || !preparationUuid(prepared.intentId) || !prepared.input || !preparationUuid(prepared.input.commandId)
      || JSON.stringify(preparationInput(prepared.input)) !== JSON.stringify(preparationInput(original.request))) throw invalid();
  }
  if (view.joined && !view.recoveryRequired && view.publication === null) throw invalid();
  return view;
}

/** One caller-owned original. Reads and Stop never submit or replace it. */
export class RetainedDirectPreparation {
  readonly request: DirectPreparationRequest;
  view: DirectPreparationView | null = null;
  submitted = false;
  sendAttempted = false;
  stopRequested = false;
  acknowledged = false;
  acknowledgmentAttempted = false;
  constructor(private readonly api: DirectPreparationApi, request: DirectPreparationRequest) {
    if (!preparationUuid(request.sessionId) || !preparationUuid(request.requestId)) throw invalid();
    this.request = structuredClone(request);
  }
  private identity(): DirectPreparationIdentity { return { sessionId: this.request.sessionId, requestId: this.request.requestId }; }
  private async accept(value: DirectPreparationView): Promise<DirectPreparationView> {
    const view = await validatePreparation(value, this.request);
    if ((this.view?.consumed && !view.consumed) || (this.view?.joined && !view.joined)
      || (this.view?.stopped && !view.stopped)
      || (this.view?.publication && view.publication !== this.view.publication)
      || (this.view?.result && JSON.stringify(this.view.result) !== JSON.stringify(view.result))) throw invalid();
    this.view = view;
    return view;
  }
  async submit(): Promise<DirectPreparationView> {
    if (this.submitted) return this.status();
    this.submitted = true; // Latch before IPC; a lost reply is status-only.
    return this.accept(await this.api.submit(structuredClone(this.request)));
  }
  async status(): Promise<DirectPreparationView> { return this.accept(await this.api.status(this.identity())); }
  async stop(): Promise<DirectPreparationView> {
    this.stopRequested = true;
    return this.accept(await this.api.stop(this.identity()));
  }
  ready(): PreparedDirectMessage | null {
    const view = this.view;
    return !this.sendAttempted && !this.stopRequested && view?.joined && !view.stopped && !view.recoveryRequired
      && !view.consumed && view.error === null && view.publication !== null ? view.result : null;
  }
  takeForSend(): PreparedDirectMessage {
    const prepared = this.ready();
    if (!prepared) throw invalid();
    this.sendAttempted = true;
    return structuredClone(prepared);
  }
  terminalWithoutSend(): boolean {
    const view = this.view;
    return !this.sendAttempted && !!view?.joined && !view.recoveryRequired && !view.consumed
      && (view.stopped || (view.result === null && view.error !== null));
  }
  async acknowledge(): Promise<void> {
    const view = this.view;
    if (this.acknowledged) return;
    if (!view?.joined || view.recoveryRequired || !view.publication || (!view.consumed && !this.terminalWithoutSend())) throw invalid();
    this.acknowledgmentAttempted = true;
    await this.api.acknowledge({ ...this.identity(), publication: view.publication });
    this.acknowledged = true;
  }
}
