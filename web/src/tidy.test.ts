import { describe, expect, it } from "vitest";
import { newTitle, noArchive, noDelete, nextSession, noRemoval } from "./tidy";
import type { Run, Session } from "./types";

const session = (id: string, more: Partial<Session> = {}): Session => ({
  id,
  project_id: "p",
  player: "codex",
  model: null,
  effort: null,
  permission: "edit",
  title: id,
  status: "idle",
  backend_session_id: null,
  worktree: null,
  created: 1,
  updated: 1,
  archived: false,
  ...more,
});
const race = (status: string, ...ids: string[]) =>
  ({
    status,
    state: { members: ids.map((session_id) => ({ session_id })) },
  }) as unknown as Run;

describe("what can be done with a session", () => {
  it("is everything when it is over", () => {
    expect(noArchive(session("a"), [])).toBe("");
    expect(noDelete(session("a"), [])).toBe("");
  });
  it("is nothing while it works or needs recovery", () => {
    for (const status of [
      "running",
      "waiting_permission",
      "cancelling",
      "interrupted",
      "cleanup_failed",
    ]) {
      expect(noArchive(session("a", { status }), []), status).not.toBe("");
      expect(noDelete(session("a", { status }), []), status).not.toBe("");
    }
  });
  it("is no deletion in a run, and no archive while that goes on", () => {
    expect(noDelete(session("a"), [race("done", "b", "a")])).toMatch(/archive/);
    expect(noArchive(session("a"), [race("done", "a")])).toBe("");
    expect(noArchive(session("a"), [race("running", "a")])).not.toBe("");
    expect(noDelete(session("a"), [race("running", "b")])).toBe("");
  });
  it("is no deletion while its own copy may hold work", () => {
    const own = { worktree: "D:\\copies\\1" };
    expect(noDelete(session("a", own), [])).toMatch(/Merge or discard/);
    expect(noDelete(session("a", { ...own, status: "merged" }), [])).toBe("");
    expect(noArchive(session("a", own), [])).toBe("");
  });
});

describe("a project", () => {
  it("stays in the list while something goes on in it", () => {
    expect(noRemoval([session("a")], [race("done", "a")])).toBe("");
    expect(noRemoval([session("a", { status: "running" })], [])).not.toBe("");
    expect(noRemoval([], [race("keeping")])).not.toBe("");
  });
});

describe("a new title", () => {
  it("is one line without spaces around it, as the server takes it", () => {
    expect(newTitle("  Fix the\tcart ", "old")).toBe("Fix the cart");
    expect(newTitle("x".repeat(300), "old")).toHaveLength(200);
  });
  it("is nothing when nothing changes", () => {
    expect(newTitle("  ", "old")).toBeNull();
    expect(newTitle(" old ", "old")).toBeNull();
  });
});

describe("the session to show when one goes", () => {
  const list = [
    session("a"),
    session("b", { archived: true }),
    session("c"),
    session("d"),
  ];
  it("is the one below it, else the one above", () => {
    expect(nextSession(list, "a")?.id).toBe("c");
    expect(nextSession(list, "d")?.id).toBe("c");
  });
  it("is none when only archived ones are left", () => {
    expect(nextSession(list.slice(0, 2), "a")).toBeNull();
  });
});
