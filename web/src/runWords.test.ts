import { describe, expect, it } from "vitest";
import {
  entrants,
  lastWords,
  merging,
  raceNext,
  raceState,
  relayNext,
  relayRows,
  relayState,
  runName,
  type Work,
} from "./runWords";
import { timeline } from "./timeline";
import { turns } from "./turns";
import type { Run, RunMember, RunRound, StreamEvent } from "./types";

const NAMES: Record<string, string> = {
  codex: "Codex",
  claude: "Claude Code",
  antigravity: "Antigravity",
};
const agentName = (id: string) => NAMES[id] ?? id;
const member = (
  session_id: string,
  player: string,
  slot: number,
  more: Partial<RunMember> = {},
): RunMember => ({
  session_id,
  role: "entrant",
  slot,
  player,
  model: null,
  worktree: `copy ${slot}`,
  active: true,
  ...more,
});
const makeRun = (
  kind: Run["kind"],
  status: string,
  state: Partial<Run["state"]> = {},
): Run => ({
  id: "run",
  project_id: "p",
  kind,
  status,
  created: 1,
  updated: 2,
  state: {
    prompt: "Do it",
    members: [],
    rounds: [],
    verify: {},
    notes: [],
    ...state,
  },
});
const three = [
  member("a", "codex", 1),
  member("b", "claude", 2),
  member("c", "antigravity", 3),
];
const race = (status: string, state: Partial<Run["state"]> = {}) =>
  makeRun("race", status, { members: three, ...state });

describe("the name of a run", () => {
  const named = (prompt: string) =>
    runName(makeRun("race", "done", { prompt }));
  it("is its task, when that is short", () => {
    expect(named("Tidy the greeting")).toEqual({
      title: "Race: Tidy the greeting",
      whole: true,
    });
  });
  it("is the start of a longer one, cut between words and said to be cut", () => {
    expect(
      named(
        "Speed up product search. It lags while I type with the full catalogue.",
      ),
    ).toEqual({
      title: "Race: Speed up product search. It lags while I type…",
      whole: false,
    });
    expect(named("Fix it\nand add a test")).toEqual({
      title: "Race: Fix it…",
      whole: false,
    });
    expect(named("x".repeat(80)).title).toBe(`Race: ${"x".repeat(48)}…`);
  });
});

describe("the entrants of a race", () => {
  it("are one per slot, in order, with who was there before", () => {
    const found = entrants(
      race("running", {
        members: [
          three[1],
          { ...three[0], active: false },
          three[2],
          member("d", "antigravity", 1),
        ],
      }),
      agentName,
    );
    expect(found.map((one) => [one.member.session_id, one.name])).toEqual([
      ["d", "Antigravity 1"],
      ["b", "Claude Code"],
      ["c", "Antigravity 3"],
    ]);
    expect(found[0].before.map((old) => old.player)).toEqual(["codex"]);
  });
});

