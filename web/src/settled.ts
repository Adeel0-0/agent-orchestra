/** How long no event may come before the page asks for what the events changed. */
export const QUIET = 100;
/** The longest a change waits while events keep coming. */
export const MAX_WAIT = 1000;

/** How old an event may be, in milliseconds, to have just happened. */
const FRESH = 2000;

/** Whether an event just happened, by its own time in seconds. If the server's clock differs
 * from this one, it only looks old, and the page asks a moment later. */
export const isFreshEvent = (event: Record<string, unknown>, now: number) =>
  typeof event.timestamp === "number" &&
  Math.abs(now - event.timestamp * 1000) <= FRESH;

/** Calls `run` once for many events. When a session opens, the server sends all of its old
 * events again and doesn't say where the new ones begin, so this waits until they stop for a
 * moment. A change that just happened doesn't wait: who leaves the session right after its end
 * would be told of it as news. One `run` is under way at a time, and at most one more waits. */
export function refresher(run: () => unknown) {
  let since: number | null = null, // when the first change came that wasn't asked about
    timer: ReturnType<typeof setTimeout> | undefined,
    now = false, // one of these changes just happened
    running = false,
    stopped = false;
  function wait() {
    clearTimeout(timer);
    if (since === null || running || stopped) return;
    if (now) {
      void ask();
      return;
    }
    const left = since + MAX_WAIT - Date.now();
    timer = setTimeout(() => void ask(), Math.max(0, Math.min(QUIET, left)));
  }
  async function ask() {
    since = null;
    now = false;
    running = true;
    try {
      await run();
    } catch {
      /* `run` says itself what went wrong */
    } finally {
      running = false;
      wait();
    }
  }
  return {
    /** An event came; `changes` is whether the page has to ask because of it, and `fresh`
     * whether it just happened. */
    seen(changes: boolean, fresh = false) {
      if (changes) {
        since ??= Date.now();
        now ||= fresh;
      }
      wait();
    },
    stop() {
      stopped = true;
      clearTimeout(timer);
    },
  };
}
