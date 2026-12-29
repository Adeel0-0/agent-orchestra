import { describe, expect, it } from "vitest";
import { asWished, granted, wishFor } from "./wishes";

const session = { model: "opus", effort: null, permission: "edit" };

describe("choices for a session that is open", () => {
  it("keeps only what is different from the session", () => {
    const one = wishFor({}, "a", session, { model: "sonnet" });
    expect(one).toEqual({ a: { model: "sonnet" } });
    const two = wishFor(one, "a", session, { permission: "read-only" });
    expect(two).toEqual({ a: { model: "sonnet", permission: "read-only" } });
    // Back to what it has: nothing is left to do.
    expect(wishFor(one, "a", session, { model: "opus" })).toEqual({});
    expect(wishFor({}, "a", session, { effort: null })).toEqual({});
  });
  it("keeps a choice that was taken back while the server still answers", () => {
    const wishes = { a: { permission: "full" } };
    // The session still says "edit", and will say "full" in a moment.
    const back = wishFor(wishes, "a", session, { permission: "edit" }, true);
    expect(back).toEqual({ a: { permission: "edit" } });
    const full = { ...session, permission: "full" };
    expect(granted(back, "a", { permission: "full" }, full)).toEqual(back);
    // It was refused: the session has already what is wanted now.
    expect(granted(back, "a", { permission: "full" }, session)).toEqual({});
  });
  it("leaves other sessions alone", () => {
    const wishes = { b: { model: "x" } };
    expect(wishFor(wishes, "a", session, { effort: "high" })).toEqual({
      a: { effort: "high" },
      b: { model: "x" },
    });
    expect(granted(wishes, "a", { model: "x" }, session)).toBe(wishes);
  });
  it("forgets what was sent, and keeps what was chosen since", () => {
    const wishes = { a: { model: "sonnet", permission: "full" } };
    expect(
      granted(
        wishes,
        "a",
        { model: "sonnet", permission: "read-only" },
        { ...session, model: "sonnet", permission: "read-only" },
      ),
    ).toEqual({ a: { permission: "full" } });
    expect(
      granted(
        wishes,
        "a",
        { model: "sonnet", permission: "full" },
        { ...session, model: "sonnet", permission: "full" },
      ),
    ).toEqual({});
  });
  it("shows the session as it will be", () => {
    expect(asWished(session, { effort: "max" })).toEqual({
      ...session,
      effort: "max",
    });
    expect(asWished(session, undefined)).toEqual(session);
  });
});