describe("how a race stands", () => {
  const all = (...ends: (string | null)[]) =>
    ends as Parameters<typeof raceState>[1];
  it("counts who has finished, and never calls the failed ones finished", () => {
    expect(
      raceState(race("running"), all("done", "open", "waiting"), false, ""),
    ).toEqual({
      sign: "pen",
      text: "1 of 3 finished",
    });
    expect(
      raceState(race("running"), all("done", "failed", "open"), false, "").text,
    ).toBe("1 of 3 finished, 1 failed");
    expect(
      raceState(race("running"), all("done", "done", "done"), true, "").text,
    ).toBe("Checking");
    expect(
      raceState(race("running"), all(null, null, null), false, "").text,
    ).toBe("Running");
  });
  it("closes with a bar only when it is over in a good way", () => {
    const verify = {
      a: { ok: false, message: "" },
      b: { ok: true, message: "" },
    };
    expect(
      raceState(
        race("done", { verify }),
        all("done", "done", "done"),
        false,
        "",
      ),
    ).toEqual({
      sign: "end",
      text: "Finished, 1 check failed",
    });
    expect(raceState(race("kept"), all(), false, "Claude Code")).toEqual({
      sign: "end",
      text: "Kept Claude Code",
    });
    expect(raceState(race("failed"), all(), false, "")).toEqual({
      sign: "fault",
      text: "Failed",
    });
    expect(raceState(race("cancelled"), all(), false, "")).toEqual({
      text: "Stopped",
    });
    expect(raceState(race("interrupted"), all(), false, "")).toEqual({
      text: "Interrupted",
    });
  });
  it("says what can be done now, for this number of entrants", () => {
    const next = (
      run: Run,
      ends = all("done", "done", "open"),
      checking = false,
    ) => raceNext(run, ends, checking, "Claude Code");
    expect(next(race("running"))).toBe(
      "You can keep one when all three have finished.",
    );
    expect(
      next(
        race("running", { members: three.slice(0, 2) }),
        all("done", "open"),
      ),
    ).toBe("You can keep one when both have finished.");
    expect(next(race("running"), all("done", "done", "done"), true)).toBe(
      "All have ended. Orchestra checks them now, one after the other.",
    );
    expect(next(race("done"))).toBe(
      "Keep one: its work is committed and merged into your project, and the other copies are deleted.",
    );
    expect(next(race("kept"))).toBe(
      "Claude Code’s work was committed and merged into your project. The other copies were deleted.",
    );
    expect(next(race("kept", { notes: ["Could not discard c: locked"] }))).toBe(
      "Claude Code’s work was committed and merged into your project. Not every other copy could be deleted: see the notes.",
    );
    // One that the user had discarded before is gone, whatever the server calls it.
    expect(
      next(
        race("kept", {
          notes: ["Could not discard c: This session was already discarded"],
        }),
      ),
    ).toContain("The other copies were deleted.");
    for (const status of ["failed", "cancelled", "interrupted"]) {
      expect(next(race(status))).toContain("nothing can be kept from here");
      expect(next(race(status))).toContain(
        "until you discard them in their sessions",
      );
    }
  });
});

/** Two agents in turn, as the server records them: one second for each event. */
const work = (
  sid: string,
  active: boolean,
  ...story: [string, object?][]
): Work => {
  const events: StreamEvent[] = story.map(([type, rest], index) => ({
    seq: index + 1,
    type,
    timestamp: 100 + index,
    ...rest,
  }));
  return { sid, turns: turns(events, timeline(events)), active };
};
const turn = (text: string): [string, object?][] => [
  ["message.user", { text: "go" }],
  ["text.delta", { text }],
  ["turn.completed", { stop_reason: "end_turn" }],
];
const started: [string, object?][] = [["message.user", { text: "go" }]];
const round = (
  n: number,
  verdict: RunRound["verdict"],
  review = "short",
): RunRound => ({
  round: n,
  implementer: "w",
  reviewer: "r",
  verdict,
  review,
});
const relay = (
  status: string,
  rounds: RunRound[] = [],
  more: Partial<Run["state"]> = {},
) => makeRun("relay", status, { max_rounds: 3, rounds, ...more });

