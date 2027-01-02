import { memo, useEffect, useRef, useState, type ReactNode } from "react";
import { AlertTriangle, ChevronRight } from "lucide-react";
import { CopyButton } from "./CopyButton";
import { useNewLook } from "./look";
import { SentTime } from "./SentTime";
import type { Entry } from "./timeline";
import { copyable } from "./tools";
import { TranscriptRow, Usage, type RowContext } from "./TranscriptRow";
import {
  answerOf,
  doing,
  roomFor,
  spell,
  spent,
  stepWords,
  turnEnd,
  unchanged,
  type Part,
  type Turn,
  type TurnEnd,
} from "./turns";

const NO_PART: Part = { key: "none", steps: [], rest: [] };

/** A time that runs. It keeps the room of its widest value, so nothing beside it moves. */
export function Clock({ since }: { since: number }) {
  const [now, setNow] = useState(() => Date.now() / 1000);
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now() / 1000), 1000);
    return () => clearInterval(timer);
  }, []);
  // The server's clock may be a moment ahead.
  const seconds = Math.max(1, now - since);
  return (
    <span
      className="clock"
      title="Since your message"
      data-room={roomFor(seconds)}
    >
      <span>{spell(seconds)}</span>
    </span>
  );
}

/** What the agent does, or how the turn ended. */
function EndWords({
  end,
  turn,
  agent,
}: {
  end: TurnEnd;
  turn: Turn;
  agent: string;
}) {
  if (end.state === "waiting")
    return <span>{agent} waits for your answer</span>;
  if (end.state === "open") {
    const { verb, target } = doing(turn);
    return (
      <>
        {/* While it writes, the pen stands at the end of the text. */}
        {verb !== "Writing" && <i className="pen live" aria-hidden="true" />}
        {/* First, because it is the time of the turn and not of the step. */}
        {end.since !== undefined && <Clock since={end.since} />}
        <span className="line-act">
          {verb} {target && <code>{target}</code>}
        </span>
      </>
    );
  }
  const time = end.seconds === undefined ? "" : spell(end.seconds);
  if (end.state === "failed")
    return (
      <>
        <AlertTriangle size={14} aria-hidden="true" />
        <span>
          <b>{agent} failed</b>
          {time && ` after ${time}`}
        </span>
      </>
    );
  const [word, link] = {
    done: ["Finished", "in"],
    stopped: ["Stopped", "after"],
    broken: ["Broken off", "after"],
  }[end.state];
  return <span>{time ? `${word} ${link} ${time}` : word}</span>;
}

/** The line every turn ends in: open while the agent works, closed when it is done. */
export function TurnLine({
  end,
  turn,
  agent,
  children,
}: {
  end: TurnEnd;
  turn: Turn;
  agent: string;
  /** What can be done with the turn. */
  children?: ReactNode;
}) {
  return (
    <div className={`turn-line ${end.state}`}>
      <span className="line-words">
        <EndWords end={end} turn={turn} agent={agent} />
      </span>
      {turn.usage && (
        <span className="line-usage">
          <Usage row={turn.usage} />
        </span>
      )}
      {children}
      <i className="line-rule" aria-hidden="true" />
    </div>
  );
}

/** Steps that followed each other. In the new look they fold into one line when the agent
 * has gone on; all of them stay in the page. */
function Steps({
  steps,
  live,
  context,
}: {
  steps: readonly Entry[];
  live: boolean;
  context: RowContext;
}) {
  const isNew = useNewLook(),
    [chosen, setChosen] = useState<boolean | null>(null);
  const folds = isNew && steps.length > 1,
    open = !folds || (chosen ?? live),
    time = folds ? spent(steps) : undefined;
  return (
    <div className="log">
      {folds && (
        <button
          className="log-fold"
          aria-expanded={open}
          onClick={() => setChosen(!open)}
        >
          <ChevronRight size={16} aria-hidden="true" />
          <span>
            {stepWords(steps)}
            {time !== undefined && `, ${spell(time)}`}
          </span>
        </button>
      )}
      <div className="log-rows" hidden={!open}>
        {steps.map((row) => (
          <TranscriptRow key={row.key} row={row} context={context} />
        ))}
      </div>
    </div>
  );
}

/** What the user can do with the last message, when the session takes one. */
export type Again = {
  /** Sends it again, as it was. */
  send: (row: Entry) => void;
  /** Puts it into the message box. */
  edit: (row: Entry) => void;
};
const AGAIN_ABOUT =
  "Sends your message again, as a new one. What the agent did before stays.";
const EDIT_ABOUT =
  "Puts your message into the message box. It will be a new one; this one stays.";

/** One prompt and what came of it. Both looks have the same rows in the same order, so
 * changing the look keeps what was opened. */
export const TurnView = memo(
  TurnParts,
  (drawn, now) =>
    unchanged(drawn.turn, now.turn) &&
    drawn.active === now.active &&
    drawn.again === now.again &&
    drawn.context === now.context,
);

function TurnParts({
  turn,
  active,
  again,
  context,
}: {
  turn: Turn;
  /** The agent works, and this is the last turn. */
  active: boolean;
  /** Only for the last turn. */
  again?: Again;
  context: RowContext;
}) {
  const isNew = useNewLook(),
    view = useRef<HTMLDivElement>(null),
    end = isNew ? turnEnd(turn, active) : null,
    open = end?.state === "open" || end?.state === "waiting",
    answer = end && !open ? answerOf(turn) : "",
    // Right after a message is sent, the agent works but this turn is still the last one.
    writes = active && turn.stop === undefined,
    { prompt } = turn;
  const parts = end && !turn.parts.length ? [NO_PART] : turn.parts;
  return (
    <div
      ref={view}
      className={
        end?.state === "open" && doing(turn).verb === "Writing"
          ? "turn being-written"
          : "turn"
      }
    >
      {prompt && (
        <TranscriptRow
          row={prompt}
          context={context}
          actions={
            isNew &&
            again && (
              <button
                type="button"
                className="quiet-button"
                title={EDIT_ABOUT}
                onClick={() => again.edit(prompt)}
              >
                Edit and send again
              </button>
            )
          }
        />
      )}
      {parts.map((part, index) => {
        const last = index === parts.length - 1;
        return (
          <div key={part.key} className="part">
            {part.steps.length > 0 && (
              <Steps steps={part.steps} live={open && last} context={context} />
            )}
            <div className="say">
              {part.rest.map(
                (row, at) =>
                  // In the new look the line has it.
                  !(end && row === turn.usage) && (
                    <TranscriptRow
                      key={row.key}
                      row={row}
                      context={context}
                      live={writes && last && at === part.rest.length - 1}
                    />
                  ),
              )}
              {end && last && (
                <TurnLine end={end} turn={turn} agent={context.agent}>
                  {!open && (
                    <span className="line-actions">
                      {answer && (
                        <CopyButton
                          label="Copy answer"
                          text={() => copyable(answer)}
                          shown={() =>
                            [
                              ...view.current!.querySelectorAll(
                                ".message.assistant .message-copy",
                              ),
                            ].at(-1)
                          }
                        />
                      )}
                      {again && prompt && (
                        <button
                          type="button"
                          className="quiet-button"
                          title={AGAIN_ABOUT}
                          onClick={() => again.send(prompt)}
                        >
                          Try again
                        </button>
                      )}
                      {turn.ended !== undefined && <SentTime at={turn.ended} />}
                    </span>
                  )}
                </TurnLine>
              )}
            </div>
          </div>
        );
      })}
      {turn.after.map((row) => (
        <TranscriptRow key={row.key} row={row} context={context} />
      ))}
    </div>
  );
}
