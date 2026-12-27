import type { Run, Session } from "./types";

/** What waits for the user, in any project, and what ended while they were elsewhere. */
export type NeedKind = "approval" | "blocked" | "failed" | "finished";
export type Need = {
  key: string;
  kind: NeedKind;
  projectId: string;
  sessionId?: string;
  runId?: string;
  player?: string;
  title: string;
  since: number;
};
export type ProjectState = {
  projectId: string;
  sessions: readonly Session[];
  runs: readonly Run[];
};
type Open = { session: string | null; run: string | null };
/** What this window has seen. News is what ended since then and wasn't opened yet. */
export type Watch = {
  active: ReadonlySet<string>;
  updated: ReadonlyMap<string, number>;
  news: ReadonlyMap<string, "failed" | "finished">;
};

const ACTIVE = new Set([
  "running",
  "waiting_permission",
  "cancelling",
  "keeping",
]);
const BLOCKED = new Set(["interrupted", "cleanup_failed"]);
const ORDER: NeedKind[] = ["approval", "blocked", "failed", "finished"];

export const sessionKey = (id: string) => `s:${id}`;
export const runKey = (id: string) => `r:${id}`;

const outcome = (status: string): "failed" | "finished" | null =>
  status === "error" || status === "failed"
    ? "failed"
    : status === "idle" || status === "done"
      ? "finished"
      : null;

/** The sessions of a run: the run speaks for them when they end. */
const membersOf = (state: ProjectState) =>
  new Set(
    state.runs.flatMap((run) => run.state.members.map((m) => m.session_id)),
  );

export function watch(
  before: Watch | null,
  projects: readonly ProjectState[],
  open: Open,
): Watch {
  // What isn't in the lists now stays known: a list is empty for a moment while it loads.
  const active = new Set(before?.active),
    updated = new Map(before?.updated),
    news = new Map(before?.news);
  const look = (key: string, status: string, at: number, isOpen: boolean) => {
    updated.set(key, at);
    if (ACTIVE.has(status)) {
      active.add(key);
      news.delete(key);
      return;
    }
    active.delete(key);
    const end = outcome(status);
    // What was there when the window opened is not news.
    if (!before || !end || isOpen) {
      news.delete(key);
      return;
    }
    const ended =
      before.active.has(key) ||
      before.news.has(key) ||
      (before.updated.has(key) && at > before.updated.get(key)!);
    if (ended) news.set(key, end);
  };
  for (const project of projects) {
    const members = membersOf(project);
    for (const run of project.runs)
      look(runKey(run.id), run.status, run.updated, open.run === run.id);
    for (const s of project.sessions)
      if (!members.has(s.id))
        look(sessionKey(s.id), s.status, s.updated, open.session === s.id);
  }
  return { active, updated, news };
}

export function runTitle(run: Run): string {
  const first = run.state.prompt.split("\n")[0].slice(0, 48);
  return `${run.kind === "race" ? "Race" : "Relay"}: ${first}`;
}

export function needs(
  projects: readonly ProjectState[],
  { news }: Watch,
): Need[] {
  const found: Need[] = [];
  for (const { projectId, sessions, runs } of projects) {
    for (const s of sessions) {
      const key = sessionKey(s.id);
      const kind =
        s.status === "waiting_permission"
          ? "approval"
          : BLOCKED.has(s.status)
            ? "blocked"
            : news.get(key);
      if (kind)
        found.push({
          key,
          kind,
          projectId,
          sessionId: s.id,
          player: s.player,
          title: s.title,
          since: s.updated,
        });
    }
    for (const run of runs) {
      const kind = news.get(runKey(run.id));
      if (kind)
        found.push({
          key: runKey(run.id),
          kind,
          projectId,
          runId: run.id,
          title: runTitle(run),
          since: run.updated,
        });
    }
  }
  return found.sort(
    (a, b) =>
      ORDER.indexOf(a.kind) - ORDER.indexOf(b.kind) || a.since - b.since,
  );
}

/** The one after the last one visited, and then the first again. */
export function nextNeed(
  all: readonly Need[],
  last: string | null,
): Need | null {
  if (!all.length) return null;
  const at = all.findIndex((need) => need.key === last);
  return all[(at + 1) % all.length];
}

/** The order to show while the pointer or the focus is in a list: what is there stays where
 * it is, and what is new goes below it, so that a click hits what the user aimed at. */
export function stableOrder(
  shown: readonly string[],
  now: readonly string[],
): string[] {
  const left = shown.filter((id) => now.includes(id));
  return [...left, ...now.filter((id) => !left.includes(id))];
}

export const isActive = (projects: readonly ProjectState[]) =>
  projects.some(
    ({ sessions, runs }) =>
      sessions.some((s) => ACTIVE.has(s.status)) ||
      runs.some((run) => ACTIVE.has(run.status)),
  );
