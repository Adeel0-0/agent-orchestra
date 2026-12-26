import { describe, expect, it } from "vitest";
import { atEdge, filterModels, recall, shortcut } from "./composer";

const models = [
  { id: "acme/small", name: "Small model" },
  { id: "acme/large", name: "Large model" },
  { id: "other/large" },
];

describe("filterModels", () => {
  it("finds every word in the name or the id, in any case", () => {
    expect(filterModels(models, "LARGE").map((m) => m.id)).toEqual([
      "acme/large",
      "other/large",
    ]);
    expect(filterModels(models, "large acme").map((m) => m.id)).toEqual([
      "acme/large",
    ]);
    expect(filterModels(models, "  ")).toHaveLength(3);
    expect(filterModels(models, "nothing")).toEqual([]);
  });

  it("shows a long catalog only in part", () => {
    const many = Array.from({ length: 400 }, (_, i) => ({ id: `m${i}` }));
    expect(filterModels(many, "").length).toBeLessThanOrEqual(100);
  });
});

describe("recall", () => {
  const sent = ["first", "second"];
  it("steps back from the newest prompt and stops at the oldest", () => {
    expect(recall(sent, null, -1)).toEqual({ index: 1, text: "second" });
    expect(recall(sent, 1, -1)).toEqual({ index: 0, text: "first" });
    expect(recall(sent, 0, -1)).toEqual({ index: 0, text: "first" });
  });
  it("steps forward again to an empty box", () => {
    expect(recall(sent, 0, 1)).toEqual({ index: 1, text: "second" });
    expect(recall(sent, 1, 1)).toEqual({ index: null, text: "" });
  });
  it("does nothing without prompts, or forward from a new message", () => {
    expect(recall([], null, -1)).toBeNull();
    expect(recall(sent, null, 1)).toBeNull();
  });
});

describe("atEdge", () => {
  it("lets the arrows move inside a message of several lines", () => {
    const text = "one\ntwo";
    expect(atEdge(text, 7, -1)).toBe(false);
    expect(atEdge(text, 2, -1)).toBe(true);
    expect(atEdge(text, 2, 1)).toBe(false);
    expect(atEdge(text, 7, 1)).toBe(true);
    expect(atEdge("", 0, -1)).toBe(true);
  });
});

describe("shortcut", () => {
  it("names keys the way the system does", () => {
    expect(shortcut("O", false)).toBe("Ctrl+O");
    expect(shortcut("O", true)).toBe("⌘O");
    expect(shortcut("Shift+P", false)).toBe("Ctrl+Shift+P");
    expect(shortcut("Shift+P", true)).toBe("⌘⇧P");
  });
});
