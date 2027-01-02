import { useSyncExternalStore } from "react";
import { fullTime, shortTime } from "./messageTime";

/** The day, looked at again when the user comes back to the window: a turn that is over isn't
 * drawn again by itself, and "14:32" may be yesterday by then. */
const watch = (tell: () => void) => {
  window.addEventListener("focus", tell);
  return () => window.removeEventListener("focus", tell);
};
const today = () => new Date().toDateString();

/** When something was said: short to the eye, in full to a screen reader. */
export function SentTime({ at }: { at: number }) {
  useSyncExternalStore(watch, today);
  return (
    <time
      className="message-time"
      dateTime={new Date(at * 1000).toISOString()}
      title={fullTime(at)}
    >
      <span aria-hidden="true">{shortTime(at, Date.now() / 1000)}</span>
      <span className="unseen">{fullTime(at)}</span>
    </time>
  );
}
