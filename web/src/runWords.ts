import type { Words } from "./sessionWords";
import { visible } from "./tools";
import { turnEnd, type Turn, type TurnEnd } from "./turns";
import type { Run, RunMember } from "./types";

/** How the last turn of a session stands; null while nothing of it is known. */
export type End = TurnEnd["state"] | null;

const NAME_LENGTH = 48;
/** A run is named by its task. `whole` says that the name has all of it. */
export function runName(run: Run): { title: string; whole: boolean } {
  const task = run.state.prompt.trim(),
    line = task.split("\n")[0].trim();
  const cut =
    line.length > NAME_LENGTH
      ? line
          .slice(0, NAME_LENGTH + 1)
          .replace(/\s+\S*$/, "")
          .slice(0, NAME_LENGTH)
      : line;
  return {
    title: `${run.kind === "race" ? "Race" : "Relay"}: ${cut}${cut === task ? "" : "…"}`,
    whole: cut === task,
  };
}

/** One place in a race: who has it now, and who had it before a usage limit. */
export type Entrant = {
  member: RunMember;
  before: RunMember[];
  /** The agent, with the number of the place when an agent is there twice. */
  name: string;
};

export function entrants(
  run: Run,
  agentName: (id: string) => string,
): Entrant[] {
  const active = run.state.members
    .filter((member) => member.active)
    .sort((a, b) => a.slot - b.slot);
  return active.map((member) => {
    const twice =
      active.filter((one) => one.player === member.player).length > 1;
    return {
      member,
      before: run.state.members.filter(
        (old) => !old.active && old.slot === member.slot,
      ),
      name: agentName(member.player) + (twice ? ` ${member.slot}` : ""),
    };
  });
}

const NUMBERS = ["no", "one", "two", "three", "four"];
const count = (ends: readonly End[], ...states: End[]) =>
  ends.filter((end) => states.includes(end)).length;
const isOver = (end: End) =>
  end !== null && end !== "open" && end !== "waiting";

/** The states that a race and a relay share: each says at once whether it ended well. */
const ENDED = new Map<string, Words>([
  ["failed", { sign: "fault", text: "Failed" }],
  ["cancelled", { text: "Stopped" }],
  ["interrupted", { text: "Interrupted" }],
]);

/** Beside the title. `ends` has one for each entrant, `kept` the name of the one kept. */
export function raceState(
  run: Run,
  ends: readonly End[],
  checking: boolean,
  kept: string,
): Words {
  const { status, state } = run,
    ended = ENDED.get(status);
  if (ended) return ended;
  if (status === "keeping") return { sign: "pen", text: "Merging" };
  if (status === "kept") return { sign: "end", text: `Kept ${kept}` };
  const failed = count(ends, "failed", "stopped", "broken");
  if (status === "done") {
    const bad = Object.values(state.verify).filter((check) => !check.ok).length,
      facts = [
        failed && `${failed} failed`,
        bad && `${bad} check${bad === 1 ? "" : "s"} failed`,
      ].filter(Boolean);
    return { sign: "end", text: ["Finished", ...facts].join(", ") };
  }
  if (status !== "running") return { text: status };
  if (checking) return { sign: "pen", text: "Checking" };
  if (ends.every((end) => end === null))
    return { sign: "pen", text: "Running" };
  return {
    sign: "pen",
    text: `${count(ends, "done")} of ${ends.length} finished${failed ? `, ${failed} failed` : ""}`,
  };
}

const COPIES_STAY =
  "nothing can be kept from here. The copies stay until you discard them in their sessions, and you can still commit and merge one there.";

/** The server's notes, without those that the page says itself, in words for its own state,
 * and without a copy that couldn't be discarded because it was gone before. */
export const remarks = (run: Run): string[] =>
  run.state.notes.filter(
    (note) =>
      !note.startsWith("The reviewer did not approve within") &&
      !/^Could not discard \S+: This session was already /.test(note),
  );

