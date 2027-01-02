import { describe, expect, it } from "vitest";
import {
  isActive,
  needs,
  nextNeed,
  stableOrder,
  watch,
  type ProjectState,
} from "./attention";
import type { Run, Session } from "./types";

const session = (id: string, status: string, updated = 1): Session => ({
  id,
  project_id: "p",
  player: "codex",
  model: null,
  effort: null,
  permission: "edit",
  title: `Title ${id}`,
  status,
  backend_session_id: null,
  worktree: null,
  created: 0,
  updated,
  archived: false,
});
const run = (id: string, status: string, members: string[] = []): Run =>
  ({
    id,
    project_id: "p",
    kind: "race",
    status,
    created: 0,
    updated: 1,
    state: {
      prompt: `Run ${id}`,
      members: members.map((session_id) => ({ session_id })),
      rounds: [],
      verify: {},
      notes: [],
    },
  }) as unknown as Run;
const lists = (sessions: Session[], runs: Run[] = []): ProjectState[] => [
  { projectId: "p", sessions, runs },
];
type Open = { session: string | null; run: string | null };
const closed: Open = { session: null, run: null };
const after = (first: ProjectState[], next: ProjectState[], open = closed) =>
  needs(next, watch(watch(null, first, closed), next, open));

describe("what needs the user", () => {
  it("lists requests first, the longest waiting on top, then blocked ones", () => {
    const now = lists([
      session("blocked", "interrupted", 1),
      session("late", "waiting_permission", 9),
      session("early", "waiting_permission", 5),
      session("fine", "running", 2),
    ]);
    expect(
      needs(now, watch(null, now, closed)).map((n) => [n.sessionId, n.kind]),
    ).toEqual([
      ["early", "approval"],
      ["late", "approval"],
      ["blocked", "blocked"],
    ]);
  });
  it("covers every project", () => {
    const now = [
      { projectId: "a", sessions: [], runs: [] },
      {
        projectId: "b",
        sessions: [session("x", "waiting_permission")],
        runs: [],
      },
    ];
    expect(needs(now, watch(null, now, closed))[0]).toMatchObject({
      projectId: "b",
      sessionId: "x",
    });
  });
  it("tells what ended while the user was elsewhere, failures first", () => {
    const found = after(
      lists([session("a", "running"), session("b", "running")]),
      lists([session("a", "idle", 2), session("b", "error", 2)]),
    );
    expect(found.map((n) => [n.sessionId, n.kind])).toEqual([
      ["b", "failed"],
      ["a", "finished"],
    ]);
  });
  it("notices a turn that was over between two looks", () => {
    const found = after(
      lists([session("a", "idle", 1)]),
      lists([session("a", "idle", 2)]),
    );
    expect(found.map((n) => n.kind)).toEqual(["finished"]);
  });
  it("is quiet about the past, the open session and what the user stopped", () => {
    const old = lists([session("a", "error"), session("b", "idle")]);
    expect(needs(old, watch(null, old, closed))).toEqual([]);
    const running = lists([session("a", "running")]);
    expect(
      after(running, lists([session("a", "idle", 2)]), {
        session: "a",
        run: null,
      }),
    ).toEqual([]);
    expect(after(running, lists([session("a", "cancelled", 2)]))).toEqual([]);
    expect(after(running, lists([session("a", "merged", 2)]))).toEqual([]);
  });
  it("forgets news once the session was opened", () => {
    const first = lists([session("a", "running")]),
      done = lists([session("a", "idle", 2)]);
    const seen = watch(watch(watch(null, first, closed), done, closed), done, {
      session: "a",
      run: null,
    });
    expect(needs(done, watch(seen, done, closed))).toEqual([]);
  });
  it("keeps the news while a project's list is being loaded again", () => {
    const first = lists([session("a", "running")]),
      done = lists([session("a", "idle", 2)]),
      empty = lists([]);
    const seen = [done, empty, done].reduce(
      (before, now) => watch(before, now, closed),
      watch(null, first, closed),
    );
    expect(needs(done, seen).map((n) => n.kind)).toEqual(["finished"]);
  });
  it("speaks of a run once, not of each of its sessions", () => {
    const found = after(
      lists([session("m", "running")], [run("r", "running", ["m"])]),
      lists([session("m", "idle", 2)], [run("r", "done", ["m"])]),
    );
    expect(found.map((n) => [n.runId, n.kind])).toEqual([["r", "finished"]]);
    // But an entrant that waits for an answer holds up the whole run.
    const asks = lists(
      [session("m", "waiting_permission")],
      [run("r", "running", ["m"])],
    );
    expect(needs(asks, watch(null, asks, closed))[0]).toMatchObject({
      sessionId: "m",
      kind: "approval",
    });
  });
});

describe("nextNeed", () => {
  const now = lists([
    session("a", "waiting_permission", 1),
    session("b", "waiting_permission", 2),
  ]);
  const all = needs(now, watch(null, now, closed));
  it("goes from one to the next and starts again", () => {
    expect(nextNeed(all, null)?.sessionId).toBe("a");
    expect(nextNeed(all, "s:a")?.sessionId).toBe("b");
    expect(nextNeed(all, "s:b")?.sessionId).toBe("a");
    expect(nextNeed(all, "s:gone")?.sessionId).toBe("a");
    expect(nextNeed([], null)).toBeNull();
  });
});

describe("a list under the pointer", () => {
  it("keeps its order, and adds nothing above what is there", () => {
    expect(stableOrder(["a", "b", "c"], ["new", "c", "a"])).toEqual([
      "a",
      "c",
      "new",
    ]);
    expect(stableOrder([], ["a", "b"])).toEqual(["a", "b"]);
  });
});

describe("isActive", () => {
  it("looks often only while something works", () => {
    expect(isActive(lists([session("a", "idle")]))).toBe(false);
    expect(isActive(lists([session("a", "waiting_permission")]))).toBe(true);
    expect(isActive(lists([], [run("r", "running")]))).toBe(true);
  });
});
