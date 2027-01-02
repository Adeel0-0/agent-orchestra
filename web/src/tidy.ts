import type { Run, Session } from "./types";

/** What can be done to keep the lists short, and why not now. The server decides; this only says
 * it before somebody tries. An empty text means that it can be done. */
const WORKS = new Set(["running", "waiting_permission", "cancelling"]),
  BLOCKED = new Set(["interrupted", "cleanup_failed"]),
  CLOSED = new Set(["merged", "discarded"]),
  GOES_ON = new Set(["running", "keeping"]);

const has = (run: Run, id: string) =>
  run.state.members.some((member) => member.session_id === id);

const notAtRest = ({ status }: Session): string =>
  WORKS.has(status)
    ? "Not while the agent works."
    : BLOCKED.has(status)
      ? "It needs recovery first."
      : "";

export const noArchive = (session: Session, runs: readonly Run[]): string =>
  notAtRest(session) ||
  (runs.some((run) => GOES_ON.has(run.status) && has(run, session.id))
    ? "Not while its race or relay goes on."
    : "");

export const noDelete = (session: Session, runs: readonly Run[]): string =>
  notAtRest(session) ||
  (runs.some((run) => has(run, session.id))
    ? "It belongs to a race or a relay. You can archive it."
    : session.worktree && !CLOSED.has(session.status)
      ? "Its separate copy may hold work. Merge or discard it first."
      : "");

export const noRemoval = (
  sessions: readonly Session[],
  runs: readonly Run[],
): string =>
  runs.some((run) => GOES_ON.has(run.status)) ||
  sessions.some((session) => notAtRest(session))
    ? "Not while something works or needs recovery in it."
    : "";

/** The longest title that the server takes. */
const MOST_LETTERS = 200;

/** What was written as a title, or null when it is empty or the same as before. */
export function newTitle(written: string, before: string): string | null {
  const title = [...written.replace(/[\s\p{Cc}]+/gu, " ").trim()]
    .slice(0, MOST_LETTERS)
    .join("");
  return title && title !== before ? title : null;
}

/** What to open when a session leaves the list: the one below it, else the one above. */
export function nextSession(
  list: readonly Session[],
  gone: string,
): Session | null {
  const at = list.findIndex((session) => session.id === gone),
    stays = (session: Session) => !session.archived && session.id !== gone;
  return (
    list.slice(at + 1).find(stays) ??
    list.slice(0, Math.max(at, 0)).filter(stays).at(-1) ??
    null
  );
}
