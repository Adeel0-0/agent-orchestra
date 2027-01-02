import { describe, expect, it } from "vitest";
import type { Need, ProjectState } from "./attention";
import { found, matching, pieces, shortList, type Entry } from "./find";
import type { Run, Session } from "./types";

const session = (o: Partial<Session>): Session => ({
  id: "a",
  project_id: "web",
  player: "codex",
  model: null,
  effort: null,
  permission: "edit",
  title: "Fix the total",
  status: "idle",
  backend_session_id: null,
  worktree: null,
  created: 0,
  updated: 100,
  archived: false,
  ...o,
});
const run = (o: Partial<Run>): Run => ({
  id: "r",
  project_id: "web",
  kind: "race",
  status: "running",
  created: 0,
  updated: 50,
  state: { prompt: "Speed up", members: [], rounds: [], verify: {}, notes: [] },
  ...o,
});
const NOW = 100 + 3 * 3600;
const name = (id: string) => ({ web: "web-shop", api: "api-server" })[id] ?? "";
const list = (states: ProjectState[], needs: Need[] = []) =>
  found(states, needs, name, NOW);

describe("the sessions and runs of all projects", () => {
  const states: ProjectState[] = [
    {
      projectId: "web",
      sessions: [
        session({ id: "old", updated: 10, status: "merged" }),
        session({ id: "busy", updated: 90, status: "running" }),
      ],
      runs: [run({})],
    },
    {
      projectId: "api",
      sessions: [
        session({ id: "ask", updated: 5, status: "waiting_permission" }),
        session({ id: "calm", updated: 100 }),
        session({ id: "bad", updated: 1, status: "error" }),
      ],
      runs: [],
    },
  ];
  const need = {
    key: "s:ask",
    kind: "approval",
    projectId: "api",
    sessionId: "ask",
    title: "Fix the total",
    since: 5,
  } as Need;

  it("starts with what needs the user, then the newest", () => {
    expect(list(states, [need]).map((entry) => entry.key)).toEqual([
      "s:ask",
      "s:calm",
      "s:busy",
      "r:r",
      "s:old",
      "s:bad",
    ]);
  });
  it("says where each one is and what is going on", () => {
    const all = new Map(list(states, [need]).map((e) => [e.key, e]));
    expect(all.get("s:ask")).toMatchObject({
      about: "api-server",
      state: "Needs approval",
      fault: false,
    });
    expect(all.get("s:busy")?.state).toBe("Working");
    expect(all.get("s:old")?.state).toBe("Merged");
    expect(all.get("s:calm")?.state).toBe("3 h");
    expect(all.get("s:bad")).toMatchObject({ state: "Failed", fault: true });
    expect(all.get("r:r")).toMatchObject({
      title: "Race: Speed up",
      state: "Running",
    });
  });
});

describe("looking for words", () => {
  const entry = (title: string, about = ""): Entry => ({
    key: title,
    group: "Sessions",
    title,
    about,
    state: "",
    fault: false,
  });
  const all = [entry("Rename price fields", "web-shop"), entry("Price list")];

  it("wants every word, in the title or beside it", () => {
    const titles = (q: string) => matching(all, q).map((e) => e.title);
    expect(titles("")).toHaveLength(2);
    expect(titles("PRI")).toHaveLength(2);
    expect(titles("pri shop")).toEqual(["Rename price fields"]);
    expect(titles("price nothing")).toEqual([]);
    expect(titles(".*")).toEqual([]);
  });
  it("marks what was found, and changes no letter", () => {
    expect(pieces("Rename price fields", "pri re")).toEqual([
      { text: "Re", hit: true },
      { text: "name ", hit: false },
      { text: "pri", hit: true },
      { text: "ce fields", hit: false },
    ]);
    const odd = "İstanbul <b>İx</b>";
    expect(
      pieces(odd, "x")
        .map((piece) => piece.text)
        .join(""),
    ).toBe(odd);
    expect(pieces("Price", "")).toEqual([{ text: "Price", hit: false }]);
  });
  it("shows a few sessions first and says how many more there are", () => {
    const many = Array.from({ length: 60 }, (_, i) => entry(`S ${i}`));
    expect(shortList(many, "")).toMatchObject({ more: 52 });
    expect(shortList(many, "").shown).toHaveLength(8);
    expect(shortList(many, "s").shown).toHaveLength(40);
    expect(shortList(all, "")).toEqual({ shown: all, more: 0 });
  });
});
