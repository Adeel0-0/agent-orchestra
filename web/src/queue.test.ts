import { describe, expect, it, vi } from "vitest";
import { ApiError } from "./api";
import {
  enqueue,
  lastTurnFailed,
  nextQueued,
  sendWhenFree,
  takeQueued,
  type Queues,
} from "./queue";

const item = (id: number, text = `message ${id}`) => ({ id, text, images: [] });

describe("lastTurnFailed", () => {
  const events = (...types: string[]) =>
    types.map((type, i) => ({ seq: i + 1, type }));
  it("looks at the newest turn only", () => {
    expect(lastTurnFailed([])).toBe(false);
    // An agent can report an error and still end its turn normally.
    expect(
      lastTurnFailed(events("message.user", "error", "turn.completed")),
    ).toBe(true);
    expect(
      lastTurnFailed(
        events("message.user", "error", "message.user", "turn.completed"),
      ),
    ).toBe(false);
  });
});

describe("sendWhenFree", () => {
  const refused = () => new ApiError("A turn is already running", 409);
  const now = () => Promise.resolve();

  it("tries again while the last turn is still being cleaned up", async () => {
    const send = vi
      .fn()
      .mockRejectedValueOnce(refused())
      .mockRejectedValueOnce(refused())
      .mockResolvedValue(undefined);
    expect(await sendWhenFree(send, () => false, now)).toBe(true);
    expect(send).toHaveBeenCalledTimes(3);
  });

  it("gives up in the end, and at once for any other error", async () => {
    const busy = vi.fn().mockRejectedValue(refused());
    await expect(sendWhenFree(busy, () => false, now)).rejects.toThrow(
      "already running",
    );
    expect(busy.mock.calls.length).toBeGreaterThan(3);
    const broken = vi.fn().mockRejectedValue(new ApiError("No", 400));
    await expect(sendWhenFree(broken, () => false, now)).rejects.toThrow("No");
    expect(broken).toHaveBeenCalledTimes(1);
  });

  it("does not try again once the user stopped it", async () => {
    const send = vi.fn().mockRejectedValue(refused());
    expect(await sendWhenFree(send, () => true, now)).toBe(false);
    expect(send).toHaveBeenCalledTimes(1);
  });
});

describe("message queue", () => {
  it("keeps the order and keeps sessions apart", () => {
    let queues: Queues = {};
    queues = enqueue(queues, "a", item(1));
    queues = enqueue(queues, "b", item(2));
    queues = enqueue(queues, "a", item(3));
    expect(queues.a.map((m) => m.id)).toEqual([1, 3]);
    expect(queues.b.map((m) => m.id)).toEqual([2]);
  });

  it("removes one message and forgets an empty queue", () => {
    const queues = enqueue(enqueue({}, "a", item(1)), "a", item(2));
    expect(takeQueued(queues, "a", 1).a.map((m) => m.id)).toEqual([2]);
    expect(takeQueued(takeQueued(queues, "a", 1), "a", 2)).toEqual({});
    expect(takeQueued(queues, "missing", 1)).toEqual(queues);
  });

  it("sends the next message only after a turn that ended well", () => {
    const queue = [item(1), item(2)];
    const ready = { status: "idle", busy: false, connected: true, held: false };
    expect(nextQueued(queue, ready)?.id).toBe(1);
    expect(nextQueued([], ready)).toBeNull();
    expect(nextQueued(undefined, ready)).toBeNull();
    expect(nextQueued(queue, { ...ready, busy: true })).toBeNull();
    // An old view of the session may still call it idle.
    expect(nextQueued(queue, { ...ready, connected: false })).toBeNull();
    // Sending failed before: wait for the user instead of trying for ever.
    expect(nextQueued(queue, { ...ready, held: true })).toBeNull();
  });

  it.each(["cancelled", "error", "interrupted", "cleanup_failed", "merged"])(
    "waits for the user after a turn that ended as %s",
    (status) => {
      expect(
        nextQueued([item(1)], {
          status,
          busy: false,
          connected: true,
          held: false,
        }),
      ).toBeNull();
    },
  );
});
