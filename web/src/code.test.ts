import { describe, expect, it } from "vitest";
import { colored, coloredLength, languageOf, MOST_COLORED } from "./code";

const kinds = (text: string, info: string) =>
  colored(text, languageOf(info))
    ?.filter((piece) => piece.kind)
    .map((piece) => [piece.kind, piece.text]);

describe("the language of a block of code", () => {
  it("has the name that people use", () => {
    expect(languageOf("ts").name).toBe("TypeScript");
    expect(languageOf("PowerShell").name).toBe("PowerShell");
    expect(languageOf("ps1").name).toBe("PowerShell");
    expect(languageOf("sh").name).toBe("Shell");
    expect(languageOf("c++").name).toBe("C++");
  });
  it("is said as written when nobody knows it", () => {
    expect(languageOf("zig").name).toBe("zig");
    expect(languageOf("").name).toBe("");
  });
  it("is the first word, without what stands behind it", () => {
    expect(languageOf('ts title="a.ts"').name).toBe("TypeScript");
    expect(languageOf("ts:src/cart/total.ts").name).toBe("TypeScript");
    expect(languageOf("js{1,3}").name).toBe("JavaScript");
  });
  it("comes from an agent, so it can't hide, be long or break the page", () => {
    expect(languageOf("a\u202eb c").name).toBe("a\\u{202e}b");
    expect(languageOf("x".repeat(400)).name.length).toBeLessThanOrEqual(24);
    for (const name of ["constructor", "__proto__", "toString"]) {
      expect(languageOf(name).name).toBe(name);
      expect(colored("x", languageOf(name))).toBeNull();
    }
  });
});

describe("the colours of code", () => {
  it("are few: words, values, names and notes", () => {
    expect(
      kinds('const a = "b"; // c\nfunction total() { return 12 }', "ts"),
    ).toEqual([
      ["word", "const"],
      ["value", '"b"'],
      ["note", "// c"],
      ["word", "function"],
      ["name", "total"],
      ["word", "return"],
      ["value", "12"],
    ]);
  });
  it("never change the text", () => {
    const text =
      'class A<T> { x = `a ${b + "c"} d`; /* e */ }\n\tif (a < 1 && b) {}\r\n<b>&amp;</b>\n';
    for (const info of ["ts", "bash", "powershell", "html", "diff", "rust"])
      expect(
        (colored(text, languageOf(info)) ?? [{ text }])
          .map((piece) => piece.text)
          .join(""),
      ).toBe(text);
  });
  it("are not guessed, and not made up for a language nobody knows", () => {
    expect(colored("const a = 1", languageOf(""))).toBeNull();
    expect(colored("const a = 1", languageOf("zig"))).toBeNull();
    expect(colored("const a = 1", languageOf("text"))).toBeNull();
  });
  it("tell what a diff adds and removes", () => {
    expect(kinds("@@ -1 +1 @@\n-old\n+new", "diff")).toEqual([
      ["note", "@@ -1 +1 @@"],
      ["removed", "-old"],
      ["added", "+new"],
    ]);
  });
  it("know PowerShell, where a path may end in a backslash", () => {
    expect(
      kinds(
        '# stop it\n$p = "C:\\dist\\"\nif (Test-Path $p) { Remove-Item $p -Force }',
        "powershell",
      ),
    ).toEqual([
      ["note", "# stop it"],
      ["value", '"C:\\dist\\"'],
      ["word", "if"],
      ["name", "Test-Path"],
      ["name", "Remove-Item"],
    ]);
    expect(kinds("\"a `\" b\" <# c\nd #> 'e''f'", "ps1")).toEqual([
      ["value", '"a `" b"'],
      ["note", "<# c\nd #>"],
      ["value", "'e''f'"],
    ]);
  });
  it("stay away from what is too long to be read in one go", () => {
    expect(colored("a = 1\n".repeat(60000), languageOf("python"))).toBeNull();
  });
});

describe("how much of a code is coloured", () => {
  const line = "const a = 1;\n";
  it("is all of it, when it is short or complete", () => {
    expect(coloredLength("const a", true)).toBe(7);
    const long = line.repeat(3000) + "const";
    expect(coloredLength(long, false)).toBe(long.length);
  });
  it("is whole lines up to where colours end", () => {
    const at = coloredLength(line.repeat(20000), false);
    expect(at).toBeLessThanOrEqual(MOST_COLORED);
    expect(at).toBeGreaterThan(MOST_COLORED - 2 * line.length);
    expect(at % line.length).toBe(0);
  });
  it("grows in few steps while it is written, and never falls far behind", () => {
    const seen = new Set<number>(),
      whole = line.repeat(5000);
    for (let length = 8192; length < whole.length; length += 40) {
      const at = coloredLength(whole.slice(0, length), true);
      seen.add(at);
      expect(at % line.length).toBe(0);
      expect(length - at).toBeLessThan(length / 32 + 2 * line.length);
    }
    expect(seen.size).toBeLessThan(260);
  });
});
