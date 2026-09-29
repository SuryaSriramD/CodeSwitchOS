import { useEffect, useId, useLayoutEffect, useRef, useState, type CSSProperties, type KeyboardEvent } from "react";
import { createPortal } from "react-dom";
import { ArrowLeft, Check, ChevronDown, ChevronRight, RefreshCw, RotateCcw, Zap } from "lucide-react";
import type { ChatExecutionSettings, ChatModelCatalog, ChatProvider } from "./direct-chat-api";
import "./ModelPicker.css";

interface Props {
  provider: ChatProvider;
  settings: ChatExecutionSettings;
  catalog: ChatModelCatalog | null;
  loading: boolean;
  disabled: boolean;
  providerLocked: boolean;
  active: boolean;
  error: string | null;
  connectionMessage: string;
  onProviderChange: (provider: ChatProvider) => void;
  onSettingsChange: (settings: ChatExecutionSettings) => void;
  onRefresh?: () => void;
}
const titleCase = (value: string) => value === "xhigh" ? "Extra high" : value.charAt(0).toUpperCase() + value.slice(1);

export function ModelPicker({ provider, settings, catalog, loading, disabled, providerLocked, active, error, connectionMessage, onProviderChange, onSettingsChange, onRefresh }: Props) {
  const [open, setOpen] = useState(false);
  const [view, setView] = useState<"effort" | "models">("effort");
  const [position, setPosition] = useState<CSSProperties>({ visibility: "hidden" });
  const trigger = useRef<HTMLButtonElement>(null);
  const popup = useRef<HTMLDivElement>(null);
  const id = useId();
  const available = catalog?.provider === provider ? catalog.models : [];
  const model = settings.model ? available.find(choice => choice.id === settings.model) : available.find(choice => choice.isDefault);
  const providerName = provider === "codex" ? "Codex" : "Claude Code";
  const discoveryError = error ?? (catalog?.provider === provider ? catalog.unavailableReason : null);
  const modelLabel = model?.label ?? settings.model ?? providerName;
  const effort = settings.effort ?? model?.defaultEffort;
  const unavailable = !!settings.model && !model;
  const unsupportedEffort = !!settings.effort && !model?.efforts.includes(settings.effort);
  const knownDefault = !!model?.defaultEffort && model.efforts.includes(model.defaultEffort);
  const effortSteps: (string | null)[] = model?.efforts.length ? [...(knownDefault ? [] : [null]), ...model.efforts] : [];
  const effortIndex = effortSteps.indexOf(effort ?? null);
  const effortLabel = effort ? titleCase(effort) : "Provider default";
  const ultra = effort === "ultra" && !unsupportedEffort;
  const effortFraction = effortSteps.length > 1 ? Math.max(0, effortIndex) / (effortSteps.length - 1) : 0;
  // Align the visual fill and thumb with the native range's 36px thumb travel.
  const trackStyle = { "--effort-position": `calc(${effortFraction * 100}% + ${18 - 36 * effortFraction}px)` } as CSSProperties;
  const showPicker = () => { setView("effort"); setOpen(true); };
  const close = (returnFocus = false) => { setOpen(false); if (returnFocus) trigger.current?.focus(); };

  useEffect(() => { setOpen(false); }, [active, disabled, provider]);
  useLayoutEffect(() => {
    if (!open || !active || disabled) return;
    const place = () => {
      if (!trigger.current) return;
      const rect = trigger.current.getBoundingClientRect();
      const width = Math.min(view === "effort" ? 320 : 360, window.innerWidth - 24);
      const above = rect.top - 20, below = window.innerHeight - rect.bottom - 20;
      const upward = above >= 220 || above >= below;
      setPosition({
        left: Math.max(12, Math.min(rect.right - width, window.innerWidth - width - 12)),
        width, maxHeight: Math.max(0, Math.min(520, upward ? above : below)),
        transformOrigin: upward ? "bottom right" : "top right",
        ...(upward ? { bottom: window.innerHeight - rect.top + 8 } : { top: rect.bottom + 8 }),
      });
    };
    place();
    window.addEventListener("resize", place);
    window.addEventListener("scroll", place, true);
    window.visualViewport?.addEventListener("resize", place);
    const observer = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(place);
    if (trigger.current) observer?.observe(trigger.current);
    return () => {
      window.removeEventListener("resize", place);
      window.removeEventListener("scroll", place, true);
      window.visualViewport?.removeEventListener("resize", place);
      observer?.disconnect();
    };
  }, [open, active, disabled, view]);
  useEffect(() => {
    if (!open) return;
    (popup.current?.querySelector<HTMLInputElement>('input[type="range"]:not(:disabled)')
      ?? popup.current?.querySelector<HTMLButtonElement>('[data-model-radio][aria-checked="true"]:not(:disabled)')
      ?? popup.current?.querySelector<HTMLButtonElement>('button:not(:disabled)'))?.focus();
    const outside = (event: PointerEvent) => {
      const target = event.target as Node;
      if (!popup.current?.contains(target) && !trigger.current?.contains(target)) close();
    };
    // macOS can leave focus on the document after a pointer-activated control
    // becomes disabled (for example Reset); Escape must still dismiss the card.
    const escape = (event: globalThis.KeyboardEvent) => {
      if (event.key === "Escape") { event.preventDefault(); close(true); }
    };
    document.addEventListener("pointerdown", outside);
    document.addEventListener("keydown", escape);
    return () => { document.removeEventListener("pointerdown", outside); document.removeEventListener("keydown", escape); };
  }, [open, view]);

  const keyboard = (event: KeyboardEvent<HTMLDivElement>) => {
    if (event.key === "Escape") { event.preventDefault(); event.stopPropagation(); close(true); return; }
    if (event.key === "Tab") {
      const nodes = Array.from(popup.current?.querySelectorAll<HTMLElement>('button:not(:disabled), input:not(:disabled)') ?? []).filter(node => node.tabIndex >= 0);
      const edge = event.shiftKey ? nodes[0] : nodes.at(-1);
      if (document.activeElement === edge) {
        event.preventDefault();
        const all = Array.from(document.querySelectorAll<HTMLElement>('button, input, select, textarea, a[href], summary, [tabindex]'))
          .filter(node => node.tabIndex >= 0 && !node.matches(':disabled') && !popup.current?.contains(node) && node.getClientRects().length > 0);
        const index = all.indexOf(trigger.current!);
        close();
        (all[index + (event.shiftKey ? -1 : 1)] ?? trigger.current)?.focus();
      }
      return;
    }
    if (!["ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight", "Home", "End"].includes(event.key)) return;
    const group = (event.target as HTMLElement).closest('[role="radiogroup"], [role="tablist"]');
    if (!group) return;
    const choices = Array.from(group.querySelectorAll<HTMLButtonElement>('button:not(:disabled)'));
    if (!choices.length) return;
    const current = choices.indexOf(document.activeElement as HTMLButtonElement);
    const next = event.key === "Home" ? 0 : event.key === "End" ? choices.length - 1 :
      (current + (["ArrowUp", "ArrowLeft"].includes(event.key) ? choices.length - 1 : 1)) % choices.length;
    event.preventDefault(); choices[next].focus();
    if (choices[next].hasAttribute("data-model-radio")) onSettingsChange({ model: choices[next].dataset.modelValue || null, effort: null });
    else choices[next].click();
  };
  const selectedId = settings.model ?? "";
  const choices = [{ id: "", label: "Provider default", description: `Use the default for your ${providerName} account.` }, ...available];
  const show = open && active && !disabled;
  return <>
    <button ref={trigger} type="button" data-effort={effort ?? "default"} className={`model-picker-trigger${unavailable || unsupportedEffort ? " model-picker-unavailable" : ""}`}
      aria-label="Model and reasoning" aria-description={`${modelLabel}${effort ? `, ${titleCase(effort)} reasoning effort` : ""}${settings.model ? "" : ", Provider default"}`} aria-haspopup="dialog" aria-expanded={show} aria-controls={show ? id : undefined}
      disabled={disabled || !active} title={`${providerName} · ${modelLabel}${settings.model ? "" : " (Provider default)"}${effort ? ` · ${titleCase(effort)} effort` : ""}`}
      onClick={() => open ? close() : showPicker()} onKeyDown={event => {
        if (["ArrowUp", "ArrowDown"].includes(event.key)) { event.preventDefault(); showPicker(); }
      }}>
      <span className="model-picker-label">{show ? "Select effort" : modelLabel}</span>
      {!show && effort && <span className="model-picker-effort-label">{titleCase(effort)}</span>}
      <ChevronDown size={13} aria-hidden />
    </button>
    {show && createPortal(<div ref={popup} id={id} role="dialog" aria-label="Model and reasoning" data-effort={effort ?? "default"} className={`model-picker-popover model-picker-${view}-view`} style={position}
      onKeyDown={keyboard} onBlur={event => {
        if (event.relatedTarget && !event.currentTarget.contains(event.relatedTarget as Node) && event.relatedTarget !== trigger.current) close();
      }}>
      {view === "effort" ? <>
        <div className="effort-picker-header">
          <Zap size={18} className="effort-picker-icon" aria-hidden />
          <div className="effort-picker-summary">
            <span className="effort-picker-value">{effortLabel}</span>
            <button type="button" className="effort-picker-model" aria-label="Choose model" title={`Choose model · ${modelLabel}`} onClick={() => setView("models")}>
              <span>{modelLabel}</span><ChevronRight size={14} aria-hidden />
            </button>
          </div>
          <button type="button" className="effort-picker-reset" aria-label="Reset reasoning effort"
            title={knownDefault ? `Reset to provider default (${titleCase(model!.defaultEffort!)})` : "Reset to provider default"}
            disabled={loading || settings.effort === null} onClick={() => onSettingsChange({ ...settings, effort: null })}><RotateCcw size={18} aria-hidden /></button>
        </div>
        {effortSteps.length ? <div className="effort-picker-track" style={trackStyle} data-ultra={ultra}>
          <div className="effort-picker-rail" aria-hidden>
            <span className="effort-picker-fill" />
            <span className="effort-picker-ticks">{effortSteps.map((step, index) => <i key={step ?? "default"} style={{ left: `calc(${index / Math.max(1, effortSteps.length - 1) * 100}% + ${18 - 36 * index / Math.max(1, effortSteps.length - 1)}px)` }} />)}</span>
            {ultra && <span className="effort-picker-spectrum">
              <span className="effort-picker-particles">{Array.from({ length: 16 }, (_, index) => <i key={index} style={{
                left: `${5 + (index * 29 % 88)}%`, top: `${22 + (index * 17 % 58)}%`,
                "--particle-duration": `${2.4 + index % 5 * .55}s`, "--particle-delay": `${-index * .37}s`,
              } as CSSProperties} />)}</span>
            </span>}
          </div>
          {ultra && <span className="effort-picker-burst" aria-hidden>{Array.from({ length: 8 }, (_, index) => <i key={index} style={{ "--burst-angle": `${index * 45}deg` } as CSSProperties} />)}</span>}
          <span className="effort-picker-thumb" aria-hidden />
          <input type="range" aria-label="Reasoning effort" aria-valuetext={effortLabel}
            min={0} max={effortSteps.length - 1} step={1} value={Math.max(0, effortIndex)}
            disabled={loading || unsupportedEffort || effortSteps.length < 2}
            onClick={event => event.currentTarget.focus()}
            onChange={event => { const next = effortSteps[Number(event.currentTarget.value)]; if (next !== undefined) onSettingsChange({ ...settings, effort: next }); }} />
        </div> : !loading && <p className="model-picker-note">The provider manages reasoning for this selection.</p>}
        {unsupportedEffort && <p role="status" className="model-picker-error">This reasoning effort is unavailable. Reset to the provider default or choose another model.</p>}
      </> : <>
      <div className="model-picker-heading"><button type="button" aria-label="Back to effort" title="Back to effort" onClick={() => setView("effort")}><ArrowLeft size={16} aria-hidden /></button><span>Model</span><span>{providerName}</span></div>
      <div className="model-picker-providers" role="tablist" aria-label="Coding provider">
        {(["codex", "claude"] as const).map(value => <button key={value} type="button" role="tab" aria-selected={provider === value}
          disabled={providerLocked} tabIndex={provider === value ? 0 : -1} onClick={() => { if (value !== provider) { close(true); onProviderChange(value); } }}>
          {value === "codex" ? "Codex" : "Claude Code"}
        </button>)}
      </div>
      {providerLocked && <p className="model-picker-note">Change providers in Conversation options.</p>}
      <div className="model-picker-models" role="radiogroup" aria-label="Model">
        {choices.map(choice => <button key={choice.id} type="button" role="radio" data-model-radio data-model-value={choice.id} aria-label={choice.label}
          aria-checked={selectedId === choice.id} disabled={loading && !!choice.id}
          tabIndex={selectedId === choice.id || (unavailable && !choice.id) ? 0 : -1}
          onClick={() => { onSettingsChange({ model: choice.id || null, effort: null }); setView("effort"); }}>
          <span><strong>{choice.label}</strong>{choice.description && <small>{choice.description}</small>}</span>
          <Check size={16} aria-hidden className={selectedId === choice.id ? "" : "model-picker-check-hidden"} />
        </button>)}
      </div>
      <footer><span>{connectionMessage}</span>{onRefresh && <button type="button" aria-label="Refresh models" title="Refresh models" disabled={loading} onClick={onRefresh}><RefreshCw size={14} aria-hidden /></button>}</footer>
      </>}
      {loading && <p role="status" className="model-picker-note">Loading available models…</p>}
      {discoveryError && <p role="status" className="model-picker-error">{discoveryError}</p>}
      {unavailable && <p role="status" className="model-picker-error">{settings.model} is unavailable. Choose another model or refresh the list.</p>}
    </div>, document.body)}
  </>;
}
