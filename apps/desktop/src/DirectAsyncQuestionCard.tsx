import { useId, useLayoutEffect, useRef, useState, type KeyboardEvent } from "react";

export interface DirectAsyncQuestionGroup {
  readonly identity: string;
  readonly questions: readonly {
    readonly title: string;
    readonly options?: readonly string[] | null;
  }[];
}

interface Props {
  group: DirectAsyncQuestionGroup;
  disabled: boolean;
  onStageAnswer: (answers: string[]) => boolean | Promise<boolean>;
}

type Choice = { kind: "option"; index: number } | { kind: "text"; value: string } | null;
const MAX_ANSWER_LENGTH = 4000;

/** The owner validates the group and atomically checks its draft before staging. */
export function DirectAsyncQuestionCard(props: Props) {
  // Changed content under the same identity must also discard old local choices.
  const identity = JSON.stringify([props.group.identity, props.group.questions.map(question => [question.title, question.options ?? []])]);
  return <QuestionChoices key={identity} {...props} />;
}

function QuestionChoices({ group, disabled, onStageAnswer }: Props) {
  const id = useId();
  const [choices, setChoices] = useState<Choice[]>(() => group.questions.map(() => null));
  const [staged, setStaged] = useState(false);
  const [rejected, setRejected] = useState(false);
  const [unconfirmed, setUnconfirmed] = useState(false);
  const [pending, setPending] = useState(false);
  const staging = useRef(false);
  const live = useRef({ mounted: false, disabled, onStageAnswer });
  useLayoutEffect(() => {
    live.current = { mounted: true, disabled, onStageAnswer };
    return () => { live.current.mounted = false; };
  }, [disabled, onStageAnswer]);

  const answers = group.questions.map((question, index) => {
    const choice = choices[index];
    return choice?.kind === "option" ? question.options?.[choice.index] ?? "" : choice?.value ?? "";
  });
  const complete = answers.length > 0 && answers.every(answer => answer.trim().length > 0);
  const locked = disabled || pending || staged || unconfirmed;
  function choose(index: number, choice: Choice) {
    if (!live.current.mounted || live.current.disabled || staging.current) return;
    if (choice?.kind === "text" && choice.value.length > MAX_ANSWER_LENGTH) return;
    setChoices(previous => previous.map((value, position) => position === index ? choice : value));
    setRejected(false);
  }
  async function stage() {
    if (!live.current.mounted || live.current.disabled || staging.current || !complete) return;
    // Keep one attempt through evidence validation and its final draft update.
    // The parent must fence the mutation against its current selection/draft.
    staging.current = true;
    setPending(true);
    setRejected(false);
    let accepted = false;
    try { accepted = await live.current.onStageAnswer([...answers]) === true; }
    catch {
      // The owner may have changed the draft before rejection. Preserve the
      // latch: neither failure nor success is confirmed, and retry could duplicate.
      if (live.current.mounted) { setPending(false); setUnconfirmed(true); }
      return;
    }
    if (!live.current.mounted) return;
    if (!accepted) staging.current = false;
    setPending(false);
    setStaged(accepted);
    setRejected(!accepted);
  }
  function keepInputLocal(event: KeyboardEvent<HTMLInputElement>) {
    // Enter in an answer must not submit an enclosing conversation composer.
    if (event.key === "Enter") { event.preventDefault(); event.stopPropagation(); }
  }

  return <section className="dc-request" aria-label="Questions for your draft">
    <h3>Saved questions</h3>
    <p>These questions came from this earlier message. Add your answers to the draft, then review it before sending.</p>
    {group.questions.map((question, index) => <fieldset key={index} disabled={locked}>
      <legend>{question.title}</legend>
      {question.options?.map((option, optionIndex) => <label className="dc-answer-option" key={optionIndex}>
        <input type="radio" name={`${id}-question-${index}`} checked={choices[index]?.kind === "option" && choices[index].index === optionIndex}
          onChange={() => choose(index, { kind: "option", index: optionIndex })} onKeyDown={keepInputLocal} />
        <span>{option}</span>
      </label>)}
      <label className="dc-answer-text">{question.options?.length ? "Or write an answer" : "Your answer"}
        <input type="text" maxLength={MAX_ANSWER_LENGTH} value={choices[index]?.kind === "text" ? choices[index].value : ""}
          onChange={event => choose(index, { kind: "text", value: event.target.value })} onKeyDown={keepInputLocal} />
      </label>
    </fieldset>)}
    <div className="dc-request-actions"><button type="button" disabled={locked || !complete} onClick={stage}>Add answer to draft</button></div>
    {pending && <p role="status">Checking the original question…</p>}
    {staged && <p role="status">Added to draft</p>}
    {rejected && <p role="status">The answer was not added to the draft.</p>}
    {unconfirmed && <p role="status">The draft update could not be confirmed. Check the draft before continuing.</p>}
  </section>;
}
