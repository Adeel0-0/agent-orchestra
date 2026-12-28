import { afterEach, describe, expect, it, vi } from "vitest";
import { keep, kept } from "./kept";

/** A browser's cookies, as far as this needs them. */
function cookies(jar: Record<string, string> = {}) {
  const written: string[] = [];
  vi.stubGlobal("document", {
    get cookie() {
      return Object.entries(jar)
        .map(([name, value]) => `${name}=${value}`)
        .join("; ");
    },
    set cookie(text: string) {
      written.push(text);
      const [pair] = text.split("; "),
        [name, value] = pair.split("=");
      if (text.includes("max-age=0")) delete jar[name];
      else jar[name] = value;
    },
  });
  return { jar, written };
}

describe("what the page remembers", () => {
  afterEach(() => vi.unstubAllGlobals());

  it("finds its own among the cookies of other programs on this computer", () => {
    cookies({ "x-orchestra-theme": "light", "orchestra-theme": "dark", a: "" });
    expect(kept("orchestra-theme")).toBe("dark");
    expect(kept("orchestra-look")).toBeNull();
    expect(kept("a")).toBe("");
  });
  it("keeps a choice for a year, on this computer only", () => {
    const { jar, written } = cookies();
    keep("orchestra-theme", "dark");
    expect(jar).toEqual({ "orchestra-theme": "dark" });
    expect(written[0]).toBe(
      "orchestra-theme=dark; path=/; samesite=strict; max-age=31536000",
    );
  });
  it("forgets it when there is no choice any more", () => {
    const { jar } = cookies({ "orchestra-theme": "dark" });
    keep("orchestra-theme", null);
    expect(jar).toEqual({});
  });
  it("does without where cookies are off", () => {
    vi.stubGlobal("document", {
      get cookie(): string {
        throw new Error("off");
      },
      set cookie(_: string) {
        throw new Error("off");
      },
    });
    expect(kept("orchestra-theme")).toBeNull();
    expect(() => keep("orchestra-theme", "dark")).not.toThrow();
  });
});
