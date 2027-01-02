import { describe, expect, it } from "vitest";
import { fullTime, shortTime } from "./messageTime";

const at = (...parts: [number, number, number, number, number]) =>
  new Date(...parts).getTime() / 1000;
const now = at(2026, 11, 28, 9, 5);

describe("when a message was said", () => {
  it("is a time today, and gets its day when that isn't clear", () => {
    expect(shortTime(at(2026, 11, 28, 8, 7), now, "en-GB")).toBe("08:07");
    expect(shortTime(at(2026, 11, 27, 23, 59), now, "en-GB")).toBe(
      "Yesterday 23:59",
    );
    expect(shortTime(at(2026, 11, 24, 14, 32), now, "en-GB")).toBe(
      "24 Dec 14:32",
    );
    expect(shortTime(at(2025, 11, 24, 14, 32), now, "en-GB")).toBe(
      "24 Dec 2025 14:32",
    );
  });
  it("is written as the user's own English does it", () => {
    expect(shortTime(at(2026, 11, 28, 14, 7), now, "en-US")).toMatch(
      /^0?2:07\sPM$/,
    );
  });
  it("knows yesterday across the end of a year", () => {
    expect(
      shortTime(at(2026, 11, 31, 22, 0), at(2027, 0, 1, 1, 0), "en-GB"),
    ).toBe("Yesterday 22:00");
  });
  it("is said in full to a screen reader", () => {
    const full = fullTime(at(2026, 11, 28, 14, 32), "en-GB");
    expect(full).toContain("Monday");
    expect(full).toContain("28 December 2026");
    expect(full).toContain("14:32");
  });
});
