import type { Session } from "./types";
import type { Wish } from "./wishes";

export type Ways = {
  /** What is chosen now and the server doesn't have yet. */
  wish: (sid: string) => Wish | undefined;
  send: (sid: string, wish: Wish) => Promise<Session>;
  /** Takes what was sent out of the wishes, before it returns. No session: it was refused. */
  settled: (sid: string, sent: Wish, session: Session | null) => void;
};

/** Tells the server what was chosen for a session, one request at a time, until nothing is
 * left: what is chosen while it answers counts too. It fails when a choice is refused.
 * `under` has the requests that are on their way. */
export function grant(
  under: Map<string, Promise<void>>,
  ways: Ways,
  sid: string,
): Promise<void> {
  const again = () => grant(under, ways, sid),
    before = under.get(sid);
  if (before) return before.then(again);
  const sent = ways.wish(sid);
  if (!sent) return Promise.resolve();
  const over = (session: Session | null) => {
    under.delete(sid);
    ways.settled(sid, sent, session);
  };
  const work = ways.send(sid, sent).then(over, (error) => {
    over(null);
    throw error;
  });
  under.set(sid, work);
  return work.then(again);
}
