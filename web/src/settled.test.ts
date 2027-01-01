import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { MAX_WAIT, QUIET, refresher } from "./settled";

beforeEach(() => vi.useFakeTimers());
afterEach(() => vi.useRealTimers());

/** A refresh that ends when the test says so. */
function slow() {
  const ends: (() => void)[] = [];
  const run = vi.fn(() => new Promise<void>((end) => ends.push(end)));
  return {
    run,
    async end() {
      ends.shift()!();
      await vi.advanceTimersByTimeAsync(0);
    },
  };
}

test("a burst of old events asks once, after the last of them", async () => {
  const run = vi.fn(async () => undefined);
  const refresh = refresher(run);
  for (let i = 0; i < 500; i++) refresh.seen(i % 2 === 0);
  expect(run).not.toHaveBeenCalled();
  await vi.advanceTimersByTimeAsync(QUIET);
  expect(run).toHaveBeenCalledTimes(1);
  await vi.advanceTimersByTimeAsync(MAX_WAIT * 5);
  expect(run).toHaveBeenCalledTimes(1);
});

test("events that change nothing ask for nothing", async () => {
  const run = vi.fn(async () => undefined);
  const refresh = refresher(run);
  refresh.seen(false);
  await vi.advanceTimersByTimeAsync(MAX_WAIT * 5);
  expect(run).not.toHaveBeenCalled();
});

test("a later event asks again", async () => {
  const run = vi.fn(async () => undefined);
  const refresh = refresher(run);
  refresh.seen(true);
  await vi.advanceTimersByTimeAsync(QUIET);
  refresh.seen(true);
  await vi.advanceTimersByTimeAsync(QUIET);
  expect(run).toHaveBeenCalledTimes(2);
});

test("a change is not put off for as long as the agent writes", async () => {
  const run = vi.fn(async () => undefined);
  const refresh = refresher(run);
  refresh.seen(true);
  for (let waited = 0; waited < MAX_WAIT; waited += QUIET / 2) {
    await vi.advanceTimersByTimeAsync(QUIET / 2);
    refresh.seen(false);
  }
  expect(run).toHaveBeenCalledTimes(1);
});

test("one request runs and at most one waits", async () => {
  const { run, end } = slow();
  const refresh = refresher(run);
  refresh.seen(true);
  await vi.advanceTimersByTimeAsync(QUIET);
  for (let i = 0; i < 20; i++) {
    refresh.seen(true);
    await vi.advanceTimersByTimeAsync(MAX_WAIT);
  }
  expect(run).toHaveBeenCalledTimes(1);
  await end();
  await vi.advanceTimersByTimeAsync(QUIET);
  expect(run).toHaveBeenCalledTimes(2);
  await end();
  await vi.advanceTimersByTimeAsync(MAX_WAIT * 5);
  expect(run).toHaveBeenCalledTimes(2);
});

test("a refresh that fails doesn't stop the next one", async () => {
  const run = vi.fn(async () => {
    throw new Error("no");
  });
  const refresh = refresher(run);
  refresh.seen(true);
  await vi.advanceTimersByTimeAsync(QUIET);
  refresh.seen(true);
  await vi.advanceTimersByTimeAsync(QUIET);
  expect(run).toHaveBeenCalledTimes(2);
});

test("after it is stopped nothing is asked", async () => {
  const { run, end } = slow();
  const refresh = refresher(run);
  refresh.seen(true);
  await vi.advanceTimersByTimeAsync(QUIET);
  refresh.seen(true);
  refresh.stop();
  await end();
  await vi.advanceTimersByTimeAsync(MAX_WAIT * 5);
  expect(run).toHaveBeenCalledTimes(1);
});