/** What the user can do now, or what has to happen first. */
export function raceNext(
  run: Run,
  ends: readonly End[],
  checking: boolean,
  kept: string,
): string {
  const { status, state } = run,
    others = state.members.filter((member) => member.active).length - 1;
  if (status === "done")
    return `Keep one: its work is committed and merged into your project, and the other ${others === 1 ? "copy is" : "copies are"} deleted.`;
  if (status === "keeping")
    return "The work you chose is being merged into your project.";
  if (status === "kept") {
    const left = remarks(run).some((note) =>
      note.startsWith("Could not discard"),
    );
    return `${kept}’s work was committed and merged into your project. ${
      left
        ? "Not every other copy could be deleted: see the notes."
        : others === 1
          ? "The other copy was deleted."
          : "The other copies were deleted."
    }`;
  }
  if (status === "failed") return `This race failed, so ${COPIES_STAY}`;
  if (status === "cancelled") return `This race was stopped, so ${COPIES_STAY}`;
  if (status === "interrupted")
    return `Orchestra ended while this race ran, so ${COPIES_STAY}`;
  if (status !== "running") return "";
  if (checking)
    return "All have ended. Orchestra checks them now, one after the other.";
  if (ends.length && ends.every(isOver))
    return "All have ended. Orchestra is closing the race.";
  return `You can keep one when ${ends.length === 2 ? "both" : `all ${NUMBERS[ends.length] ?? ends.length}`} have finished.`;
}

/** The question before one is kept: the server's rule in words, and what speaks against it. */
export function merging(
  run: Run,
  all: readonly Entrant[],
  chosen: Entrant,
  end: End,
): { title: string; warnings: string[]; text: string; rest: string } {
  const check = run.state.verify[chosen.member.session_id],
    others = all.filter((one) => one !== chosen).map((one) => one.name),
    names =
      others.length > 1
        ? `${others.slice(0, -1).join(", ")} and ${others.at(-1)}`
        : (others[0] ?? "");
  return {
    title: `Keep ${chosen.name}’s work?`,
    warnings: [
      end !== "done" && `${chosen.name} didn’t finish its turn.`,
      !check
        ? "Orchestra didn’t check it."
        : !check.ok && "Orchestra’s check of it failed.",
    ].filter((text) => text !== false),
    text: "Commit and merge this entry into your project, and discard the others?",
    rest: `The ${others.length === 1 ? "copy of" : "copies of"} ${names} ${others.length === 1 ? "is deleted, with its branch" : "are deleted, with their branches"}. This can’t be undone.`,
  };
}

/** What an agent said last in a turn, and why the turn broke. A decision may rest on it, so
 * nothing hidden stays hidden. */
export function lastWords(turn: Turn | undefined): {
  text: string;
  errors: string[];
} {
  const rows = turn?.parts.flatMap((part) => part.rest) ?? [];
  return {
    text: visible(
      rows.filter((row) => row.kind === "message").at(-1)?.text ?? "",
    ),
    errors: rows
      .filter((row) => row.kind === "error")
      .map((row) => visible(row.text ?? "")),
  };
}

/** All that an agent said in a turn. */
const allWords = (turn: Turn) =>
  visible(
    turn.parts
      .flatMap((part) => part.rest)
      .filter((row) => row.kind === "message")
      .map((row) => row.text ?? "")
      .join("\n\n"),
  );

/** One session of a relay, as far as the page has it. */
export type Work = {
  sid: string;
  turns: readonly Turn[];
  /** The agent works, or waits for an answer. */
  active: boolean;
};
export type Step = { turn: Turn; end: TurnEnd };
export type RelayRow = {
  round: number;
  /** Over: the reviewer has spoken. Now: where it is, or where it ended. Later: only if
   * changes are asked for. Unneeded: approved before. Never: it ended before. */
  is: "over" | "now" | "later" | "unneeded" | "never";
  write: Step | null;
  review: Step | null;
  verdict?: "approve" | "changes" | "none";
  /** What the reviewer said. */
  words: string;
};

function stepAt(work: Work | null, index: number): Step | null {
  const turn = work?.turns[index],
    end = turn && turnEnd(turn, work.active && index === work.turns.length - 1);
  return end ? { turn, end } : null;
}

