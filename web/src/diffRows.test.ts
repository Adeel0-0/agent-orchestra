import { describe, expect, it } from "vitest";
import { diffRows, pieces, wordChange } from "./diffRows";
import { splitDiff } from "./timeline";

const rows = (diff: string) => diffRows(splitDiff(diff)[0].lines);
const HEAD =
  "diff --git a/a.py b/a.py\nindex 1..2 100644\n--- a/a.py\n+++ b/a.py\n";

describe("the lines of a diff", () => {
  it("numbers them from the hunk header: new lines by the new file, removed by the old", () => {
    expect(
      rows(
        `${HEAD}@@ -10,3 +12,4 @@ def f():\n same\n-old\n+new\n+more\n end\n`,
      ),
    ).toEqual([
      { kind: "hole", count: 11 },
      { kind: "same", line: 12, text: "same" },
      { kind: "removed", line: 11, text: "old" },
      { kind: "added", line: 13, text: "new" },
      { kind: "added", line: 14, text: "more" },
      { kind: "same", line: 15, text: "end" },
    ]);
  });
  it("folds only the lines the diff leaves out", () => {
    const holes = (diff: string) =>
      rows(diff).flatMap((row) => (row.kind === "hole" ? [row.count] : []));
    expect(holes(`${HEAD}@@ -1,2 +1,2 @@\n-a\n+b\n c\n`)).toEqual([]);
    expect(
      holes(
        `${HEAD}@@ -1,2 +1,2 @@\n-a\n+b\n c\n@@ -13,1 +13,2 @@\n x\n+y\n@@ -14 +15 @@\n-p\n+q\n`,
      ),
    ).toEqual([10]);
  });
  it("numbers new and deleted files", () => {
    expect(
      rows(
        "diff --git a/n b/n\nnew file mode 100644\n--- /dev/null\n+++ b/n\n@@ -0,0 +1,2 @@\n+one\n+two\n",
      ),
    ).toEqual([
      { kind: "note", text: "New file" },
      { kind: "added", line: 1, text: "one" },
      { kind: "added", line: 2, text: "two" },
    ]);
    expect(
      rows(
        "diff --git a/n b/n\ndeleted file mode 100644\n--- a/n\n+++ /dev/null\n@@ -1 +0,0 @@\n-one\n",
      ),
    ).toEqual([
      { kind: "note", text: "Deleted" },
      { kind: "removed", line: 1, text: "one" },
    ]);
  });
  it("tells a link and a program from an ordinary new file", () => {
    const first = (mode: string) =>
      rows(
        `diff --git a/n b/n\nnew file mode ${mode}\n--- /dev/null\n+++ b/n\n@@ -0,0 +1 @@\n+x\n`,
      )[0];
    expect(first("120000")).toEqual({
      kind: "note",
      text: "New symbolic link",
    });
    expect(first("100755")).toEqual({
      kind: "note",
      text: "New file, can be run as a program",
    });
  });
  it("shows both sides of a file that changes its type", () => {
    expect(
      rows(
        "diff --git a/n b/n\ndeleted file mode 100644\n--- a/n\n+++ /dev/null\n@@ -1,2 +0,0 @@\n-a\n-b\n" +
          "diff --git a/n b/n\nnew file mode 120000\n--- /dev/null\n+++ b/n\n@@ -0,0 +1 @@\n+target\n",
      ),
    ).toEqual([
      { kind: "note", text: "Deleted" },
      { kind: "removed", line: 1, text: "a" },
      { kind: "removed", line: 2, text: "b" },
      { kind: "note", text: "New symbolic link" },
      { kind: "added", line: 1, text: "target" },
    ]);
  });
  it("takes lines that look like headers for what they are", () => {
    expect(
      rows(`${HEAD}@@ -1,2 +1,2 @@\n--- a comment\n+++ b\n same\n`),
    ).toEqual([
      { kind: "removed", line: 1, text: "-- a comment" },
      { kind: "added", line: 1, text: "++ b" },
      { kind: "same", line: 2, text: "same" },
    ]);
  });
  it("keeps what Git says beside the lines", () => {
    expect(
      rows(`${HEAD}@@ -1 +1 @@\n-a\n+b\n\\ No newline at end of file\n`).at(-1),
    ).toEqual({
      kind: "note",
      text: "No newline at end of file",
    });
    expect(
      rows(
        "diff --git a/x.png b/x.png\nindex 1..2\nBinary files a/x.png and b/x.png differ\n",
      ),
    ).toEqual([
      { kind: "note", text: "Binary files a/x.png and b/x.png differ" },
    ]);
    expect(
      rows(
        "diff --git a/a b/b\nsimilarity index 100%\nrename from a\nrename to b\n",
      ),
    ).toEqual([
      { kind: "note", text: "rename from a" },
      { kind: "note", text: "rename to b" },
    ]);
  });
  it("shows a hunk it can't read as it is, without a number", () => {
    expect(rows(`${HEAD}@@ strange @@\n+x\n`)).toEqual([
      { kind: "note", text: "@@ strange @@" },
      { kind: "note", text: "+x" },
    ]);
  });
});

describe("what changed inside a line", () => {
  it("finds the word, whole", () => {
    const [a, b] = [
      "  Math.floor(amount * 100);",
      "  Math.round(amount * 100);",
    ];
    const change = wordChange(a, b)!;
    expect(a.slice(...change[0])).toBe("floor");
    expect(b.slice(...change[1])).toBe("round");
  });
  it("marks nothing in lines that have little in common", () => {
    expect(wordChange("let total = 0;", "// Add up whole cents")).toBeNull();
    expect(wordChange("  a();", "    a();")).toBeNull();
  });
  it("marks the pair in the rows", () => {
    const [removed, added] = rows(
      `${HEAD}@@ -1 +1 @@\n-print("hello")\n+print("goodbye")\n`,
    );
    expect(removed).toMatchObject({ mark: [7, 12] });
    expect(added).toMatchObject({ mark: [7, 14] });
  });
});

describe("the pieces of a line", () => {
  const shown = (text: string, path: string, mark?: [number, number]) =>
    pieces(text, path, mark)
      .map((p) => `${p.kind ?? ""}${p.marked ? "!" : ""}[${p.text}]`)
      .join("");
  it("finds keywords and comments of the languages it knows", () => {
    expect(shown("export const a = 1; // const", "a.ts")).toBe(
      "word[export][ ]word[const][ a = 1; ]note[// const]",
    );
    expect(shown("def f(): # def", "a.py")).toBe(
      "word[def][ f(): ]note[# def]",
    );
    expect(shown("func f() {", "a.go")).toBe("word[func][ f() {]");
    expect(shown("pub fn f() {", "a.rs")).toBe("word[pub][ ]word[fn][ f() {]");
  });
  it("leaves strings, properties and other files alone", () => {
    expect(shown('x = "return for";', "a.ts")).toBe('[x = "return for";]');
    expect(shown("this.import.from", "a.ts")).toBe("[this.import.from]");
    expect(shown("return for the import", "notes.md")).toBe(
      "[return for the import]",
    );
  });
  it("splits at the changed part without losing a character", () => {
    const text = "  const a = b; // c";
    expect(shown(text, "a.ts", [4, 9])).toBe(
      "[  ]word[co]word![nst]![ a]" + "[ = b; ]note[// c]",
    );
    expect(
      pieces(text, "a.ts", [4, 9])
        .map((p) => p.text)
        .join(""),
    ).toBe(text);
  });
});
