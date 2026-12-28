import { describe, expect, it } from "vitest";
import { age, rowWords, sessionWords } from "./sessionWords";

describe("what a session is doing, in words", () => {
  it("names who works, waits or failed", () => {
    expect(sessionWords("running", "Codex", true)).toEqual({
      sign: "pen",
      text: "Codex is working",
    });
    expect(sessionWords("waiting_permission", "Codex", true)).toEqual({
      text: "Codex needs approval",
    });
    expect(sessionWords("error", "Codex", true)).toEqual({
      sign: "fault",
      text: "Codex failed",
    });
    expect(sessionWords("cancelled", "Codex", true)).toEqual({
      text: "Codex was stopped",
    });
  });
  it("calls a session finished only when it has done something", () => {
    expect(sessionWords("idle", "Codex", true)).toEqual({
      sign: "end",
      text: "Codex finished",
    });
    expect(sessionWords("idle", "Codex", false)).toEqual({ text: "Ready" });
  });
  it("shows a status it doesn't know as it is", () => {
    expect(sessionWords("odd", "Codex", true)).toEqual({ text: "odd" });
  });
  it("gives a second line only to what is going on or new", () => {
    expect(rowWords("running", "Codex", null)).toMatchObject({
      live: true,
      text: "Codex working",
    });
    expect(rowWords("waiting_permission", "Codex", null)).toMatchObject({
      live: true,
      strong: true,
    });
    expect(rowWords("idle", "Codex", "finished")).toMatchObject({
      live: true,
      text: "Codex is done",
    });
    expect(rowWords("idle", "Codex", null)).toBeNull();
    expect(rowWords("merged", "Codex", null)).toMatchObject({
      live: false,
      text: "Merged",
    });
    expect(rowWords("error", "Codex", null)).toMatchObject({
      live: false,
      text: "Failed",
    });
    expect(rowWords("error", "Codex", "failed")).toMatchObject({
      live: true,
      text: "Codex failed",
    });
  });
  it("tells ages in one short word", () => {
    expect(
      [5, 70, 3500, 3 * 3600 + 5, 47 * 3600, 90 * 3600].map((s) =>
        age(1000, 1000 + s),
      ),
    ).toEqual(["now", "1 min", "58 min", "3 h", "47 h", "3 d"]);
    // Another clock may be a little ahead.
    expect(age(1010, 1000)).toBe("now");
  });
});
