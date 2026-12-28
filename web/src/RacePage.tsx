import {
  memo,
  useCallback,
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { Check } from "lucide-react";
import { DiffLines } from "./DiffFiles";
import {
  AgentWords,
  CheckResult,
  RunWords,
  type RunContext,
  type RunParts,
} from "./RunParts";
import {
  entrants,
  lastWords,
  merging,
  raceNext,
  raceState,
  type Entrant,
} from "./runWords";
import { SignMark } from "./SessionList";
import type { FileDiff } from "./timeline";
import { visible } from "./tools";
import { Clock, TurnLine } from "./TurnView";
import { spell, turnEnd, type TurnEnd } from "./turns";
import type { Run } from "./types";
import { useMember, useMemberDiff, type MemberDiff } from "./useRun";

/** What the whole race has to know of one entrant. */
type Standing = {
  end: TurnEnd | null;
  checking: boolean;
  closed: "merged" | "discarded" | null;
  /** The changes were read, and there are none. */
  empty: boolean;
};
const UNKNOWN: Standing = {
  end: null,
  checking: false,
  closed: null,
  empty: false,
};
const OPEN = ["open", "waiting"];
const plural = (count: number, word: string) =>
  `${count} ${word}${count === 1 ? "" : "s"}`;

/** The button that keeps an entrant, or what became of the entrant. */
function Keep({
  run,
  entrant,
  standing,
  why,
  named,
  keep,
  answer,
}: {
  run: Run;
  entrant: Entrant;
  standing: Standing;
  /** The sentence that says when one can be kept. */
  why: string;
  /** The element with the entrant's name: every entrant has the same button. */
  named: string;
  keep: (entrant: Entrant) => void;
  answer: RunContext["answer"];
}) {
  const { status, state } = run;
  if (status === "kept")
    return state.winner === entrant.member.session_id ? (
      <span className="run-fate kept">
        <Check size={14} aria-hidden="true" />
        <span>Kept</span>
      </span>
    ) : (
      <span className="run-fate">
        {standing.closed === "discarded" ? "Deleted" : "Not kept"}
      </span>
    );
  if (standing.end?.state === "waiting")
    return (
      // Another button than the one below: it must not turn into it under the user's hands.
      <button
        key="answer"
        className="button"
        aria-describedby={named}
        onClick={() => answer(run, entrant.member)}
      >
        Answer
      </button>
    );
  if (!["running", "done", "keeping"].includes(status)) return null;
  const reason =
    standing.closed !== null
      ? `Its copy was ${standing.closed} already`
      : standing.empty
        ? "It changed nothing, so there is nothing to merge"
        : status !== "done"
          ? "Not yet"
          : standing.end === null
            ? "How it ended isn’t loaded yet"
            : "";
  return (
    <button
      key="keep"
      className="button"
      disabled={reason !== ""}
      title={reason || undefined}
      aria-describedby={`${named} ${why}`}
      onClick={() => keep(entrant)}
    >
      Keep this one
    </button>
  );
}

function Counts({ files }: { files: readonly FileDiff[] }) {
  const sum = (of: "added" | "removed") =>
    files.reduce((total, file) => total + file[of], 0);
  return (
    <span className="counts">
      <span className="add-count">+{sum("added")}</span>{" "}
      <span className="remove-count">−{sum("removed")}</span>
    </span>
  );
}

/** The changes in a few words, for the list of facts. */
function Amount({
  diff,
  standing,
  again,
}: {
  diff: MemberDiff;
  standing: Standing;
  again: () => void;
}) {
  if (standing.closed)
    return (
      <span>
        {standing.closed === "merged"
          ? "Merged, its copy was removed"
          : "Its copy was deleted"}
      </span>
    );
  if (diff.state === "none")
    return (
      <span>
        {standing.end && OPEN.includes(standing.end.state)
          ? "Still changing files"
          : ""}
      </span>
    );
  if (diff.state === "loading") return <span>Reading its changes…</span>;
  if (diff.state === "failed")
    return (
      <span title={visible(diff.error)}>
        Couldn’t read its changes{" "}
        <button className="link-button" onClick={again}>
          Try again
        </button>
      </span>
    );
  const count = diff.files.length + diff.untracked.length;
  if (!count) return <span>Changed nothing</span>;
  return (
    <span>
      {diff.truncated && "At least "}
      {plural(count, "file")}{" "}
      {diff.files.length > 0 && <Counts files={diff.files} />}
    </span>
  );
}

/** Its files, and the lines of the chosen one. */
function LaneDiff({
  diff,
  standing,
  picked,
  pick,
  name,
}: {
  diff: MemberDiff;
  standing: Standing;
  /** The file chosen last, in any entrant: the same one is easy to compare. */
  picked: string;
  pick: (path: string) => void;
  name: string;
}) {
  const files = diff.state === "ready" && !standing.closed ? diff.files : [],
    untracked =
      diff.state === "ready" && !standing.closed ? diff.untracked : [],
    shown = files.find((file) => file.path === picked) ?? files[0];
  const works = standing.end && OPEN.includes(standing.end.state);
  return (
    <>
      <ul className="lane-files" aria-label={`Files of ${name}`}>
        {files.map((file) => {
          const cut = file.path.lastIndexOf("/") + 1;
          return (
            <li key={file.path}>
              <button
                aria-pressed={file === shown}
                title={visible(file.path)}
                onClick={() => pick(file.path)}
              >
                <span className="lane-path">
                  <span className="file-folder">
                    {visible(file.path.slice(0, cut))}
                  </span>
                  <span>{visible(file.path.slice(cut))}</span>
                </span>
                <Counts files={[file]} />
              </button>
            </li>
          );
        })}
        {untracked.map((path) => (
          <li key={path} className="lane-new">
            <span className="lane-path" title={visible(path)}>
              {visible(path)}
            </span>
            <span>New file</span>
          </li>
        ))}
      </ul>
      {shown ? (
        <div
          key={shown.path}
          className="lane-diff diff-view all"
          role="region"
          aria-label={`${name}, ${visible(shown.path)}`}
          tabIndex={0}
        >
          <DiffLines file={shown} />
          {diff.state === "ready" && diff.truncated && (
            <p className="lane-none">
              This diff is too large to show in full. Read the rest in your Git
              client.
            </p>
          )}
        </div>
      ) : (
        <p className="lane-diff lane-none">
          {works
            ? "Its changes show here when it finishes."
            : untracked.length > 0
              ? "Only new files. Their lines can be read here once they are committed."
              : diff.state === "ready" && diff.noBase
                ? "There is no commit to compare with."
                : ""}
        </p>
      )}
    </>
  );
}

/** What it said last. A column shows the start of a long answer, and the rest on demand. */
function LaneWords({
  errors,
  text,
  named,
}: {
  errors: readonly string[];
  text: string;
  named: string;
}) {
  const box = useRef<HTMLDivElement>(null),
    [cut, setCut] = useState(false),
    [whole, setWhole] = useState(false);
  useEffect(() => {
    const element = box.current!;
    const measure = () =>
      setCut(element.scrollHeight > element.clientHeight + 1);
    const watch = new ResizeObserver(measure);
    watch.observe(element);
    for (const child of element.children) watch.observe(child);
    measure();
    return () => watch.disconnect();
  }, [errors.length, text]);
  return (
    <div className="lane-words">
      <div
        ref={box}
        className="lane-text"
        data-cut={(cut && !whole) || undefined}
        data-whole={whole || undefined}
      >
        {errors.map((error, index) => (
          <p key={index}>{error}</p>
        ))}
        {text && <AgentWords text={text} />}
      </div>
      {(cut || whole) && (
        <button
          className="link-button"
          aria-expanded={whole}
          aria-describedby={named}
          onClick={() => setWhole(!whole)}
        >
          {whole ? "Show less" : "Show the whole answer"}
        </button>
      )}
    </div>
  );
}

/** One entrant: its own connection, and its changes once it has ended. */
const Lane = memo(function Lane({
  run,
  entrant,
  context,
  shown,
  why,
  picked,
  pick,
  keep,
  report,
}: {
  run: Run;
  entrant: Entrant;
  context: RunContext;
  /** Chosen in the list, which narrow windows have instead of columns. */
  shown: boolean;
  why: string;
  picked: string;
  pick: (path: string) => void;
  keep: (entrant: Entrant) => void;
  report: (sid: string, standing: Standing) => void;
}) {
  const { member, name, before } = entrant,
    sid = member.session_id;
  const { known, turns, active, check, closed, offline } = useMember(
    context.api,
    sid,
  );
  const turn = turns.at(-1),
    end = turn ? turnEnd(turn, active) : null,
    ended = end !== null && !OPEN.includes(end.state);
  const result = run.state.verify[sid];
  // After its turn, and once more after the check, which may have changed files.
  const [diff, again] = useMemberDiff(
    context.api,
    sid,
    ended && !closed ? `${turn!.key} ${Boolean(result)}` : null,
  );
  const empty =
    diff.state === "ready" && !diff.files.length && !diff.untracked.length;
  const endKey = JSON.stringify(end),
    checking = Boolean(check?.running) && run.status === "running";
  const standing = useMemo<Standing>(
    () => ({
      end: JSON.parse(endKey) as TurnEnd | null,
      checking,
      closed,
      empty,
    }),
    [endKey, checking, closed, empty],
  );
  useEffect(() => report(sid, standing), [report, sid, standing]);
  const { text, errors } = lastWords(turn),
    named = useId();
  return (
    <section className="lane" aria-label={name} data-shown={shown}>
      <div className="lane-head">
        <h2 id={named}>{name}</h2>
        <Keep
          run={run}
          entrant={entrant}
          standing={standing}
          why={why}
          named={named}
          keep={keep}
          answer={context.answer}
        />
      </div>
      <ul className="lane-facts">
        <li>
          <CheckResult result={result} last={check} />
        </li>
        <li>
          <Amount diff={diff} standing={standing} again={again} />
          <button
            className="link-button"
            aria-describedby={named}
            onClick={() => context.openSession(run, member)}
          >
            Open session
          </button>
        </li>
        {(member.model || before.length > 0) && (
          <li>
            {member.model && <span>{visible(member.model)}</span>}
            {before.length > 0 && (
              <span>
                Took over from{" "}
                {before.map((old) => context.agentName(old.player)).join(", ")}{" "}
                after a usage limit
              </span>
            )}
          </li>
        )}
      </ul>
      <LaneWords errors={errors} text={text} named={named} />
      <div className="lane-line">
        {turn && end ? (
          <TurnLine end={end} turn={turn} agent={name} />
        ) : (
          <p className="run-why">
            {offline
              ? "Connection lost. Trying again…"
              : known
                ? "Starting"
                : "Loading…"}
          </p>
        )}
        {offline && turn && (
          <p className="run-why">
            Connection lost. This is how it was last seen.
          </p>
        )}
      </div>
      <LaneDiff
        diff={diff}
        standing={standing}
        picked={picked}
        pick={pick}
        name={name}
      />
    </section>
  );
});

/** One entrant in a line, where the window is too narrow for columns. */
function Slip({
  entrant,
  standing,
  result,
  shown,
  show,
  named,
  children,
}: {
  entrant: Entrant;
  standing: Standing;
  result: { ok: boolean } | undefined;
  shown: boolean;
  show: () => void;
  named: string;
  children: ReactNode;
}) {
  const { end, checking } = standing,
    failed = end?.state === "failed";
  return (
    <li className="slip" data-shown={shown}>
      <button className="slip-open" aria-pressed={shown} onClick={show}>
        <span className="slip-sign">
          <SignMark
            sign={
              end?.state === "open"
                ? "pen"
                : end?.state === "done"
                  ? "end"
                  : failed
                    ? "fault"
                    : undefined
            }
          />
        </span>
        <span id={named} className="slip-name">
          {entrant.name}
        </span>
        <span
          className={`run-check ${result ? (result.ok ? "passed" : "failed") : ""}`}
        >
          {result
            ? `Check ${result.ok ? "passed" : "failed"}`
            : checking
              ? "Being checked"
              : "Not checked"}
        </span>
        <span className={`slip-state ${failed ? "failed" : ""}`}>
          {end === null ? (
            "…"
          ) : end.state === "open" ? (
            <>
              Working {end.since !== undefined && <Clock since={end.since} />}
            </>
          ) : end.state === "waiting" ? (
            <b>Needs approval</b>
          ) : (
            `${{ done: "Finished", failed: "Failed", stopped: "Stopped", broken: "Broken off" }[end.state]}${end.seconds === undefined ? "" : `, ${spell(end.seconds)}`}`
          )}
        </span>
      </button>
      {children}
    </li>
  );
}

export function RacePage({ run, context, act, onState, ask }: RunParts) {
  const { agentName } = context;
  const all = useMemo(() => entrants(run, agentName), [run, agentName]),
    [standings, setStandings] = useState<Record<string, Standing>>({}),
    [chosen, setChosen] = useState(0),
    [picked, setPicked] = useState(""),
    why = useId();
  const report = useCallback(
    (sid: string, standing: Standing) =>
      setStandings((now) => ({ ...now, [sid]: standing })),
    [],
  );
  const of = (entrant: Entrant) =>
    standings[entrant.member.session_id] ?? UNKNOWN;
  const ends = all.map((entrant) => of(entrant).end?.state ?? null),
    checking = all.some((entrant) => of(entrant).checking),
    kept =
      all.find((one) => one.member.session_id === run.state.winner)?.name ??
      "One entry";
  const words = raceState(run, ends, checking, kept),
    { sign, text } = words;
  useEffect(() => onState({ sign, text }), [onState, sign, text]);
  function keep(entrant: Entrant) {
    const { title, warnings, text, rest } = merging(
      run,
      all,
      entrant,
      of(entrant).end?.state ?? null,
    );
    ask({
      title,
      warnings,
      text: (
        <>
          {text} {rest}
        </>
      ),
      yes: "Keep and merge",
      doing: "Merging…",
      no: "Cancel",
      act: () => act("keep", { session_id: entrant.member.session_id }),
    });
  }
  const shown = Math.min(chosen, all.length - 1);
  return (
    <>
      <RunWords id={why} run={run}>
        {raceNext(run, ends, checking, kept)}
      </RunWords>
      <div className="race" data-count={all.length}>
        <ul className="slips" aria-label="Entrants">
          {all.map((entrant, index) => (
            <Slip
              key={entrant.member.session_id}
              entrant={entrant}
              standing={of(entrant)}
              result={run.state.verify[entrant.member.session_id]}
              shown={index === shown}
              show={() => setChosen(index)}
              named={`${why}-${index}`}
            >
              <Keep
                run={run}
                entrant={entrant}
                standing={of(entrant)}
                why={why}
                named={`${why}-${index}`}
                keep={keep}
                answer={context.answer}
              />
            </Slip>
          ))}
        </ul>
        <div className="lanes">
          {all.map((entrant, index) => (
            <Lane
              key={entrant.member.session_id}
              run={run}
              entrant={entrant}
              context={context}
              shown={index === shown}
              why={why}
              picked={picked}
              pick={setPicked}
              keep={keep}
              report={report}
            />
          ))}
        </div>
      </div>
    </>
  );
}
