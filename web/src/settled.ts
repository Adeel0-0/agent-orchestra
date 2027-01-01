/** How long no event may come before the page asks for what the events changed. */
export const QUIET = 100;
/** The longest a change waits while events keep coming. */
export const MAX_WAIT = 1000;

/** Calls `run` once for many events. When a session opens, the server sends all of its old
 * events again and doesn't say where the new ones begin, so this waits until they stop for a
 * moment. One `run` is under way at a time, and at most one more waits for it. */
export function refresher(run: () => unknown) {
  let since: number | null = null, // when the first change came that wasn't asked about
    timer: ReturnType<typeof setTimeout> | undefined,
    running = false,
    stopped = false;
  function wait() {
    clearTimeout(timer);
    if (since === null || running || stopped) return;
    const left = since + MAX_WAIT - Date.now();
    timer = setTimeout(() => void ask(), Math.max(0, Math.min(QUIET, left)));
  }
  async function ask() {
    since = null;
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
    /** An event came; `changes` is whether the page has to ask because of it. */
    seen(changes: boolean) {
      if (changes) since ??= Date.now();
      wait();
    },
    stop() {
      stopped = true;
      clearTimeout(timer);
    },
  };
}
