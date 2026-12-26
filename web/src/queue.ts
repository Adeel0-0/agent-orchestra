import { ApiError } from "./api";
import type { PendingImage } from "./images";
import type { StreamEvent } from "./types";

/** A message written while the agent works, waiting for its turn. */
export type QueuedMessage = {
  id: number;
  text: string;
  images: PendingImage[];
};
/** The waiting messages of each session. They live in this window only. */
export type Queues = Readonly<Record<string, readonly QueuedMessage[]>>;

export function enqueue(
  queues: Queues,
  session: string,
  message: QueuedMessage,
): Queues {
  return { ...queues, [session]: [...(queues[session] ?? []), message] };
}

export function takeQueued(
  queues: Queues,
  session: string,
  id: number,
): Queues {
  const { [session]: queue, ...others } = queues;
  const left = queue?.filter((message) => message.id !== id) ?? [];
  return left.length ? { ...others, [session]: left } : others;
}

/** Whether the newest turn reported an error, even if it then ended normally. */
export function lastTurnFailed(events: readonly StreamEvent[]): boolean {
  const start = events.map((event) => event.type).lastIndexOf("message.user");
  return events.slice(start + 1).some((event) => event.type === "error");
}

/** Waits between tries while the server still cleans up after the last turn. */
const RETRY_MS = [150, 300, 600, 1200, 2400];

/** Sends a message right after a turn. The Go server refuses it (409) until it has
 * cleaned up, so that is tried again for a while. False means the user stopped it. */
export async function sendWhenFree(
  send: () => Promise<void>,
  stopped: () => boolean,
  wait = (ms: number) => new Promise<void>((done) => setTimeout(done, ms)),
): Promise<boolean> {
  for (let attempt = 0; ; attempt++) {
    try {
      await send();
      return true;
    } catch (error) {
      const busy = error instanceof ApiError && error.status === 409;
      if (!busy || attempt === RETRY_MS.length) throw error;
    }
    if (!stopped()) await wait(RETRY_MS[attempt]);
    if (stopped()) return false;
  }
}

/** The message to send now by itself, if any. After a turn that was stopped or failed
 * the queue waits: the next message may no longer be what the user wants. */
export function nextQueued(
  queue: readonly QueuedMessage[] | undefined,
  state: { status: string; busy: boolean; connected: boolean; held: boolean },
): QueuedMessage | null {
  const ready =
    state.status === "idle" && !state.busy && state.connected && !state.held;
  return (ready && queue?.[0]) || null;
}
