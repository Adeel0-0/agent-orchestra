import { useEffect } from "react";
import { AgentWords, CheckResult, RunWords, type RunParts } from "./RunParts";
import {
  relayNext,
  relayRows,
  relayState,
  type RelayRow,
  type Step,
  type Work,
} from "./runWords";
import { Clock, TurnLine } from "./TurnView";
import { doing, spell } from "./turns";
import type { RunMember } from "./types";
import { useMember, type Member } from "./useRun";

const VERDICTS = {
  approve: "Approved",
  changes: "Changes needed",
  none: "No verdict, which counts as changes",
};
/** Said to a screen reader with the number of the round. */
const SPOKEN = {
  approve: "approved",
  changes: "changes requested",
  none: "no verdict (treated as changes)",
};

/** One agent's part in a round, with the line it ends in. */
function StepLine({
  step,
  role,
  agent,
  verdict,
}: {
  step: Step | null;
  role: "write" | "review";
  agent: string;
  verdict?: RelayRow["verdict"];
}) {
  const said = verdict && role === "review" ? VERDICTS[verdict] : null;
  // The session was replaced, or isn't there yet: only what the run recorded is known.
  if (!step)
    return (
      <div className="turn-line done">
        <span className="line-words">
          {said ? <b>{said}</b> : <span>Finished</span>}
        </span>
        <i className="line-rule" aria-hidden="true" />
      </div>
    );
  const { turn, end } = step;
  if (end.state === "open") {
    const { verb, target } = doing(turn);
    return (
      <div className="turn-line open">
        <span className="line-words">
          <i className="pen live" aria-hidden="true" />
          {end.since !== undefined && <Clock since={end.since} />}
          <span className="line-act">
            <b>{role === "write" ? "Working" : "Reviewing"}</b>
            {verb !== "Working" && `, ${verb.toLowerCase()} `}
            {target && <code>{target}</code>}
          </span>
        </span>
        <i className="line-rule" aria-hidden="true" />
      </div>
    );
  }
  if (end.state === "done" && said)
    return (
      <div className="turn-line done">
        <span className="line-words">
          <b>{said}</b>
          {end.seconds !== undefined && <span>after {spell(end.seconds)}</span>}
        </span>
        <i className="line-rule" aria-hidden="true" />
      </div>
    );
  return <TurnLine end={end} turn={turn} agent={agent} />;
}

const asWork = (member: RunMember | undefined, seen: Member): Work | null =>
  member && seen.known
    ? { sid: member.session_id, turns: seen.turns, active: seen.active }
    : null;

export function RelayPage({ run, context, onState }: RunParts) {
  const { members, verify } = run.state;
  const who = (role: RunMember["role"]) =>
    members.filter((member) => member.role === role && member.active).at(-1);
  const writer = who("implementer"),
    reviewer = who("reviewer");
  const writes = useMember(context.api, writer?.session_id ?? null),
    reviews = useMember(context.api, reviewer?.session_id ?? null);
  const writerName = writer ? context.agentName(writer.player) : "The writer",
    reviewerName = reviewer
      ? context.agentName(reviewer.player)
      : "The reviewer";
  const rows = relayRows(
      run,
      asWork(writer, writes),
      asWork(reviewer, reviews),
    ),
    now = rows.find((row) => row.is === "now"),
    checking = Boolean(writes.check?.running) && run.status === "running";
  const { sign, text } = relayState(run, checking);
  useEffect(() => onState({ sign, text }), [onState, sign, text]);
  const before = members.filter((member) => !member.active);
  const head = (member: RunMember | undefined, name: string, does: string) => (
    <div className="relay-who">
      <h2>{name}</h2>
      <span>
        {does}
        {member?.model && `, ${member.model}`}
      </span>
      {member && (
        <button
          className="link-button"
          onClick={() => context.openSession(run, member)}
        >
          Open session
        </button>
      )}
    </div>
  );
  return (
    <>
      <RunWords run={run}>
        {run.status === "running" && <b>Next </b>}
        {relayNext(
          run,
          now?.review ? "review" : now ? "write" : null,
          checking,
          writerName,
          reviewerName,
        )}{" "}
        <span className="run-quiet">
          A review is {reviewerName}’s opinion, not a check.
        </span>
      </RunWords>
      {run.status === "done" && writer && (
        <div className="relay-next">
          <button
            className="button primary"
            onClick={() => context.openSession(run, writer, true)}
          >
            Read the changes
          </button>
        </div>
      )}
      <div className="relay">
        <div className="relay-row relay-head">
          <span />
          {head(writer, writerName, "writes")}
          {head(reviewer, reviewerName, "reviews")}
        </div>
        <ol aria-label="Review rounds">
          {rows.map((row) => (
            <li key={row.round} className={`relay-row ${row.is}`}>
              <span className="relay-round">
                Round {row.round}
                {row.verdict && (
                  <span className="unseen">: {SPOKEN[row.verdict]}</span>
                )}
              </span>
              <div className="relay-cell">
                {row.is === "over" || row.write ? (
                  <>
                    <StepLine
                      step={row.write}
                      role="write"
                      agent={writerName}
                    />
                    {row.write?.end.state === "waiting" && writer && (
                      <button
                        className="button"
                        onClick={() => context.answer(run, writer)}
                      >
                        Answer
                      </button>
                    )}
                  </>
                ) : (
                  <p className="run-quiet">
                    {
                      {
                        now:
                          run.status === "running"
                            ? "Starting"
                            : "Didn’t start",
                        later: `Only if ${reviewerName} doesn’t approve before`,
                        unneeded: "Not needed",
                        never: "Didn’t start",
                      }[row.is as "now" | "later" | "unneeded" | "never"]
                    }
                  </p>
                )}
              </div>
              <div className="relay-cell">
                {row.is === "over" || row.review ? (
                  <StepLine
                    step={row.review}
                    role="review"
                    agent={reviewerName}
                    verdict={row.verdict}
                  />
                ) : (
                  row.is === "now" &&
                  run.status === "running" && (
                    <p className="run-quiet">Reviews next</p>
                  )
                )}
                {row.words && <AgentWords text={row.words} />}
              </div>
            </li>
          ))}
        </ol>
      </div>
      {(run.status === "done" || checking) && writer && (
        <div className="relay-check">
          <CheckResult result={verify[writer.session_id]} last={writes.check} />
        </div>
      )}
      {before.map((old) => (
        <p key={old.session_id} className="run-why">
          {context.agentName(old.player)} hit a usage limit and was replaced.{" "}
          <button
            className="link-button"
            onClick={() => context.openSession(run, old)}
          >
            Open its session
          </button>
        </p>
      ))}
      {(writes.offline || reviews.offline) && (
        <p className="run-why" role="status">
          Connection lost. This is how it was last seen. Trying again…
        </p>
      )}
    </>
  );
}
