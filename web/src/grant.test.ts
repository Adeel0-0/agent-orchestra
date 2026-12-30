import { describe, expect, it } from "vitest";
import { grant, type Ways } from "./grant";
import type { Session } from "./types";
import { granted, wishFor, type Wish, type Wishes } from "./wishes";

const start = { id: "a", model: "opus", effort: null, permission: "edit" };

/** A session on a server that answers when it is told to. */
function world() {
  let session = start as unknown as Session,
    wishes: Wishes = {};
  const sent: Wish[] = [],
    refused: string[] = [],
    answers: ((fail?: string) => void)[] = [],
    under = new Map<string, Promise<void>>();
  const ways: Ways = {
    wish: (sid) => wishes[sid],
    send: (_, wish) => {
      sent.push(wish);
      return new Promise((resolve, reject) =>
        answers.push((fail) =>
          fail
            ? reject(new Error(fail))
            : resolve({ ...session, ...wish } as Session),
        ),
      );
    },
    settled: (sid, wish, next) => {
      if (next) session = next;
      else refused.push(sid);
      wishes = granted(wishes, sid, wish, session);
    },
  };
  return {
    sent,
    refused,
    now: () => session.permission,
    left: () => wishes,
    choose: (part: Wish) => {
      wishes = wishFor(wishes, "a", session, part, under.has("a"));
    },
    grant: () => grant(under, ways, "a"),
    async answer(fail?: string) {
      answers.shift()!(fail);
      await new Promise((done) => setTimeout(done));
    },
  };
}

describe("telling the server what was chosen", () => {
  it("does nothing without a choice", async () => {
    const w = world();
    await w.grant();
    expect(w.sent).toEqual([]);
  });
  it("sends a choice that was taken back while the first one was on its way", async () => {
    const w = world();
    w.choose({ permission: "full" });
    void w.grant();
    w.choose({ permission: "edit" });
    let ready = false;
    const message = w.grant().then(() => (ready = true));
    await w.answer();
    expect(ready).toBe(false);
    await w.answer();
    await message;
    expect(w.sent).toEqual([{ permission: "full" }, { permission: "edit" }]);
    expect(w.now()).toBe("edit");
    expect(w.left()).toEqual({});
  });
  it("isn't done before the newest choice is there", async () => {
    const w = world();
    w.choose({ permission: "full" });
    let ready = false;
    const message = w.grant().then(() => (ready = true));
    w.choose({ permission: "read-only" });
    await w.answer();
    expect(ready).toBe(false);
    await w.answer();
    await message;
    expect(w.now()).toBe("read-only");
  });
  it("sends one request at a time", async () => {
    const w = world();
    w.choose({ effort: "high" });
    const all = [w.grant(), w.grant(), w.grant()];
    expect(w.sent).toHaveLength(1);
    await w.answer();
    await Promise.all(all);
    expect(w.sent).toHaveLength(1);
  });
  it("fails for everyone who waits when it is refused, and forgets the choice", async () => {
    const w = world();
    w.choose({ permission: "read-only" });
    const both = [w.grant(), w.grant()].map((one) =>
      one.then(
        () => "went on",
        (e: Error) => e.message,
      ),
    );
    await w.answer("Not now");
    expect(await Promise.all(both)).toEqual(["Not now", "Not now"]);
    expect(w.refused).toEqual(["a"]);
    expect(w.left()).toEqual({});
    // The next choice starts anew.
    w.choose({ permission: "full" });
    const again = w.grant();
    await w.answer();
    await again;
    expect(w.now()).toBe("full");
  });
});
