import {
  runKey,
  runTitle,
  sessionKey,
  type Need,
  type ProjectState,
} from "./attention";
import { runStatus } from "./Runs";
import { age, OTHERS } from "./sessionWords";
import type { Session } from "./types";

export type Group = "Sessions" | "Actions" | "Projects";
export type Entry = {
  key: string;
  group: Group;
  title: string;
  /** Beside the title: the project, or where it is. */
  about: string;
  /** At the end: what is going on, or the keys that do the same. */
  state: string;
  fault: boolean;
};

/** With nothing typed the actions must stay in view; with words, all that match may come. */
const SHOWN = 8,
  SHOWN_FOUND = 40;

const NEWS = {
  approval: "Needs approval",
  blocked: "Blocked",
  failed: "Failed",
  finished: "Done",
};
const sessionState = (session: Session) =>
  session.status === "running"
    ? "Working"
    : session.status === "error" || session.status === "failed"
      ? "Failed"
      : session.status === "cancelled"
        ? "Stopped"
        : OTHERS.get(session.status);

/** The sessions and runs of every project: first what needs the user, then the newest. */
export function found(
  states: readonly ProjectState[],
  needs: readonly Need[],
  projectName: (id: string) => string,
  now: number,
): Entry[] {
  const news = new Map(needs.map((need, at) => [need.key, { need, at }]));
  const row = (
    key: string,
    projectId: string,
    title: string,
    state: string | undefined,
    updated: number,
  ) => {
    const kind = news.get(key)?.need.kind;
    const words = kind ? NEWS[kind] : (state ?? age(updated, now));
    return {
      updated,
      at: news.get(key)?.at ?? needs.length,
      entry: {
        key,
        group: "Sessions" as const,
        title,
        about: projectName(projectId),
        state: words,
        fault: words === "Failed",
      },
    };
  };
  return states
    .flatMap(({ projectId, sessions, runs }) => [
      ...sessions.map((item) =>
        row(
          sessionKey(item.id),
          projectId,
          item.title,
          sessionState(item),
          item.updated,
        ),
      ),
      ...runs.map((run) =>
        row(
          runKey(run.id),
          projectId,
          runTitle(run),
          run.status === "done"
            ? undefined
            : (runStatus[run.status] ?? run.status),
          run.updated,
        ),
      ),
    ])
    .sort((a, b) => a.at - b.at || b.updated - a.updated)
    .map(({ entry }) => entry);
}

const wordsOf = (query: string) =>
  query.toLowerCase().split(/\s+/).filter(Boolean);

/** What has every word of the query, in any order. */
export function matching(entries: readonly Entry[], query: string): Entry[] {
  const words = wordsOf(query);
  return entries.filter(({ title, about }) => {
    const text = `${title} ${about}`.toLowerCase();
    return words.every((word) => text.includes(word));
  });
}

export function shortList(
  entries: readonly Entry[],
  query: string,
): { shown: Entry[]; more: number } {
  const shown = entries.slice(0, query.trim() ? SHOWN_FOUND : SHOWN);
  return { shown, more: entries.length - shown.length };
}

/** The title in parts, to mark the ones that were looked for. */
export function pieces(
  title: string,
  query: string,
): { text: string; hit: boolean }[] {
  const words = wordsOf(query).map((word) =>
    word.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"),
  );
  if (!words.length) return [{ text: title, hit: false }];
  // With one group, split() gives what lies between the finds and the finds in turn.
  return title
    .split(new RegExp(`(${words.join("|")})`, "gi"))
    .map((text, at) => ({ text, hit: at % 2 === 1 }))
    .filter(({ text }) => text);
}
