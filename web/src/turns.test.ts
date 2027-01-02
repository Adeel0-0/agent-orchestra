import { describe, expect, it } from "vitest";
import { timeline } from "./timeline";
import type { StreamEvent } from "./types";
import {
  answerOf,
  doing,
  roomFor,
  spell,
  spent,
  stepWords,
  turnEnd,
  turns,
  unchanged,
} from "./turns";

/** Events in order, one second apart unless told otherwise. */
const story = (
  ...events: [string, Record<string, unknown>?][]
): StreamEvent[] =>
  events.map(([type, rest], index) => ({
    seq: index + 1,
    type,
    timestamp: 100 + index,
    ...rest,
  }));
const run = (events: StreamEvent[]) => turns(events, timeline(events));
const started = (id: string, name = "Bash", input: unknown = { command: id }) =>
  ["tool.started", { id, name, input }] as [string, Record<string, unknown>];
const finished = (id: string, ok = true) =>
  ["tool.finished", { id, ok }] as [string, Record<string, unknown>];

describe("a turn that was drawn", () => {
  const first = story(
    ["message.user", { text: "one" }],
    started("a"),
    finished("a"),
    ["text.delta", { text: "Done." }],
    ["turn.completed", { stop_reason: "end_turn" }],
  );
  const more = (...events: [string, Record<string, unknown>?][]) => [
    ...first,
    ...story(...events).map((event) => ({ ...event, seq: event.seq + 5 })),
  ];
  it("stays as it is while the next one goes on", () => {
    const [drawn] = run(first),
      [now] = run(more(["message.user"], ["text.delta", { text: "x" }]));
    expect(now).not.toBe(drawn);
    expect(unchanged(drawn, now)).toBe(true);
  });
  it("is drawn again when something comes after its end", () => {
    const [now] = run(more(["review.committed", { message: "Committed" }]));
    expect(unchanged(run(first)[0], now)).toBe(false);
  });
  it("is drawn again as long as it has no end", () => {
    const open = first.slice(0, 2);
    expect(unchanged(run(open)[0], run(open)[0])).toBe(false);
    expect(unchanged(run(open)[0], run(first)[0])).toBe(false);
  });
  it("isn't another one", () => {
    const [a, b] = run(
      more(["message.user"], ["turn.completed", { stop_reason: "end_turn" }]),
    );
    expect(unchanged(a, b)).toBe(false);
  });
});

describe("the answer of a turn", () => {
  it("is what the agent said after its last steps", () => {
    const [turn] = run(
      story(
        ["message.user", { text: "one" }],
        ["text.delta", { text: "I look first." }],
        started("a"),
        finished("a"),
        ["text.delta", { text: "It " }],
        ["text.delta", { text: "**works**." }],
        ["notice", { message: "Retrying" }],
        ["text.delta", { text: "Bye." }],
        started("b"),
        ["turn.completed", { stop_reason: "cancelled" }],
      ),
    );
    expect(answerOf(turn)).toBe("It **works**.\n\nBye.");
  });
  it("is empty when it said nothing", () => {
    expect(answerOf(run(story(["message.user", { text: "one" }]))[0])).toBe("");
  });
});

describe("the turns of a conversation", () => {
  it("puts steps together and keeps everything in order", () => {
    const [turn] = run(
      story(
        ["message.user", { text: "fix it" }],
        ["text.delta", { text: "I look first." }],
        started("a"),
        finished("a"),
        ["reasoning.delta", { text: "hm" }],
        started("b"),
        finished("b"),
        ["text.delta", { text: "Found it." }],
        started("c"),
      ),
    );
    expect(turn.prompt?.text).toBe("fix it");
    expect(
      turn.parts.map((part) => [
        part.steps.map((step) => step.id ?? step.kind),
        part.rest.map((row) => row.text),
      ]),
    ).toEqual([
      [[], ["I look first."]],
      [["a", "reasoning", "b"], ["Found it."]],
      [["c"], []],
    ]);
  });
  it("closes a turn when the agent is done, and keeps what follows apart", () => {
    const all = run(
      story(
        ["message.user", { text: "one" }],
        ["text.delta", { text: "ok" }],
        ["usage", { input_tokens: 5, output_tokens: 2 }],
        ["turn.completed", { stop_reason: "end_turn" }],
        ["review.committed", { message: "Committed 1a2b" }],
        ["message.user", { text: "two" }],
      ),
    );
    expect(all).toHaveLength(2);
    expect(turnEnd(all[0], false)).toEqual({ state: "done", seconds: 3 });
    expect(all[0].after.map((row) => row.text)).toEqual(["Committed 1a2b"]);
    expect(all[0].usage?.kind).toBe("usage");
    expect(all[1].after).toEqual([]);
    expect(turnEnd(all[1], true)).toEqual({ state: "open", since: 105 });
  });
  it("tells finished, stopped, failed and broken off apart", () => {
    const end = (reason: string, error = false) =>
      turnEnd(
        run(
          story(
            ["message.user", { text: "go" }],
            ...(error
              ? ([["error", { message: "no" }]] as [string, object][] as [
                  string,
                  Record<string, unknown>,
                ][])
              : []),
            ["turn.completed", { stop_reason: reason }],
          ),
        )[0],
        false,
      )?.state;
    expect(end("end_turn")).toBe("done");
    expect(end("cancelled")).toBe("stopped");
    expect(end("error")).toBe("failed");
    expect(end("max_tokens")).toBe("failed");
    // The server calls such a turn failed too, even when it then ends normally.
    expect(end("end_turn", true)).toBe("failed");
    expect(end("interrupted")).toBe("broken");
  });
  it("never leaves a line open when nobody works", () => {
    const [turn] = run(story(["message.user", { text: "go" }]));
    expect(turnEnd(turn, true)).toEqual({ state: "open", since: 100 });
    expect(turnEnd(turn, false)).toEqual({ state: "broken" });
  });
  it("waits while a request has no answer", () => {
    const ask = [
      "permission.requested",
      { request_id: "r", tool: "Bash", input: {} },
    ];
    const events = story(
      ["message.user", { text: "go" }],
      ask as [string, object] as [string, Record<string, unknown>],
    );
    expect(turnEnd(run(events)[0], false)).toEqual({ state: "waiting" });
  });
  it("draws no line where no turn is known", () => {
    const [turn] = run(story(["notice", { message: "Reviewed" }]));
    expect(turn.prompt).toBeUndefined();
    expect(turnEnd(turn, false)).toBeNull();
  });
  it("says no time it doesn't know", () => {
    const events: StreamEvent[] = [
      { seq: 1, type: "message.user", text: "go" },
      { seq: 2, type: "turn.completed", stop_reason: "end_turn" },
    ];
    expect(turnEnd(run(events)[0], false)).toEqual({ state: "done" });
  });
});

