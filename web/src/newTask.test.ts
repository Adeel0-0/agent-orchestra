import { describe, expect, it } from "vitest";
import { parseCommand } from "./commands";
import {
  cleared,
  freshTask,
  imagesLeftOut,
  onPage,
  runBody,
  taskProblem,
  taskWarnings,
  taskWords,
  written,
  type Task,
} from "./newTask";
import type { Run, Session } from "./types";

const task = (o: Partial<Task> = {}): Task => ({
  ...freshTask("codex", "", "edit"),
  ...o,
});
const image = { media_type: "image/png", data: "x", url: "blob:1" };
const where = { name: "web-shop", path: "D:\\code\\web-shop" };

describe("a new task", () => {
  it("starts with one agent in the project folder", () => {
    expect(freshTask("claude", "opus", "read-only")).toMatchObject({
      kind: "one",
      text: "",
      agent: "claude",
      model: "opus",
      access: "read-only",
      separate: false,
      rounds: 3,
    });
  });
  it("is written on when it has words or images", () => {
    expect(written(task())).toBe(false);
    expect(written(task({ text: "  \n" }))).toBe(false);
    expect(written(task({ text: "x" }))).toBe(true);
    expect(written(task({ images: [image] }))).toBe(true);
  });
  it("loses what was sent, and nothing that was added since", () => {
    const other = { ...image, url: "blob:2" };
    const now = task({ text: "sent", images: [image, other], agent: "claude" });
    expect(cleared(now, "sent", [image])).toEqual({
      ...now,
      text: "",
      images: [other],
    });
    expect(cleared({ ...now, text: "sent and more" }, "sent", []).text).toBe(
      "sent and more",
    );
  });
});

describe("what a run sends", () => {
  it("has the fields and limits of today", () => {
    expect(
      runBody(
        task({
          kind: "race",
          text: "Do it",
          entrants: [
            { player: "codex", model: " ", effort: "high" },
            { player: "openrouter", model: " fixture-small ", effort: null },
          ],
        }),
      ),
    ).toEqual({
      kind: "race",
      prompt: "Do it",
      entrants: [
        { player: "codex", model: null, effort: "high" },
        { player: "openrouter", model: "fixture-small" },
      ],
    });
    expect(
      runBody(
        task({
          kind: "relay",
          text: "Do it",
          writer: { player: "codex", model: "", effort: null },
          reviewer: { player: "claude", model: "", effort: null },
          rounds: 5,
        }),
      ),
    ).toEqual({
      kind: "relay",
      prompt: "Do it",
      implementer: { player: "codex", model: null },
      reviewer: { player: "claude", model: null },
      max_rounds: 5,
    });
  });
  it("says when images can't go with it", () => {
    expect(imagesLeftOut(task({ images: [image] }))).toBeNull();
    expect(imagesLeftOut(task({ kind: "race" }))).toBeNull();
    expect(imagesLeftOut(task({ kind: "race", images: [image] }))).toBe(
      "A race gets the words only. Your image stays here for one agent.",
    );
    expect(imagesLeftOut(task({ kind: "relay", images: [image, image] }))).toBe(
      "A relay gets the words only. Your 2 images stay here for one agent.",
    );
  });
});

describe("what is missing", () => {
  it("is a model for every OpenRouter agent", () => {
    expect(taskProblem(task())).toBeNull();
    expect(taskProblem(task({ agent: "openrouter" }))).toBe(
      "Choose an OpenRouter model.",
    );
    expect(taskProblem(task({ agent: "openrouter", model: "a/b" }))).toBeNull();
    // Only what this kind uses counts.
    expect(taskProblem(task({ agent: "openrouter", kind: "race" }))).toBeNull();
    expect(
      taskProblem(
        task({
          kind: "relay",
          reviewer: { player: "openrouter", model: "", effort: null },
        }),
      ),
    ).toBe("Choose an OpenRouter model.");
  });
});

describe("what will be in the way", () => {
  const session = (o: Partial<Session>): Session => ({
    id: "a",
    project_id: "web",
    player: "codex",
    model: null,
    effort: null,
    permission: "edit",
    title: "Fix the total",
    status: "running",
    backend_session_id: null,
    worktree: null,
    created: 0,
    updated: 0,
    archived: false,
    ...o,
  });
  const run = (status: string) =>
    ({ id: "r", kind: "race", status, state: {} }) as Run;

  it("is another agent in the same folder, as the server refuses it", () => {
    const busy = [session({})];
    expect(taskWarnings(task(), busy, [])).toEqual([
      "“Fix the total” is still at work in the project folder, and only one session can be. Wait for it, or choose a separate copy.",
    ]);
    // Its own copy, a run, or work somewhere else: nothing in the way.
    expect(taskWarnings(task({ separate: true }), busy, [])).toEqual([]);
    expect(taskWarnings(task({ kind: "race" }), busy, [])).toEqual([]);
    expect(
      taskWarnings(task(), [session({ worktree: "D:\\copy" })], []),
    ).toEqual([]);
    expect(taskWarnings(task(), [session({ status: "idle" })], [])).toEqual([]);
  });
  it("is a session there that has to be recovered first", () => {
    expect(
      taskWarnings(task(), [session({ status: "interrupted" })], []),
    ).toEqual([
      "“Fix the total” has to be recovered before another agent can work in the project folder. Open it, or choose a separate copy.",
    ]);
  });
  it("is another run in this project", () => {
    expect(taskWarnings(task({ kind: "relay" }), [], [run("running")])).toEqual(
      [
        "A race is still running in this project, and only one run can be. Wait until it ends, or stop it.",
      ],
    );
    expect(taskWarnings(task({ kind: "relay" }), [], [run("done")])).toEqual(
      [],
    );
    expect(taskWarnings(task(), [], [run("running")])).toEqual([]);
  });
  it("is an agent that can't look at images", () => {
    const seen = task({ images: [image], agent: "antigravity" });
    expect(taskWarnings(seen, [], [])).toEqual([
      "Antigravity can’t look at images. Codex and Claude Code can.",
    ]);
    expect(taskWarnings({ ...seen, agent: "codex" }, [], [])).toEqual([]);
    expect(taskWarnings({ ...seen, kind: "race" }, [], [])).toEqual([
      "A race gets the words only. Your image stays here for one agent.",
    ]);
  });
});

