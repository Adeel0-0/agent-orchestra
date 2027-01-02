import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { ArrowDown } from "lucide-react";
import type { StreamEvent } from "./types";
import { useNewLook } from "./look";
import { timeline } from "./timeline";
import type { RowContext } from "./TranscriptRow";
import { TurnView, type Again } from "./TurnView";
import { turnEnd, turns } from "./turns";

/** Closer to the end than this, the page follows what is new. */
const NEAR_PX = 120;

export function Transcript({
  events,
  player,
  agent,
  author,
  api,
  sid,
  onError,
  onAnswered,
  active,
  restore,
  again,
}: RowContext & {
  events: StreamEvent[];
  active: boolean;
  /** Where the user was reading, when they come back; null follows the end. */
  restore: number | null;
  /** What can be done with the last message; nothing where the session takes none. */
  again: Again | null;
}) {
  const isNew = useNewLook();
  const all = useMemo(() => turns(events, timeline(events)), [events]);
  const scroller = useRef<HTMLDivElement>(null),
    near = useRef(true),
    /** The message at the top, and how far from it, for when the look changes. */
    reading = useRef<{ row: string; top: number } | null>(null);
  const [showJump, setShowJump] = useState(false);
  const latest = all.at(-1),
    // Sent, but the agent hasn't got it yet: the last turn there is, is over.
    starting =
      isNew && active && !(latest && turnEnd(latest, true)?.state === "open");
  const back = useRef(restore);
  // The same one as long as nothing in it changes, so that a turn that is over isn't drawn
  // again for every letter that the user or the agent writes.
  const told = useRef({ onError, onAnswered, again });
  told.current = { onError, onAnswered, again };
  const context = useMemo<RowContext>(
    () => ({
      player,
      agent,
      author,
      api,
      sid,
      onError: (text) => told.current.onError(text),
      onAnswered: (...answer) => told.current.onAnswered?.(...answer),
    }),
    [player, agent, author, api, sid],
  );
  const lastAgain = useMemo<Again>(
    () => ({
      send: (row) => told.current.again?.send(row),
      edit: (row) => told.current.again?.edit(row),
    }),
    [],
  );
  const messages = () => [
    ...scroller.current!.querySelectorAll<HTMLElement>("[data-row]"),
  ];
  const topOf = (element: Element) =>
    element.getBoundingClientRect().top -
    scroller.current!.getBoundingClientRect().top;
  const toEnd = () => {
    if (scroller.current)
      scroller.current.scrollTop = scroller.current.scrollHeight;
  };
  useEffect(() => {
    near.current = true;
    setShowJump(false);
  }, [sid]);
  // Before the browser paints: a scroll event that comes in between would find new text below
  // and take it for the user having scrolled up.
  useLayoutEffect(() => {
    if (back.current !== null && events.length && scroller.current) {
      near.current = false;
      scroller.current.scrollTop = back.current;
      back.current = null;
      return;
    }
    if (near.current && scroller.current) toEnd();
    else setShowJump(true);
  }, [events]);
  // The other look has other heights: the same message stays at the top.
  const drawn = useRef(isNew);
  useLayoutEffect(() => {
    if (drawn.current === isNew) return;
    drawn.current = isNew;
    const place = reading.current,
      row =
        place &&
        messages().find((element) => element.dataset.row === place.row);
    if (near.current) toEnd();
    else if (row) scroller.current!.scrollTop += topOf(row) - place.top;
  }, [isNew]);
  useEffect(() => {
    if (!isNew) return;
    let gone = false;
    // The letters come a moment after the page, and lines may break elsewhere then.
    void document.fonts.ready.then(() => {
      if (!gone && near.current && back.current === null) toEnd();
    });
    return () => {
      gone = true;
    };
  }, [isNew]);
  return (
    <div className="transcript-wrap">
      <div
        className="transcript"
        ref={scroller}
        onScroll={() => {
          const element = scroller.current!;
          near.current =
            element.scrollHeight - element.scrollTop - element.clientHeight <
            NEAR_PX;
          if (near.current) setShowJump(false);
          const first = messages().find(
            (row) => topOf(row) + row.offsetHeight > 0,
          );
          reading.current = first
            ? { row: first.dataset.row!, top: topOf(first) }
            : null;
        }}
      >
        <div className="transcript-content">
          {all.length === 0 && (
            <div className="conversation-empty">
              <span className="conversation-mark">◎</span>
              <h2>What are we working on?</h2>
              <p>
                Ask your agent to explore the project, make a change, or check
                its work.
              </p>
              <p className="quiet">
                Actions and changes will appear here as they happen.
              </p>
            </div>
          )}
          {all.map((turn, index) => (
            <TurnView
              key={turn.key}
              turn={turn}
              active={active && index === all.length - 1}
              again={again && index === all.length - 1 ? lastAgain : undefined}
              context={context}
            />
          ))}
          {starting && (
            <div className="turn-line open">
              <span className="line-words">
                <i className="pen live" aria-hidden="true" />
                <span>Starting</span>
              </span>
              <i className="line-rule" aria-hidden="true" />
            </div>
          )}
          {active && (
            <div className="thinking" role="status">
              <span className="thinking-dots" />
              Working on this turn…
            </div>
          )}
        </div>
      </div>
      {showJump && (
        <button
          className="jump-latest button"
          onClick={() => {
            near.current = true;
            scroller.current?.scrollTo({ top: scroller.current.scrollHeight });
            setShowJump(false);
          }}
        >
          <ArrowDown size={14} />
          Latest messages
        </button>
      )}
    </div>
  );
}