describe("what the agent does right now", () => {
  const now = (...events: [string, Record<string, unknown>?][]) =>
    doing(run(story(["message.user", { text: "go" }], ...events))[0]);
  it("names the tool that runs, in the words for its kind", () => {
    expect(now(started("npm test"))).toEqual({
      verb: "Running",
      target: "npm test",
    });
    expect(now(started("a", "Read", { file_path: "a.ts" }))).toEqual({
      verb: "Reading",
      target: "a.ts",
    });
    expect(now(started("a", "edit_file", { paths: ["a.ts", "b.ts"] }))).toEqual(
      {
        verb: "Editing",
        target: "a.ts, b.ts",
      },
    );
    expect(now(started("a", "grep", { pattern: "x" }))).toEqual({
      verb: "Searching for",
      target: "x",
    });
    expect(now(started("a", "constructor", {}))).toEqual({
      verb: "Using",
      target: "constructor",
    });
  });
  it("shows characters that could hide or turn what runs", () => {
    expect(now(started("echo \u202egnp.exe"))).toEqual({
      verb: "Running",
      target: "echo \\u{202e}gnp.exe",
    });
    expect(now(started("a", "odd\u200bname", {})).target).toBe(
      "odd\\u{200b}name",
    );
  });
  it("says writing, thinking or working when no tool runs", () => {
    expect(now(["text.delta", { text: "Hi" }])).toEqual({ verb: "Writing" });
    expect(now(["reasoning.delta", { text: "Hm" }])).toEqual({
      verb: "Thinking",
    });
    expect(now()).toEqual({ verb: "Working" });
    expect(now(started("a"), finished("a"))).toEqual({ verb: "Working" });
  });
});

describe("steps and times", () => {
  it("counts the steps, and says when one failed or was denied", () => {
    const [turn] = run(
      story(
        ["message.user", { text: "go" }],
        started("a"),
        finished("a", false),
        ["reasoning.delta", { text: "hm" }],
        started("b"),
        finished("b"),
      ),
    );
    expect(stepWords(turn.parts[0].steps)).toBe("2 steps, 1 failed");
    expect(spent(turn.parts[0].steps)).toBe(4);
    expect(stepWords(turn.parts[0].steps.slice(2))).toBe("1 step");
  });
  it("says when a step was cut short, by the user or otherwise", () => {
    for (const stop_reason of ["cancelled", "interrupted", "max_turns"]) {
      const [turn] = run(
        story(
          ["message.user", { text: "go" }],
          started("a"),
          finished("a"),
          started("b"),
          ["turn.completed", { stop_reason }],
        ),
      );
      expect(stepWords(turn.parts[0].steps)).toBe("2 steps, 1 cut short");
    }
  });
  it("has no time for steps that still run", () => {
    const [turn] = run(story(["message.user", { text: "go" }], started("a")));
    expect(spent(turn.parts[0].steps)).toBeUndefined();
  });
  it("spells times the way people say them", () => {
    expect(
      [0.2, 1, 58.4, 60, 73, 599, 600, 3599, 3600, 7325].map(spell),
    ).toEqual([
      "under 1 s",
      "1 s",
      "58 s",
      "1 min 00 s",
      "1 min 13 s",
      "9 min 59 s",
      "10 min 00 s",
      "59 min 59 s",
      "1 h 00 min",
      "2 h 02 min",
    ]);
  });
  it("keeps the room of the widest time, so 9:59 to 10:00 moves nothing", () => {
    expect(roomFor(5)).toBe(roomFor(59));
    expect(roomFor(60)).toBe(roomFor(3599));
    expect(roomFor(599).length).toBe(spell(600).length);
    expect(roomFor(3600)).toBe(roomFor(35999));
  });
});