describe("what will happen, in words", () => {
  it("has the access sentence of the chosen agent, and the folder", () => {
    expect(taskWords(task(), where)).toBe(
      "Codex edits files in the project. Asks before commands it doesn’t know are safe. It works directly in D:\\code\\web-shop.",
    );
    expect(taskWords(task({ access: "read-only" }), where)).toContain(
      "It changes nothing and never asks.",
    );
  });
  it("promises nothing about the project when the copy is separate", () => {
    const words = taskWords(task({ separate: true, access: "full" }), where);
    expect(words).toContain("also outside the project");
    expect(words).toContain(
      "It works in a separate folder on a new Git branch, and you decide what to commit and merge. This needs a Git project.",
    );
    expect(words).not.toContain("D:\\code");
  });
  it("names who runs a race, and who can stop to ask", () => {
    const words = taskWords(
      task({
        kind: "race",
        entrants: [
          { player: "codex", model: "", effort: null },
          { player: "claude", model: "opus", effort: null },
          { player: "codex", model: "", effort: null },
        ],
      }),
      where,
    );
    expect(words).toContain(
      "Codex, Claude Code (opus) and Codex do the same task, each in its own copy of web-shop on a new branch.",
    );
    expect(words).toContain("Codex can stop to ask you.");
    expect(words).toContain("at least one commit");
    expect(
      taskWords(
        task({
          kind: "race",
          entrants: [
            { player: "claude", model: "", effort: null },
            { player: "antigravity", model: "", effort: null },
          ],
        }),
        where,
      ),
    ).not.toContain("ask you");
  });
  it("says how long a relay goes on", () => {
    const words = (rounds: number) =>
      taskWords(task({ kind: "relay", rounds }), where);
    expect(words(3)).toContain(
      "Codex writes in its own copy of web-shop on a new branch. Claude Code reads and reviews, and changes nothing. They repeat until the reviewer approves, 3 rounds at most.",
    );
    expect(words(1)).toContain("There is one round.");
  });
  it("says that a run may edit whatever the default is, and who can ask", () => {
    const runs = (kind: "race" | "relay", player: string) =>
      taskWords(
        task({
          kind,
          access: "read-only",
          entrants: [
            { player: "claude", model: "", effort: null },
            { player, model: "", effort: null },
          ],
          writer: { player, model: "", effort: null },
        }),
        where,
      );
    expect(runs("race", "antigravity")).toContain(
      "They have “Edit” access, whatever your default is.",
    );
    expect(runs("relay", "codex")).toContain(
      "Codex has “Edit” access, whatever your default is, and can stop to ask you.",
    );
    expect(runs("relay", "claude")).toContain(
      "Claude Code has “Edit” access, whatever your default is. You decide",
    );
  });
});

describe("commands on the page of a new task", () => {
  const run = (text: string, o: Partial<Task> = {}) =>
    onPage(parseCommand(text), task(o));

  it("lets a task through", () => {
    expect(run("Fix the total")).toBeNull();
    expect(run("/help me read this trace")).toBeNull();
  });
  it("sets the model here, not in the session behind", () => {
    expect(run("/model opus")).toEqual({
      change: { text: "", model: "opus" },
      hint: "Model set to opus.",
    });
    expect(run("/model")).toEqual({
      change: { text: "" },
      hint: "Usage: /model <model id>",
    });
    expect(run("/model opus", { kind: "race" })).toEqual({
      change: { text: "" },
      hint: "Choose each agent’s model beside its name.",
    });
  });
  it("never stops or verifies the session behind the page", () => {
    for (const text of ["/stop", "/verify"])
      expect(run(text)).toEqual({
        change: { text: "" },
        hint: `${text} works in an open session. This one hasn’t started yet.`,
      });
  });
  it("lists the commands, and keeps a text that only looks like one", () => {
    expect(run("/help")?.hint).toContain("/verify: Run the project");
    expect(run("/deploy")).toEqual({
      change: {},
      error:
        "Unknown command /deploy. Type /help for the list, or start the message with a space to send it to the agent as it is.",
    });
  });
});
