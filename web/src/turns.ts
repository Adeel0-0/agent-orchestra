import type { Entry } from "./timeline";
import { describeTool, visible } from "./tools";
import type { StreamEvent } from "./types";

/** Steps, and what the agent said after them. */
export type Part = { key: string; steps: Entry[]; rest: Entry[] };
/** A prompt and all that came of it, in the order it happened. */
export type Turn = {
  key: string;
  prompt?: Entry;
  parts: Part[];
  /** What was added after the end, such as a commit. */
  after: Entry[];
  usage?: Entry;
  started?: number;
  ended?: number;
  /** Why the agent stopped, by its own word; undefined while nothing said so. */
  stop?: string;
  failed: boolean;
  /** How many events it had: a turn that is over and has no more of them is as it was. */
  seen: number;
};

/** How a turn stands: the line under it says so. Times are in seconds, and left out when
 * the events don't have them. */
export type TurnEnd =
  | { state: "open"; since?: number }
  | { state: "waiting" }
  | { state: "done" | "stopped" | "failed" | "broken"; seconds?: number };

const time = (event: StreamEvent) =>
  typeof event.timestamp === "number" ? event.timestamp : undefined;
const isStep = (row: Entry) => row.kind === "tool" || row.kind === "reasoning";
const isWaiting = (row: Entry) => row.kind === "permission" && !row.answered;

const newTurn = (key: string, prompt?: Entry, started?: number): Turn => ({
  key,
  prompt,
  parts: [],
  after: [],
  started,
  failed: false,
  seen: 0,
});

function place(turn: Turn, row: Entry) {
  if (row.kind === "usage") turn.usage = row;
  if (turn.stop !== undefined) {
    turn.after.push(row);
    return;
  }
  const last = turn.parts.at(-1);
  if (!last || (isStep(row) && last.rest.length))
    turn.parts.push({
      key: row.key,
      steps: isStep(row) ? [row] : [],
      rest: isStep(row) ? [] : [row],
    });
  else (isStep(row) ? last.steps : last.rest).push(row);
}

/** Groups the rows of `timeline(events)` by turn, without changing their order. */
export function turns(
  events: readonly StreamEvent[],
  rows: readonly Entry[],
): Turn[] {
  const byKey = new Map(rows.map((row) => [row.key, row])),
    all: Turn[] = [];
  for (const event of events) {
    const row = byKey.get(String(event.seq));
    if (event.type === "message.user") {
      all.push(newTurn(String(event.seq), row, time(event)));
      continue;
    }
    if (row) {
      if (!all.length) all.push(newTurn("start"));
      place(all.at(-1)!, row);
    }
    const turn = all.at(-1);
    if (turn) turn.seen++;
    if (!turn || turn.stop !== undefined) continue;
    if (event.type === "error") turn.failed = true;
    if (event.type === "turn.completed") {
      turn.stop = String(event.stop_reason);
      turn.ended = time(event);
    }
  }
  return all;
}

/** Whether a turn that was drawn can stay as it is. Every event makes new rows for the whole
 * conversation, so the rows themselves don't tell. One that isn't over can still change without
 * an event of its own. */
export const unchanged = (drawn: Turn, now: Turn): boolean =>
  drawn === now ||
  (drawn.key === now.key &&
    drawn.seen === now.seen &&
    drawn.stop !== undefined &&
    now.stop !== undefined);

/** What the agent said last, as it wrote it: the answer, without its words between steps. */
export const answerOf = (turn: Turn): string =>
  turn.parts
    .map((part) =>
      part.rest
        .filter((row) => row.kind === "message")
        .map((row) => row.text ?? "")
        .join("\n\n"),
    )
    .filter(Boolean)
    .at(-1) ?? "";

const ENDS = new Map<string, "done" | "stopped" | "broken">([
  ["end_turn", "done"],
  ["cancelled", "stopped"],
  ["interrupted", "broken"],
]);

/** `active` is whether the agent works, as the page knows it. A turn without an end is open
 * only then: after a crash there may be none. */
export function turnEnd(turn: Turn, active: boolean): TurnEnd | null {
  if (turn.stop !== undefined) {
    const end = ENDS.get(turn.stop) ?? "failed",
      state = end === "done" && turn.failed ? "failed" : end;
    return turn.started === undefined || turn.ended === undefined
      ? { state }
      : { state, seconds: Math.max(0, turn.ended - turn.started) };
  }
  if (turn.parts.some((part) => part.rest.some(isWaiting)))
    return { state: "waiting" };
  if (!turn.prompt) return null;
  if (!active) return { state: "broken" };
  return turn.started === undefined
    ? { state: "open" }
    : { state: "open", since: turn.started };
}

const VERBS = {
  read: "Reading",
  edit: "Editing",
  command: "Running",
  search: "Searching for",
  other: "Using",
};

/** What the agent does at this moment: the tool that runs, or how its last words came. */
export function doing(turn: Turn): { verb: string; target?: string } {
  const last = turn.parts.at(-1),
    tool = turn.parts
      .flatMap((part) => part.steps)
      .filter((step) => step.status === "running")
      .at(-1);
  if (tool) {
    const { kind, label, target } = describeTool(tool.name ?? "", tool.input);
    return {
      verb: VERBS[kind],
      // A model wrote this, so nothing in it may hide or turn what really runs.
      target: visible(kind === "other" ? label : target) || undefined,
    };
  }
  if (last?.rest.at(-1)?.kind === "message") return { verb: "Writing" };
  if (last && !last.rest.length && last.steps.at(-1)?.kind === "reasoning")
    return { verb: "Thinking" };
  return { verb: "Working" };
}

/** How a step can end by itself. Any other end came with the end of its turn. */
const OWN_END = ["running", "done", "failed", "error", "denied"];

/** "5 steps, 1 failed": a group that is folded must not hide that something went wrong. */
export function stepWords(steps: readonly Entry[]): string {
  const tools = steps.filter((step) => step.kind === "tool"),
    count = (...status: string[]) =>
      tools.filter((step) => status.includes(step.status ?? "")).length;
  const failed = count("failed", "error"),
    denied = count("denied"),
    total = tools.length,
    cut = total - count(...OWN_END);
  return [
    `${total} step${total === 1 ? "" : "s"}`,
    failed && `${failed} failed`,
    denied && `${denied} denied by you`,
    cut && `${cut} cut short`,
  ]
    .filter(Boolean)
    .join(", ");
}

/** From the start of the first step to the end of the last; undefined while one runs. */
export function spent(steps: readonly Entry[]): number | undefined {
  const tools = steps.filter((step) => step.kind === "tool"),
    from = tools.map((step) => step.from),
    until = tools.map((step) => step.until);
  if (!tools.length || [...from, ...until].includes(undefined))
    return undefined;
  return Math.max(...(until as number[])) - Math.min(...(from as number[]));
}

const two = (value: number) => String(value).padStart(2, "0");
const MINUTE = 60,
  HOUR = 3600;

export function spell(seconds: number): string {
  const s = Math.floor(seconds);
  if (s < 1) return "under 1 s";
  if (s < MINUTE) return `${s} s`;
  if (s < HOUR) return `${Math.floor(s / MINUTE)} min ${two(s % MINUTE)} s`;
  return `${Math.floor(s / HOUR)} h ${two(Math.floor((s % HOUR) / MINUTE))} min`;
}

/** The widest text a running time can have before its unit changes. */
export const roomFor = (seconds: number): string =>
  seconds < MINUTE ? "00 s" : seconds < HOUR ? "00 min 00 s" : "00 h 00 min";
