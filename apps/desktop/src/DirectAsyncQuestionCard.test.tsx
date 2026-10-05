import { act, fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { DirectAsyncQuestionCard, type DirectAsyncQuestionGroup } from "./DirectAsyncQuestionCard";

const group: DirectAsyncQuestionGroup = {
  identity: "project-a/chat-a/turn-a/question-a",
  questions: [
    { title: "Which approach?", options: ["Keep the API", "Change the API"] },
    { title: "What should the check cover?", options: null },
  ],
};
const single: DirectAsyncQuestionGroup = { identity: "one", questions: [{ title: "Which approach?", options: ["Keep the API", "Change the API"] }] };
const button = () => screen.getByRole("button", { name: "Add answer to draft" });
const choice = () => screen.getByRole("radio", { name: "Keep the API" });
const freeText = () => within(screen.getByRole("group", { name: "Which approach?" })).getByRole("textbox");
function deferred() {
  let resolve!: (accepted: boolean) => void;
  let reject!: (reason: Error) => void;
  const promise = new Promise<boolean>((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
}

describe("DirectAsyncQuestionCard", () => {
  it("starts without selections and stages all exact answers only on the explicit button", async () => {
    const stage = vi.fn(() => true);
    render(<DirectAsyncQuestionCard group={group} disabled={false} onStageAnswer={stage} />);
    expect(screen.getAllByRole("radio").every(radio => !(radio as HTMLInputElement).checked)).toBe(true);
    expect(screen.getAllByRole("textbox")).toHaveLength(2);
    expect(button()).toBeDisabled();
    expect(stage).not.toHaveBeenCalled();
    await userEvent.click(choice());
    expect(button()).toBeDisabled();
    const check = within(screen.getByRole("group", { name: "What should the check cover?" })).getByRole("textbox");
    await userEvent.type(check, "  Unicode 🦀 and spacing  ");
    expect(button()).toBeEnabled();
    expect(stage).not.toHaveBeenCalled();
    await userEvent.click(button());
    expect(stage).toHaveBeenCalledExactlyOnceWith(["Keep the API", "  Unicode 🦀 and spacing  "]);
    expect(screen.getByRole("status")).toHaveTextContent("Added to draft");
    expect(screen.queryByText(/^Answered$/)).not.toBeInTheDocument();
  });

  it("allows free text for option questions and clears the alternate selection", async () => {
    const stage = vi.fn(() => true);
    render(<DirectAsyncQuestionCard group={single} disabled={false} onStageAnswer={stage} />);
    await userEvent.click(choice());
    await userEvent.type(freeText(), "Use a third approach");
    expect(choice()).not.toBeChecked();
    await userEvent.click(choice());
    expect(freeText()).toHaveValue("");
    await userEvent.type(freeText(), "Exact custom answer");
    await userEvent.click(button());
    expect(stage).toHaveBeenCalledExactlyOnceWith(["Exact custom answer"]);
  });

  it("rejects blank answers and keeps Enter in an input out of an enclosing form", async () => {
    const stage = vi.fn(() => true), submit = vi.fn((event: React.FormEvent) => event.preventDefault());
    render(<form onSubmit={submit}><DirectAsyncQuestionCard group={single} disabled={false} onStageAnswer={stage} /><button type="submit">Send message</button></form>);
    await userEvent.type(freeText(), "   ");
    expect(button()).toBeDisabled();
    await userEvent.type(freeText(), "Ready{Enter}");
    expect(stage).not.toHaveBeenCalled();
    expect(submit).not.toHaveBeenCalled();
    await userEvent.tab();
    expect(button()).toHaveFocus();
    await userEvent.keyboard("{Enter}");
    expect(stage).toHaveBeenCalledExactlyOnceWith(["   Ready"]);
    expect(submit).not.toHaveBeenCalled();
  });

  it("does not stage through disabled controls, including a previously enabled button", async () => {
    const stage = vi.fn(() => true);
    const view = render(<DirectAsyncQuestionCard group={single} disabled onStageAnswer={stage} />);
    await userEvent.click(choice());
    await userEvent.type(freeText(), "Ignored");
    expect(choice()).not.toBeChecked();
    expect(freeText()).toHaveValue("");
    view.rerender(<DirectAsyncQuestionCard group={single} disabled={false} onStageAnswer={stage} />);
    await userEvent.click(choice());
    const previousButton = button();
    view.rerender(<DirectAsyncQuestionCard group={single} disabled onStageAnswer={stage} />);
    fireEvent.click(previousButton);
    expect(stage).not.toHaveBeenCalled();
    expect(button()).toBeDisabled();
  });

  it("resets choices for a changed group or changed content and discards detached controls", async () => {
    const stage = vi.fn(() => true);
    const view = render(<DirectAsyncQuestionCard group={single} disabled={false} onStageAnswer={stage} />);
    await userEvent.click(choice());
    const previousButton = button();
    view.rerender(<DirectAsyncQuestionCard group={{ ...single, identity: "two" }} disabled={false} onStageAnswer={stage} />);
    expect(choice()).not.toBeChecked();
    expect(button()).toBeDisabled();
    fireEvent.click(previousButton);
    expect(stage).not.toHaveBeenCalled();
    await userEvent.type(freeText(), "Old question's answer");
    view.rerender(<DirectAsyncQuestionCard group={{ identity: "two", questions: [{ title: "New question?" }] }} disabled={false} onStageAnswer={stage} />);
    expect(screen.getByRole("textbox")).toHaveValue("");
    expect(button()).toBeDisabled();
    expect(stage).not.toHaveBeenCalled();
  });

  it("preserves choices across equivalent readonly group snapshots without automatically staging", async () => {
    const stage = vi.fn(() => true);
    const view = render(<DirectAsyncQuestionCard group={group} disabled={false} onStageAnswer={stage} />);
    await userEvent.click(choice());
    const check = within(screen.getByRole("group", { name: "What should the check cover?" })).getByRole("textbox");
    await userEvent.type(check, "Preserve this answer");
    view.rerender(<DirectAsyncQuestionCard group={{ identity: group.identity, questions: [
      { options: [...group.questions[0].options!], title: group.questions[0].title },
      { title: group.questions[1].title },
    ] }} disabled={false} onStageAnswer={stage} />);
    expect(choice()).toBeChecked();
    expect(within(screen.getByRole("group", { name: "What should the check cover?" })).getByRole("textbox")).toHaveValue("Preserve this answer");
    expect(stage).not.toHaveBeenCalled();
  });

  it("does not claim staging after rejection and allows an explicit corrected retry", async () => {
    const stage = vi.fn().mockReturnValueOnce(false).mockReturnValueOnce(true);
    render(<DirectAsyncQuestionCard group={single} disabled={false} onStageAnswer={stage} />);
    await userEvent.click(choice());
    await userEvent.click(button());
    expect(screen.queryByText("Added to draft")).not.toBeInTheDocument();
    expect(screen.getByRole("status")).toHaveTextContent("The answer was not added");
    expect(button()).toBeEnabled();
    await userEvent.type(freeText(), "Revised answer");
    expect(stage).toHaveBeenCalledOnce();
    await userEvent.click(button());
    expect(stage).toHaveBeenLastCalledWith(["Revised answer"]);
    expect(stage).toHaveBeenCalledTimes(2);
    expect(screen.getByRole("status")).toHaveTextContent("Added to draft");
  });

  it("stages at most once despite double clicks, reentrant clicks, and rerenders", async () => {
    const stage = vi.fn(() => { fireEvent.click(button()); return true; });
    const view = render(<DirectAsyncQuestionCard group={single} disabled={false} onStageAnswer={stage} />);
    await userEvent.click(choice());
    await userEvent.dblClick(button());
    expect(stage).toHaveBeenCalledExactlyOnceWith(["Keep the API"]);
    view.rerender(<DirectAsyncQuestionCard group={single} disabled={false} onStageAnswer={stage} />);
    fireEvent.click(button());
    expect(stage).toHaveBeenCalledOnce();
    expect(button()).toBeDisabled();
    expect(choice()).toBeDisabled();
    expect(freeText()).toBeDisabled();
  });

  it("keeps a mutation followed by a thrown callback unconfirmed without staging twice", async () => {
    const draft: string[][] = [];
    const stage = vi.fn((answers: string[]) => { draft.push(answers); throw Error("Interrupted after draft update"); });
    const view = render(<DirectAsyncQuestionCard group={single} disabled={false} onStageAnswer={stage} />);
    await userEvent.click(choice());
    await userEvent.click(button());
    expect(draft).toEqual([["Keep the API"]]);
    expect(screen.getByRole("status")).toHaveTextContent("could not be confirmed");
    expect(screen.queryByText("Added to draft")).not.toBeInTheDocument();
    expect(screen.queryByText("The answer was not added to the draft.")).not.toBeInTheDocument();
    view.rerender(<DirectAsyncQuestionCard group={single} disabled={false} onStageAnswer={stage} />);
    fireEvent.click(button());
    expect(stage).toHaveBeenCalledOnce();
    expect(button()).toBeDisabled();
    expect(choice()).toBeDisabled();
    expect(freeText()).toBeDisabled();
    view.rerender(<DirectAsyncQuestionCard group={{ ...single, identity: "new-question" }} disabled={false} onStageAnswer={stage} />);
    expect(screen.queryByRole("status")).not.toBeInTheDocument();
    expect(choice()).not.toBeChecked();
    expect(choice()).toBeEnabled();
    expect(stage).toHaveBeenCalledOnce();
  });

  it("keeps one attempt pending until validation accepts, without duplicate clicks or edits", async () => {
    const validation = deferred();
    const stage = vi.fn(() => validation.promise);
    const view = render(<DirectAsyncQuestionCard group={single} disabled={false} onStageAnswer={stage} />);
    await userEvent.click(choice());
    await userEvent.dblClick(button());
    expect(screen.getByRole("status")).toHaveTextContent("Checking the original question…");
    expect(screen.queryByText("Added to draft")).not.toBeInTheDocument();
    expect(button()).toBeDisabled();
    expect(choice()).toBeDisabled();
    expect(freeText()).toBeDisabled();
    fireEvent.change(freeText(), { target: { value: "Cannot replace pending answer" } });
    expect(choice()).toBeChecked();
    expect(freeText()).toHaveValue("");
    view.rerender(<DirectAsyncQuestionCard group={single} disabled={false} onStageAnswer={stage} />);
    fireEvent.click(button());
    expect(stage).toHaveBeenCalledExactlyOnceWith(["Keep the API"]);
    await act(async () => validation.resolve(true));
    expect(screen.getByRole("status")).toHaveTextContent("Added to draft");
    expect(button()).toBeDisabled();
    fireEvent.click(button());
    expect(stage).toHaveBeenCalledOnce();
  });

  it("allows a new explicit attempt only after asynchronous validation safely declines", async () => {
    const validation = deferred();
    const stage = vi.fn().mockReturnValueOnce(validation.promise).mockResolvedValueOnce(true);
    render(<DirectAsyncQuestionCard group={single} disabled={false} onStageAnswer={stage} />);
    await userEvent.click(choice());
    await userEvent.click(button());
    await act(async () => validation.resolve(false));
    expect(screen.getByRole("status")).toHaveTextContent("The answer was not added");
    expect(button()).toBeEnabled();
    expect(choice()).toBeEnabled();
    expect(stage).toHaveBeenCalledOnce();
    await userEvent.type(freeText(), "Revalidated answer");
    await userEvent.click(button());
    expect(stage).toHaveBeenLastCalledWith(["Revalidated answer"]);
    expect(stage).toHaveBeenCalledTimes(2);
    expect(screen.getByRole("status")).toHaveTextContent("Added to draft");
  });

  it("keeps a rejected promise unconfirmed and latched even if the owner already changed the draft", async () => {
    const validation = deferred(), draft: string[][] = [];
    const stage = vi.fn((answers: string[]) => { draft.push(answers); return validation.promise; });
    render(<DirectAsyncQuestionCard group={single} disabled={false} onStageAnswer={stage} />);
    await userEvent.click(choice());
    await userEvent.click(button());
    await act(async () => validation.reject(Error("Draft reply lost")));
    expect(screen.getByRole("status")).toHaveTextContent("could not be confirmed");
    expect(screen.queryByText("Added to draft")).not.toBeInTheDocument();
    expect(screen.queryByText("The answer was not added to the draft.")).not.toBeInTheDocument();
    expect(button()).toBeDisabled();
    expect(freeText()).toBeDisabled();
    fireEvent.click(button());
    expect(stage).toHaveBeenCalledOnce();
    expect(draft).toEqual([["Keep the API"]]);
  });

  it.each(["accept", "decline", "reject"] as const)("ignores an old group's %s completion while the new group's validation is pending", async outcome => {
    const old = deferred(), current = deferred();
    const stage = vi.fn().mockReturnValueOnce(old.promise).mockReturnValueOnce(current.promise);
    const view = render(<DirectAsyncQuestionCard group={single} disabled={false} onStageAnswer={stage} />);
    await userEvent.click(choice());
    await userEvent.click(button());
    view.rerender(<DirectAsyncQuestionCard group={{ ...single, identity: "new-group" }} disabled={false} onStageAnswer={stage} />);
    expect(screen.queryByRole("status")).not.toBeInTheDocument();
    expect(choice()).not.toBeChecked();
    await userEvent.type(freeText(), "New group's answer");
    await userEvent.click(button());
    await act(async () => { if (outcome === "reject") old.reject(Error("Old reply lost")); else old.resolve(outcome === "accept"); });
    expect(screen.getByRole("status")).toHaveTextContent("Checking the original question…");
    expect(freeText()).toHaveValue("New group's answer");
    expect(button()).toBeDisabled();
    expect(stage).toHaveBeenCalledTimes(2);
    await act(async () => current.resolve(true));
    expect(screen.getByRole("status")).toHaveTextContent("Added to draft");
  });

  it("ignores the original completion after unmount and remount with the same identity", async () => {
    const old = deferred(), current = deferred();
    const stage = vi.fn().mockReturnValueOnce(old.promise).mockReturnValueOnce(current.promise);
    const original = render(<DirectAsyncQuestionCard group={single} disabled={false} onStageAnswer={stage} />);
    await userEvent.click(choice());
    await userEvent.click(button());
    original.unmount();
    render(<DirectAsyncQuestionCard group={single} disabled={false} onStageAnswer={stage} />);
    await userEvent.type(freeText(), "Current draft answer");
    await userEvent.click(button());
    await act(async () => old.resolve(true));
    expect(screen.getByRole("status")).toHaveTextContent("Checking the original question…");
    expect(freeText()).toHaveValue("Current draft answer");
    await act(async () => current.resolve(false));
    expect(screen.getByRole("status")).toHaveTextContent("The answer was not added");
    expect(stage).toHaveBeenCalledTimes(2);
  });

  it("bounds free-text answers to 4000 characters", async () => {
    const stage = vi.fn(() => true);
    render(<DirectAsyncQuestionCard group={single} disabled={false} onStageAnswer={stage} />);
    expect(freeText()).toHaveAttribute("maxlength", "4000");
    const answer = "a".repeat(4000);
    fireEvent.change(freeText(), { target: { value: answer } });
    fireEvent.change(freeText(), { target: { value: answer + "b" } });
    expect(freeText()).toHaveValue(answer);
    await userEvent.click(button());
    expect(stage).toHaveBeenCalledExactlyOnceWith([answer]);
  });
});
