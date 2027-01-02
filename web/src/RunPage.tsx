import {
  useCallback,
  useEffect,
  useId,
  useRef,
  useState,
  type RefObject,
} from "react";
import { RacePage } from "./RacePage";
import { RelayPage } from "./RelayPage";
import type { Question, RunContext } from "./RunParts";
import { runName } from "./runWords";
import { SignMark } from "./SessionList";
import type { Words } from "./sessionWords";
import { visible } from "./tools";
import { useRun } from "./useRun";

function Asking({
  question,
  working,
  error,
  covered,
  close,
}: {
  question: Question;
  working: boolean;
  error: string;
  /** Something lies over it, which Escape closes first. */
  covered: boolean;
  close: () => void;
}) {
  // What was said yes to can't be taken back, so the question stays until it is done: it
  // says so, and it has the place for what goes wrong.
  const box = useRef<HTMLElement>(null),
    titleId = useId(),
    textId = useId();
  useEffect(() => box.current?.focus({ preventScroll: true }), []);
  const leave = useRef(close);
  leave.current = () => {
    if (!working) close();
  };
  useEffect(() => {
    if (covered) return;
    // Before the page hears of it: Escape closes only what is on top.
    const escape = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || event.isComposing) return;
      event.preventDefault();
      event.stopImmediatePropagation();
      leave.current();
    };
    window.addEventListener("keydown", escape, true);
    return () => window.removeEventListener("keydown", escape, true);
  }, [covered]);
  return (
    <section
      ref={box}
      className="run-ask"
      role="alertdialog"
      aria-labelledby={titleId}
      aria-describedby={textId}
      tabIndex={-1}
    >
      <strong id={titleId} className="may-mark">
        {question.title}
      </strong>
      <div id={textId}>
        {question.warnings?.map((warning) => (
          <p key={warning} className="run-warning">
            {warning}
          </p>
        ))}
        <p>{question.text}</p>
      </div>
      {error && (
        <p className="run-fault" role="alert">
          {visible(error)}
        </p>
      )}
      <div className="run-ask-buttons">
        <button
          className="button primary"
          disabled={working}
          onClick={async () => {
            if (await question.act()) close();
            // The button was off for a moment, and lost the focus.
            else box.current?.focus({ preventScroll: true });
          }}
        >
          {working ? question.doing : question.yes}
        </button>
        <button className="button" disabled={working} onClick={close}>
          {question.no}
          <kbd aria-hidden="true">Esc</kbd>
        </button>
      </div>
    </section>
  );
}

/** A race or a relay as a page of its own, in the place of the conversation. The conversation
 * stays as it is behind it. */
export function RunPage({
  runId,
  context,
  title,
  covered,
  returnTo,
  changed,
}: {
  runId: string;
  context: RunContext;
  /** Before the run is loaded. */
  title: string;
  /** Something lies over the page, which Escape closes first. */
  covered: boolean;
  /** Where the focus goes when the page is left. */
  returnTo: RefObject<Element | null>;
  changed: () => void;
}) {
  const { run, lost, again, error, forgetError, working, act } = useRun(
    context.api,
    runId,
    changed,
  );
  const status = run?.status;
  const [state, setState] = useState<Words | null>(null),
    [question, setQuestion] = useState<Question | null>(null);
  const page = useRef<HTMLElement>(null),
    asked = useRef<{ by: Element | null; status?: string }>({ by: null });
  useEffect(() => {
    const before = document.activeElement;
    if (before && before !== document.body) returnTo.current = before;
    page.current?.focus({ preventScroll: true });
    return () => {
      // The page has left with the focus in it, unless the user is elsewhere by now.
      const at = document.activeElement,
        to = returnTo.current;
      if ((!at || at === document.body) && to instanceof HTMLElement)
        to.focus({ preventScroll: true });
    };
  }, [returnTo]);
  // A run changes under the user's hands: the button they used may go, or be switched off.
  // The page has the focus then, and not nothing.
  useEffect(() => {
    const box = page.current!;
    let held: Element | null = null;
    const hold = (event: FocusEvent) => {
      held = event.target as Element;
    };
    const watch = new MutationObserver(() => {
      const at = document.activeElement;
      if (!held || (at !== document.body && at !== held)) return;
      if (!held.isConnected) box.focus({ preventScroll: true });
      else if (held.matches(":disabled"))
        (held.closest<HTMLElement>(".run-ask") ?? box).focus({
          preventScroll: true,
        });
    });
    box.addEventListener("focusin", hold);
    watch.observe(box, {
      childList: true,
      subtree: true,
      attributeFilter: ["disabled"],
    });
    return () => {
      box.removeEventListener("focusin", hold);
      watch.disconnect();
    };
  }, []);
  const ask = useCallback(
    (next: Question) => {
      if (working) return;
      asked.current = { by: document.activeElement, status };
      forgetError();
      setQuestion(next);
    },
    [forgetError, status, working],
  );
  // A question about a race that has ended meanwhile, for example whether to stop it, has no
  // answer any more.
  const outdated =
    question !== null && !working && asked.current.status !== status;
  useEffect(() => {
    if (outdated) closeQuestion();
    // Only the end of the run closes it here.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [outdated]);
  function closeQuestion() {
    setQuestion(null);
    forgetError();
    const back = asked.current.by;
    // The button may be gone, for example after the race was kept.
    if (
      back instanceof HTMLElement &&
      back.isConnected &&
      !back.matches(":disabled")
    )
      back.focus({ preventScroll: true });
    else page.current?.focus({ preventScroll: true });
  }
  const name = run ? runName(run) : { title, whole: false },
    kind = run?.kind === "relay" ? "relay" : "race",
    Body = kind === "relay" ? RelayPage : RacePage;
  return (
    <section
      ref={page}
      className="run-page"
      role="region"
      aria-label={name.title}
      tabIndex={-1}
    >
      <header className="run-head">
        <h1>{visible(name.title)}</h1>
        <span className="run-state" data-sign={state?.sign} role="status">
          <SignMark sign={state?.sign} />
          <span>{state?.text}</span>
        </span>
        {run?.status === "running" && (
          <button
            className="button"
            onClick={() =>
              ask({
                title: `Stop this ${kind}?`,
                text:
                  kind === "race"
                    ? "Every agent that still works is stopped. A stopped race can’t keep an entry from here; the copies stay in their sessions."
                    : "The agent that works now is stopped, and no further round starts. The work so far stays in its session.",
                yes: `Stop ${kind}`,
                doing: "Stopping…",
                no: "Let it run",
                act: () => act("cancel"),
              })
            }
          >
            Stop {kind}
          </button>
        )}
      </header>
      <div className="run-body">
        {run ? (
          <>
            {!name.whole && (
              <div className="run-task">{visible(run.state.prompt)}</div>
            )}
            <Body
              run={run}
              context={context}
              act={act}
              onState={setState}
              ask={ask}
            />
            {lost && (
              <p className="run-fault" role="alert">
                Couldn’t read how it goes, so this may be out of date.{" "}
                {visible(lost)}
              </p>
            )}
          </>
        ) : lost ? (
          <div className="run-missing" role="alert">
            <strong>Couldn’t load this run</strong>
            <p>{visible(lost)}</p>
            <button className="button" onClick={again}>
              Try again
            </button>
          </div>
        ) : (
          <p className="run-why" role="status">
            Loading the run…
          </p>
        )}
      </div>
      {question && (
        <Asking
          question={question}
          working={working}
          error={error}
          covered={covered}
          close={closeQuestion}
        />
      )}
    </section>
  );
}