const relayIsOver = (run: Run) =>
  run.state.rounds.at(-1)?.verdict === "approve" ||
  run.state.rounds.length >= maxRounds(run);
const maxRounds = (run: Run) => run.state.max_rounds ?? run.state.rounds.length;

/** The rounds, each with the turn of the writer and that of the reviewer. A session has one
 * turn for each round it took part in; one that was replaced has no turns here. */
export function relayRows(
  run: Run,
  writer: Work | null,
  reviewer: Work | null,
): RelayRow[] {
  const { rounds } = run.state,
    past = (
      role: "implementer" | "reviewer",
      work: Work | null,
      until: number,
    ) =>
      rounds.slice(0, until).filter((round) => round[role] === work?.sid)
        .length;
  const over = relayIsOver(run),
    rows: RelayRow[] = rounds.map((round, index) => {
      const review =
        round.reviewer === reviewer?.sid
          ? stepAt(reviewer, past("reviewer", reviewer, index))
          : null;
      return {
        round: round.round,
        is: "over",
        write:
          round.implementer === writer?.sid
            ? stepAt(writer, past("implementer", writer, index))
            : null,
        review,
        verdict: round.verdict,
        words: (review && allWords(review.turn)) || visible(round.review),
      };
    });
  for (let round = rounds.length + 1; round <= maxRounds(run); round++) {
    const isNow = round === rounds.length + 1 && !over;
    rows.push({
      round,
      is: over
        ? "unneeded"
        : isNow
          ? "now"
          : run.status === "running"
            ? "later"
            : "never",
      write: isNow
        ? stepAt(writer, past("implementer", writer, rounds.length))
        : null,
      review: isNow
        ? stepAt(reviewer, past("reviewer", reviewer, rounds.length))
        : null,
      words: "",
    });
  }
  return rows;
}

export function relayState(run: Run, checking: boolean): Words {
  const { rounds } = run.state,
    ended = ENDED.get(run.status);
  if (ended) return ended;
  if (run.status === "done")
    return {
      sign: "end",
      text:
        rounds.at(-1)?.verdict === "approve"
          ? `Finished, approved in round ${rounds.at(-1)!.round}`
          : "Finished, not approved",
    };
  if (run.status !== "running") return { text: run.status };
  if (checking) return { sign: "pen", text: "Checking" };
  return {
    sign: "pen",
    text: relayIsOver(run)
      ? "Finishing"
      : `Round ${rounds.length + 1} of ${maxRounds(run)}`,
  };
}

/** What happens next, in one sentence. `step` is who works now. */
export function relayNext(
  run: Run,
  step: "write" | "review" | null,
  checking: boolean,
  writer: string,
  reviewer: string,
): string {
  const { rounds } = run.state,
    next = rounds.length + 2,
    max = maxRounds(run);
  if (run.status === "done")
    return rounds.at(-1)?.verdict === "approve"
      ? `${reviewer} approved. Read the changes in ${writer}’s session, and commit and merge them there.`
      : `${reviewer} didn’t approve in ${rounds.length} round${rounds.length === 1 ? "" : "s"}. Read the changes in ${writer}’s session, and decide there.`;
  const stays = `The work so far stays in ${writer}’s session.`;
  if (run.status === "failed") return `This relay failed. ${stays}`;
  if (run.status === "cancelled") return `This relay was stopped. ${stays}`;
  if (run.status === "interrupted")
    return `Orchestra ended while this relay ran. ${stays}`;
  if (run.status !== "running") return "";
  if (relayIsOver(run))
    return checking
      ? "The rounds are over. Orchestra checks the result now."
      : "The rounds are over. Orchestra is closing the relay.";
  if (step !== "review")
    return `When ${writer} has finished, ${reviewer} reviews its changes.`;
  if (next > max)
    return `This is the last round. Whatever ${reviewer} says, you read the changes and decide.`;
  return `If ${reviewer} approves, the changes are ready for you to read. If it asks for changes or gives no verdict, ${writer} starts round ${next}${next === max ? ", the last one" : ""}.`;
}
