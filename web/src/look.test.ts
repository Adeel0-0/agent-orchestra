import { afterEach, describe, expect, it, vi } from "vitest";
import { chooseLook, showLook, storedLook } from "./look";

/** The browser's storage and page, as far as the look needs them. */
function browser(kept: Record<string, string> = {}) {
  const data: Record<string, string | undefined> = {};
  vi.stubGlobal("localStorage", {
    getItem: (key: string) => kept[key] ?? null,
    setItem: (key: string, value: string) => {
      kept[key] = value;
    },
    removeItem: (key: string) => {
      delete kept[key];
    },
  });
  vi.stubGlobal("document", { documentElement: { dataset: data } });
  return { kept, data };
}

describe("the look of the page", () => {
  afterEach(() => vi.unstubAllGlobals());

  it("is the old one until someone asks for the new one", () => {
    browser();
    expect(storedLook()).toBe("old");
    browser({ "orchestra-look": "something else" });
    expect(storedLook()).toBe("old");
    browser({ "orchestra-look": "new" });
    expect(storedLook()).toBe("new");
  });
  it("is kept only while it is the new one", () => {
    const { kept, data } = browser();
    chooseLook("new");
    expect(kept).toEqual({ "orchestra-look": "new" });
    expect(data).toEqual({ look: "new" });
    chooseLook("old");
    expect(kept).toEqual({});
    expect(data).toEqual({});
  });
  it("marks the page at once, and leaves no mark for the old look", () => {
    const { kept, data } = browser();
    showLook("new");
    expect(data).toEqual({ look: "new" });
    showLook("old");
    expect(data).toEqual({});
    // Only a choice is kept.
    expect(kept).toEqual({});
  });
  it("works for this window where nothing can be stored", () => {
    const { data } = browser();
    const refuse = () => {
      throw new Error("storage is off");
    };
    vi.stubGlobal("localStorage", {
      getItem: refuse,
      setItem: refuse,
      removeItem: refuse,
    });
    expect(storedLook()).toBe("old");
    chooseLook("new");
    expect(data).toEqual({ look: "new" });
  });
});
