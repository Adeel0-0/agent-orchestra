import type { StreamEvent } from "./types";

/** What the setting says. The page tells about every session and run it watches
 * (`useAttention`), and only while `document.hidden`; a check only of the open session. A browser
 * gives its permission to one port, and every start has another. */
export const NOTIFY_ABOUT =
  "While this window is hidden or minimized, tell me when any session or run, in any project, needs an approval, is blocked, finishes or fails. For the open session, also when verifying ends. Turn it on again after each start: the browser\u2019s permission doesn\u2019t last longer.";

export type DesktopNotice = { title: string; body: string };

/** Whether an event is news: newer than what was already announced, and recorded
 * after the session was opened in this tab (openedAt, seconds). The second test keeps
 * a reload in a background tab from announcing the replayed history. */
export function isFresh(
  event: StreamEvent,
  announcedSeq: number,
  openedAt: number,
): boolean {
  const at = typeof event.timestamp === "number" ? event.timestamp : 0;
  return event.seq > announcedSeq && at >= openedAt;
}

/** What, if anything, to tell the user about an event while the tab is hidden.
 * Only moments that need the user: an approval, the end of a turn, a verification. */
export function notificationFor(
  event: StreamEvent,
  sessionTitle: string,
): DesktopNotice | null {
  switch (event.type) {
    case "permission.requested":
      return {
        title: "Approval needed",
        body: `${sessionTitle}: ${String(event.tool ?? "action")}`,
      };
    case "turn.completed":
      if (event.stop_reason === "cancelled") return null; // the user stopped it
      return event.stop_reason === "end_turn"
        ? { title: "Turn finished", body: sessionTitle }
        : { title: "Turn stopped with an error", body: sessionTitle };
    case "verify.result":
      return {
        title:
          event.ok === true ? "Verification passed" : "Verification failed",
        body: `${sessionTitle}: ${String(event.message ?? "")}`,
      };
    default:
      return null;
  }
}
