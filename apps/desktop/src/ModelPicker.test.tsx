import { useState, type ComponentProps } from "react";
import { act, fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { ModelPicker } from "./ModelPicker";
import type { ChatExecutionSettings, ChatModelCatalog, ChatProvider } from "./direct-chat-api";

type ModelPickerProps = ComponentProps<typeof ModelPicker>;

const catalog: ChatModelCatalog = {
  provider: "codex", runtimeVersion: "test-runtime", unavailableReason: null,
  models: [
    { id: "model-main", label: "Main coding model", description: "A capable coding model.", efforts: ["low", "medium", "high"], defaultEffort: "medium", isDefault: true },
    { id: "model-fast", label: "Fast coding model", description: "Quick everyday changes.", efforts: ["low", "high"], defaultEffort: "low", isDefault: false },
  ],
};
const defaults = (): ModelPickerProps => ({
  provider: "codex", settings: { model: null, effort: null }, catalog, loading: false,
  disabled: false, providerLocked: false, active: true, error: null, connectionMessage: "Codex is connected.",
  onProviderChange: vi.fn(), onSettingsChange: vi.fn(), onRefresh: vi.fn(),
});
function Controlled(props: Partial<ModelPickerProps> = {}) {
  const [settings, setSettings] = useState<ChatExecutionSettings>(props.settings ?? { model: null, effort: null });
  const [provider, setProvider] = useState<ChatProvider>(props.provider ?? "codex");
  return <ModelPicker {...defaults()} {...props} settings={settings} provider={provider}
    onSettingsChange={value => { setSettings(value); props.onSettingsChange?.(value); }}
    onProviderChange={value => { setProvider(value); props.onProviderChange?.(value); }} />;
}
const trigger = () => screen.getByRole("button", { name: "Model and reasoning" });
const popup = () => screen.getByRole("dialog", { name: "Model and reasoning" });
const models = () => within(screen.getByRole("radiogroup", { name: "Model" }));
const slider = () => screen.getByRole("slider", { name: "Reasoning effort" });
const openCatalogue = async () => {
  if (trigger().getAttribute("aria-expanded") !== "true") await userEvent.click(trigger());
  const choose = screen.queryByRole("button", { name: "Choose model" });
  if (choose) await userEvent.click(choose);
};

describe("combined model picker", () => {
  it("shows the runtime's advertised default model and effort without inventing a selection", async () => {
    const onSettingsChange = vi.fn(); render(<Controlled onSettingsChange={onSettingsChange} />);
    expect(trigger()).toHaveTextContent("Main coding model");
    expect(trigger()).toHaveTextContent("Medium");
    await userEvent.click(trigger());
    expect(slider()).toHaveValue("1");
    expect(slider()).toHaveAttribute("aria-valuetext", "Medium");
    expect(screen.queryByRole("radiogroup", { name: "Model" })).not.toBeInTheDocument();
    await openCatalogue();
    expect(models().getByRole("radio", { name: "Provider default" })).toHaveAttribute("aria-checked", "true");
    expect(models().getByRole("radio", { name: "Main coding model" })).toHaveAttribute("aria-checked", "false");
    expect(onSettingsChange).not.toHaveBeenCalled();
  });

  it("clears the previous effort when changing models and keeps the picker open for effort selection", async () => {
    const onSettingsChange = vi.fn();
    render(<Controlled settings={{ model: "model-main", effort: "medium" }} onSettingsChange={onSettingsChange} />);
    await openCatalogue();
    await userEvent.click(models().getByRole("radio", { name: "Fast coding model" }));
    expect(onSettingsChange).toHaveBeenLastCalledWith({ model: "model-fast", effort: null });
    expect(popup()).toBeInTheDocument();
    expect(screen.queryByRole("radiogroup", { name: "Model" })).not.toBeInTheDocument();
    expect(slider()).toHaveAttribute("max", "1");
    expect(slider()).toHaveAttribute("aria-valuetext", "Low");
    fireEvent.change(slider(), { target: { value: "1" } });
    expect(onSettingsChange).toHaveBeenLastCalledWith({ model: "model-fast", effort: "high" });
    expect(trigger()).toHaveAttribute("aria-description", expect.stringContaining("Fast coding model"));
    expect(trigger()).toHaveAttribute("aria-description", expect.stringContaining("High reasoning effort"));
    expect(popup()).toBeInTheDocument();
    await openCatalogue(); await userEvent.click(models().getByRole("radio", { name: "Provider default" }));
    expect(onSettingsChange).toHaveBeenLastCalledWith({ model: null, effort: null });
  });

  it("returns an explicit effort to the provider default without changing the selected model", async () => {
    const onSettingsChange = vi.fn();
    render(<Controlled settings={{ model: "model-fast", effort: "high" }} onSettingsChange={onSettingsChange} />);
    await userEvent.click(trigger());
    await userEvent.click(screen.getByRole("button", { name: "Reset reasoning effort" }));
    expect(onSettingsChange).toHaveBeenLastCalledWith({ model: "model-fast", effort: null });
    expect(slider()).toHaveAttribute("aria-valuetext", "Low");
  });

  it("dismisses on Escape from the document after Reset becomes disabled and restores trigger focus", async () => {
    const onSettingsChange = vi.fn();
    render(<Controlled settings={{ model: "model-fast", effort: "high" }} onSettingsChange={onSettingsChange} />);
    await userEvent.click(trigger());
    const reset = screen.getByRole("button", { name: "Reset reasoning effort" });
    await userEvent.click(reset);
    expect(reset).toBeDisabled(); expect(popup()).toBeInTheDocument();
    expect(onSettingsChange).toHaveBeenCalledExactlyOnceWith({ model: "model-fast", effort: null });
    // WebKit can leave keyboard events targeting body when the focused reset button disables.
    fireEvent.keyDown(document.body, { key: "Escape" });
    expect(screen.queryByRole("dialog", { name: "Model and reasoning" })).not.toBeInTheDocument();
    expect(trigger()).toHaveFocus();
    expect(onSettingsChange).toHaveBeenCalledOnce();
  });

  it("supports keyboard model selection and Escape returns focus to the composer trigger", async () => {
    const onSettingsChange = vi.fn(); render(<Controlled onSettingsChange={onSettingsChange} />);
    trigger().focus(); await userEvent.keyboard("{Enter}");
    await openCatalogue();
    const first = models().getByRole("radio", { name: "Provider default" });
    first.focus(); await userEvent.keyboard("{End}");
    expect(models().getByRole("radio", { name: "Fast coding model" })).toHaveFocus();
    expect(onSettingsChange).toHaveBeenLastCalledWith({ model: "model-fast", effort: null });
    await userEvent.keyboard("{ArrowUp}");
    expect(models().getByRole("radio", { name: "Main coding model" })).toHaveFocus();
    expect(onSettingsChange).toHaveBeenLastCalledWith({ model: "model-main", effort: null });
    await userEvent.keyboard("{Home}");
    expect(models().getByRole("radio", { name: "Provider default" })).toHaveFocus();
    expect(screen.getByRole("radiogroup", { name: "Model" })).toBeInTheDocument();
    await userEvent.keyboard("{Enter}");
    expect(screen.queryByRole("radiogroup", { name: "Model" })).not.toBeInTheDocument();
    expect(slider()).toBeInTheDocument();
    await userEvent.keyboard("{Escape}");
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument(); expect(trigger()).toHaveFocus();
  });

  it("allows provider switching for a new chat and closes the old provider catalogue", async () => {
    const onProviderChange = vi.fn(); render(<Controlled onProviderChange={onProviderChange} />);
    await openCatalogue();
    await userEvent.click(screen.getByRole("tab", { name: "Claude Code" }));
    expect(onProviderChange).toHaveBeenCalledExactlyOnceWith("claude");
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(trigger()).toHaveTextContent("Claude Code");
    await openCatalogue();
    expect(models().queryByRole("radio", { name: "Main coding model" })).not.toBeInTheDocument();
  });

  it("keeps an existing conversation's provider locked with a continuation instruction", async () => {
    const onProviderChange = vi.fn(); render(<Controlled providerLocked onProviderChange={onProviderChange} />);
    await openCatalogue();
    expect(screen.getByRole("tab", { name: "Codex" })).toBeDisabled();
    const claude = screen.getByRole("tab", { name: "Claude Code" }); expect(claude).toBeDisabled();
    expect(screen.getByText("Change providers in Conversation options.")).toBeInTheDocument();
    await userEvent.click(claude); expect(onProviderChange).not.toHaveBeenCalled();
    expect(models().getByRole("radio", { name: "Fast coding model" })).toBeEnabled();
  });

  it("closes on outside pointer interaction and when the conversation becomes inactive or locked", async () => {
    const props = defaults(); const view = render(<ModelPicker {...props} />);
    await userEvent.click(trigger()); fireEvent.pointerDown(document.body);
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    await userEvent.click(trigger()); view.rerender(<ModelPicker {...props} active={false} />);
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    view.rerender(<ModelPicker {...props} />); await userEvent.click(trigger());
    view.rerender(<ModelPicker {...props} disabled />);
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument(); expect(trigger()).toBeDisabled();
    await userEvent.click(trigger()); expect(props.onSettingsChange).not.toHaveBeenCalled();
  });

  it("preserves unsupported saved settings through discovery changes and offers an explicit default recovery", async () => {
    const onSettingsChange = vi.fn(); const props = { ...defaults(), settings: { model: "removed-model", effort: "ultra" }, onSettingsChange };
    const view = render(<ModelPicker {...props} />);
    expect(trigger()).toHaveTextContent("removed-model");
    await userEvent.click(trigger());
    expect(popup()).toHaveTextContent(/unavailable|not available|no longer|unsupported/i);
    expect(onSettingsChange).not.toHaveBeenCalled();
    view.rerender(<ModelPicker {...props} catalog={{ ...catalog, models: [] }} />);
    expect(trigger()).toHaveAttribute("aria-description", expect.stringContaining("removed-model")); expect(onSettingsChange).not.toHaveBeenCalled();
    await openCatalogue();
    await userEvent.click(models().getByRole("radio", { name: "Provider default" }));
    expect(onSettingsChange).toHaveBeenCalledExactlyOnceWith({ model: null, effort: null });
  });

  it("offers provider default and refresh after a discovery failure and prevents overlapping refresh", async () => {
    const onRefresh = vi.fn(); const props = { ...defaults(), catalog: null, error: "Models could not be discovered.", onRefresh };
    const view = render(<ModelPicker {...props} />);
    expect(trigger()).toHaveTextContent("Codex"); await userEvent.click(trigger());
    expect(screen.getByText("Models could not be discovered.")).toBeInTheDocument();
    expect(screen.queryByRole("slider")).not.toBeInTheDocument();
    await openCatalogue();
    expect(models().getByRole("radio", { name: "Provider default" })).toBeEnabled();
    await userEvent.click(screen.getByRole("button", { name: "Refresh models" })); expect(onRefresh).toHaveBeenCalledOnce();
    view.rerender(<ModelPicker {...props} loading />);
    expect(screen.getByRole("button", { name: "Refresh models" })).toBeDisabled();
    await userEvent.click(screen.getByRole("button", { name: "Back to effort" }));
    expect(popup()).toHaveTextContent(/loading|discovering/i);
  });

  it("portals beyond a clipped composer and dismisses when keyboard focus leaves the popup", async () => {
    render(<><div data-testid="composer" style={{ overflow: "hidden" }}><ModelPicker {...defaults()} /></div><button>Send message</button></>);
    await userEvent.click(trigger());
    expect(screen.getByTestId("composer")).not.toContainElement(popup());
    act(() => screen.getByRole("button", { name: "Send message" }).focus());
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  });

  it("shows the native unavailable reason only when its catalogue belongs to the current provider", async () => {
    const props = defaults();
    const unavailableCatalog: ChatModelCatalog = { ...catalog, models: [], unavailableReason: "Sign in through the official Codex runtime to discover models." };
    const view = render(<ModelPicker {...props} catalog={unavailableCatalog} error={null} />);
    await userEvent.click(trigger());
    expect(screen.getByRole("status")).toHaveTextContent(unavailableCatalog.unavailableReason!);
    await openCatalogue();
    expect(models().getByRole("radio", { name: "Provider default" })).toBeEnabled();
    await userEvent.click(screen.getByRole("button", { name: "Back to effort" }));
    view.rerender(<ModelPicker {...props} catalog={{ ...unavailableCatalog, provider: "claude" }} error={null} />);
    expect(popup()).toBeInTheDocument();
    expect(screen.queryByText(unavailableCatalog.unavailableReason!)).not.toBeInTheDocument();
    expect(props.onSettingsChange).not.toHaveBeenCalled();
  });

  it("represents an unknown default without inventing a supported effort and returns from the model subview", async () => {
    const onSettingsChange = vi.fn();
    render(<Controlled catalog={{ ...catalog, models: [{ ...catalog.models[0], defaultEffort: null }] }} onSettingsChange={onSettingsChange} />);
    await userEvent.click(trigger());
    expect(slider()).toHaveAttribute("min", "0"); expect(slider()).toHaveAttribute("max", "3");
    expect(slider()).toHaveValue("0"); expect(slider()).toHaveAttribute("aria-valuetext", "Provider default");
    expect(onSettingsChange).not.toHaveBeenCalled();
    fireEvent.change(slider(), { target: { value: "1" } });
    expect(onSettingsChange).toHaveBeenLastCalledWith({ model: null, effort: "low" });
    fireEvent.change(slider(), { target: { value: "0" } });
    expect(onSettingsChange).toHaveBeenLastCalledWith({ model: null, effort: null });
    await openCatalogue();
    await userEvent.click(screen.getByRole("button", { name: "Back to effort" }));
    expect(slider()).toHaveAttribute("aria-valuetext", "Provider default");
    expect(screen.queryByRole("radiogroup", { name: "Model" })).not.toBeInTheDocument();
  });

  it("exposes a single supported effort without fabricating extra levels", async () => {
    const onSettingsChange = vi.fn();
    render(<Controlled catalog={{ ...catalog, models: [{ ...catalog.models[0], efforts: ["high"], defaultEffort: "high" }] }} onSettingsChange={onSettingsChange} />);
    await userEvent.click(trigger());
    expect(slider()).toHaveValue("0"); expect(slider()).toHaveAttribute("min", "0");
    expect(slider()).toHaveAttribute("max", "0"); expect(slider()).toHaveAttribute("aria-valuetext", "High");
    expect(onSettingsChange).not.toHaveBeenCalled();
  });

  it("omits the slider when the runtime advertises no reasoning controls", async () => {
    render(<Controlled catalog={{ ...catalog, models: [{ ...catalog.models[0], efforts: [], defaultEffort: null }] }} />);
    await userEvent.click(trigger());
    expect(screen.queryByRole("slider")).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Choose model" })).toBeEnabled();
  });

  it("activates the animated spectrum only for Ultra and removes it when lowering or resetting effort", async () => {
    const onSettingsChange = vi.fn();
    const ultraCatalog = { ...catalog, models: [{ ...catalog.models[0], efforts: ["low", "medium", "high", "ultra"] }] };
    render(<Controlled catalog={ultraCatalog} settings={{ model: "model-main", effort: "ultra" }} onSettingsChange={onSettingsChange} />);
    expect(trigger()).toHaveTextContent("Ultra"); expect(trigger()).toHaveAttribute("data-effort", "ultra");
    await userEvent.click(trigger());
    expect(popup()).toHaveAttribute("data-effort", "ultra");
    expect(slider()).toHaveValue("3"); expect(slider()).toHaveAttribute("aria-valuetext", "Ultra");
    expect(popup().querySelector(".effort-picker-spectrum")).toBeInTheDocument();
    fireEvent.change(slider(), { target: { value: "2" } });
    expect(onSettingsChange).toHaveBeenLastCalledWith({ model: "model-main", effort: "high" });
    expect(popup()).toHaveAttribute("data-effort", "high");
    expect(slider()).toHaveAttribute("aria-valuetext", "High");
    expect(popup().querySelector(".effort-picker-spectrum")).not.toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Reset reasoning effort" }));
    expect(onSettingsChange).toHaveBeenLastCalledWith({ model: "model-main", effort: null });
    expect(slider()).toHaveValue("1"); expect(slider()).toHaveAttribute("aria-valuetext", "Medium");
    expect(popup()).toHaveAttribute("data-effort", "medium");
    expect(popup().querySelector(".effort-picker-spectrum")).not.toBeInTheDocument();
  });

  it("rebuilds tick markers from the selected model and never treats a non-Ultra maximum as Ultra", async () => {
    const onSettingsChange = vi.fn();
    const ultraCatalog = { ...catalog, models: [{ ...catalog.models[0], efforts: ["low", "medium", "high", "ultra"] }, catalog.models[1]] };
    render(<Controlled catalog={ultraCatalog} settings={{ model: "model-main", effort: "ultra" }} onSettingsChange={onSettingsChange} />);
    await userEvent.click(trigger());
    expect(popup().querySelector(".effort-picker-ticks")?.children).toHaveLength(4);
    await openCatalogue();
    await userEvent.click(models().getByRole("radio", { name: "Fast coding model" }));
    expect(onSettingsChange).toHaveBeenLastCalledWith({ model: "model-fast", effort: null });
    expect(popup().querySelector(".effort-picker-ticks")?.children).toHaveLength(2);
    expect(slider()).toHaveAttribute("max", "1");
    fireEvent.change(slider(), { target: { value: "1" } });
    expect(onSettingsChange).toHaveBeenLastCalledWith({ model: "model-fast", effort: "high" });
    expect(slider()).toHaveAttribute("aria-valuetext", "High");
    expect(popup().querySelector(".effort-picker-spectrum")).not.toBeInTheDocument();
  });

  it("shows Select effort while open and restores the actual selected effort when dismissed", async () => {
    render(<Controlled />);
    expect(trigger()).toHaveTextContent("Medium");
    await userEvent.click(trigger());
    expect(trigger()).toHaveTextContent("Select effort");
    expect(trigger()).not.toHaveTextContent("Medium");
    expect(trigger()).toHaveAttribute("aria-description", expect.stringContaining("Medium reasoning effort"));
    fireEvent.change(slider(), { target: { value: "2" } });
    expect(trigger()).toHaveTextContent("Select effort");
    expect(trigger()).toHaveAttribute("aria-description", expect.stringContaining("High reasoning effort"));
    await userEvent.keyboard("{Escape}");
    expect(trigger()).toHaveTextContent("High"); expect(trigger()).not.toHaveTextContent("Select effort");
    expect(trigger()).toHaveFocus();
  });
});