describe("the rounds of a relay", () => {
  it("shows who works now, and what may still come", () => {
    const rows = relayRows(
      relay("running", [round(1, "changes")]),
      work("w", false, ...turn("one"), ...turn("two")),
      work("r", true, ...turn("Fix the title.\nVERDICT: CHANGES"), ...started),
    );
    expect(rows.map((row) => [row.round, row.is])).toEqual([
      [1, "over"],
      [2, "now"],
      [3, "later"],
    ]);
    expect(rows[0].write).toMatchObject({ end: { state: "done", seconds: 2 } });
    expect(rows[0].review).toMatchObject({ end: { state: "done" } });
    // All of it, not the end that the run keeps.
    expect(rows[0].words).toBe("Fix the title.\nVERDICT: CHANGES");
    expect(rows[1].write).toMatchObject({ end: { state: "done" } });
    expect(rows[1].review).toMatchObject({
      end: { state: "open", since: 103 },
    });
    expect(rows[2].write).toBeNull();
  });
  it("has the words the run kept when the session isn't there", () => {
    const [first] = relayRows(
      relay("done", [round(1, "approve", "Fine.")]),
      null,
      null,
    );
    expect(first).toMatchObject({
      is: "over",
      write: null,
      review: null,
      words: "Fine.",
    });
  });
  it("needs no more rounds after an approval, and starts none after a stop", () => {
    const is = (run: Run) => relayRows(run, null, null).map((row) => row.is);
    expect(is(relay("done", [round(1, "approve")]))).toEqual([
      "over",
      "unneeded",
      "unneeded",
    ]);
    // Approved, and being checked.
    expect(is(relay("running", [round(1, "approve")]))).toEqual([
      "over",
      "unneeded",
      "unneeded",
    ]);
    expect(is(relay("cancelled", [round(1, "changes")]))).toEqual([
      "over",
      "now",
      "never",
    ]);
  });
  it("says what comes next, truly for this round", () => {
    const next = (
      run: Run,
      step: "write" | "review" | null,
      checking = false,
    ) => relayNext(run, step, checking, "Claude Code", "Codex");
    expect(next(relay("running"), "write")).toBe(
      "When Claude Code has finished, Codex reviews its changes.",
    );
    expect(next(relay("running"), "review")).toBe(
      "If Codex approves, the changes are ready for you to read. If it asks for changes or gives no verdict, Claude Code starts round 2.",
    );
    expect(next(relay("running", [round(1, "none")]), "review")).toContain(
      "starts round 3, the last one.",
    );
    expect(
      next(relay("running", [round(1, "none"), round(2, "changes")]), "review"),
    ).toBe(
      "This is the last round. Whatever Codex says, you read the changes and decide.",
    );
    expect(next(relay("running", [round(1, "approve")]), null, true)).toBe(
      "The rounds are over. Orchestra checks the result now.",
    );
    expect(next(relay("done", [round(1, "approve")]), null)).toBe(
      "Codex approved. Read the changes in Claude Code’s session, and commit and merge them there.",
    );
    expect(
      next(relay("done", [round(1, "none")], { max_rounds: 1 }), null),
    ).toBe(
      "Codex didn’t approve in 1 round. Read the changes in Claude Code’s session, and decide there.",
    );
    for (const status of ["failed", "cancelled", "interrupted"])
      expect(next(relay(status), null)).toContain(
        "The work so far stays in Claude Code’s session.",
      );
  });
  it("names its state in a word or two", () => {
    expect(relayState(relay("running", [round(1, "none")]), false)).toEqual({
      sign: "pen",
      text: "Round 2 of 3",
    });
    expect(relayState(relay("running", [round(1, "approve")]), true).text).toBe(
      "Checking",
    );
    expect(
      relayState(
        relay("done", [round(1, "changes"), round(2, "approve")]),
        false,
      ),
    ).toEqual({
      sign: "end",
      text: "Finished, approved in round 2",
    });
    expect(relayState(relay("done", [round(3, "none")]), false)).toEqual({
      sign: "end",
      text: "Finished, not approved",
    });
    expect(relayState(relay("failed"), false)).toEqual({
      sign: "fault",
      text: "Failed",
    });
  });
});

describe("what an agent said last", () => {
  it("is its last message, or why it broke", () => {
    const said = (...story: [string, object?][]) =>
      lastWords(work("a", false, ...story).turns.at(-1));
    expect(
      said(
        ["message.user", { text: "go" }],
        ["text.delta", { text: "I look." }],
        ["tool.started", { id: "t", name: "Bash", input: {} }],
        ["text.delta", { text: "Done, \u202eevil" }],
        ["turn.completed", { stop_reason: "end_turn" }],
      ),
    ).toEqual({ text: "Done, \\u{202e}evil", errors: [] });
    expect(
      said(
        ["message.user", { text: "go" }],
        ["error", { message: "Signed out" }],
        ["turn.completed", { stop_reason: "error" }],
      ),
    ).toEqual({ text: "", errors: ["Signed out"] });
    expect(lastWords(undefined)).toEqual({ text: "", errors: [] });
  });
});

describe("the question before one is kept", () => {
  it("says what happens to it and to the others", () => {
    const run = race("done", {
      verify: {
        a: { ok: false, message: "Verification failed (exit 1) in 2.0s" },
      },
    });
    const all = entrants(run, agentName),
      [codex, claude] = all;
    expect(merging(run, all, codex, "done")).toEqual({
      title: "Keep Codex’s work?",
      warnings: ["Orchestra’s check of it failed."],
      text: "Commit and merge this entry into your project, and discard the others?",
      rest: "The copies of Claude Code and Antigravity are deleted, with their branches. This can’t be undone.",
    });
    expect(merging(run, all, claude, "failed").warnings).toEqual([
      "Claude Code didn’t finish its turn.",
      "Orchestra didn’t check it.",
    ]);
  });
});
