/** A mark beside the words: a pen where someone works, a closing bar where they are done. */
export type Sign = "pen" | "end" | "fault";
export type Words = { text: string; sign?: Sign };

export const OTHERS: ReadonlyMap<string, string> = new Map([
  ["cancelling", "Stopping"],
  ["interrupted", "Interrupted"],
  ["cleanup_failed", "Needs attention"],
  ["merged", "Merged"],
  ["discarded", "Discarded"],
]);

/** Beside the title of the open session. `began` is whether it has had a turn. */
export function sessionWords(
  status: string,
  agent: string,
  began: boolean,
): Words {
  if (status === "running") return { sign: "pen", text: `${agent} is working` };
  if (status === "waiting_permission")
    return { text: `${agent} needs approval` };
  if (status === "error") return { sign: "fault", text: `${agent} failed` };
  if (status === "cancelled") return { text: `${agent} was stopped` };
  if (status === "idle")
    return began
      ? { sign: "end", text: `${agent} finished` }
      : { text: "Ready" };
  return { text: OTHERS.get(status) ?? status };
}

/** `live` has a line of its own under the title; the rest is one word at the end. */
export type RowWords = Words & { live: boolean; strong?: boolean };

/** In the list of sessions. `news` is what ended and wasn't looked at yet. Null when there
 * is nothing to say but how long ago it was. */
export function rowWords(
  status: string,
  who: string,
  news: string | null,
): RowWords | null {
  if (status === "running")
    return { live: true, sign: "pen", text: `${who} working` };
  if (status === "waiting_permission")
    return { live: true, strong: true, text: `${who} needs approval` };
  if (news === "failed")
    return { live: true, sign: "fault", text: `${who} failed` };
  if (news === "finished")
    return { live: true, strong: true, sign: "end", text: `${who} is done` };
  if (status === "error" || status === "failed")
    return { live: false, text: "Failed" };
  if (status === "cancelled") return { live: false, text: "Stopped" };
  const other = OTHERS.get(status);
  return other ? { live: false, text: other } : null;
}

const MINUTE = 60,
  HOUR = 3600,
  DAY = 86400;

/** How long ago, in seconds since 1970. */
export function age(then: number, now: number): string {
  const s = now - then;
  if (s < MINUTE) return "now";
  if (s < HOUR) return `${Math.floor(s / MINUTE)} min`;
  if (s < 2 * DAY) return `${Math.floor(s / HOUR)} h`;
  return `${Math.floor(s / DAY)} d`;
}
