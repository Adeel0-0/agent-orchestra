import { afterEach, describe, expect, it, vi } from "vitest";
import { chooseLook, showLook, storedLook } from "./look";

/** The browser's page and its cookie, as far as the look needs them. */
function browser(cookie = "") {
  const data: Record<string, string | undefined> = {},
    page = { documentElement: { dataset: data }, cookie };
  vi.stubGlobal("document", page);
  return { page, data };
}

describe("the look of the page", () => {
  afterEach(() => vi.unstubAllGlobals());

  it("is the new one until someone asks for the old one", () => {
    browser();
    expect(storedLook()).toBe("new");
    browser("orchestra-look=something else");
    expect(storedLook()).toBe("new");
    browser("orchestra-look=old");
    expect(storedLook()).toBe("old");
  });
  it("is kept only while it is the old one", () => {
    const { page, data } = browser();
    chooseLook("old");
    expect(page.cookie).toMatch(/^orchestra-look=old; .*max-age=[1-9]/);
    expect(data).toEqual({});
    chooseLook("new");
    expect(page.cookie).toMatch(/^orchestra-look=; .*max-age=0$/);
    expect(data).toEqual({ look: "new" });
  });
  it("marks the page at once, and leaves no mark for the old look", () => {
    const { page, data } = browser();
    showLook("new");
    expect(data).toEqual({ look: "new" });
    showLook("old");
    expect(data).toEqual({});
    // Only a choice is kept.
    expect(page.cookie).toBe("");
  });
});
