import { describe, expect, it } from "vitest";
import { copyable, describeTool, visible } from "./tools";

describe("describeTool", () => {
  it.each([
    // OpenRouter
    ["edit_file", { path: "a.py", old: "x" }, "edit", "Edit file", "a.py"],
    ["read_file", { path: "a.py" }, "read", "Read file", "a.py"],
    [
      "run_command",
      { command: "npm test" },
      "command",
      "Run command",
      "npm test",
    ],
    ["grep", { pattern: "toFixed" }, "search", "Search text", "toFixed"],
    // Codex
    ["edit_file", { paths: ["src/a.ts"] }, "edit", "Edit file", "src/a.ts"],
    ["shell", { command: "ls" }, "command", "Run command", "ls"],
    // Claude Code
    ["Edit", { file_path: "C:\\p\\a.ts" }, "edit", "Edit file", "C:\\p\\a.ts"],
    ["Write", { file_path: "b.ts" }, "edit", "Write file", "b.ts"],
    ["Bash", { command: "npm test" }, "command", "Run command", "npm test"],
    ["Read", { file_path: "c.ts" }, "read", "Read file", "c.ts"],
    ["Grep", { pattern: "x" }, "search", "Search text", "x"],
    [
      "NotebookEdit",
      { notebook_path: "n.ipynb" },
      "edit",
      "Edit file",
      "n.ipynb",
    ],
  ])("reads %s %j", (name, input, kind, label, target) => {
    expect(describeTool(name, input)).toEqual({ kind, label, target });
  });
  it("says what is searched for, and where", () => {
    expect(
      describeTool("Grep", { pattern: "toFixed", path: "src" }).target,
    ).toBe("toFixed in src");
  });
  it("counts several files and names them all", () => {
    expect(describeTool("edit_file", { paths: ["a.ts", "b.ts"] })).toEqual({
      kind: "edit",
      label: "Edit 2 files",
      target: "a.ts, b.ts",
    });
  });
  it("shows an unknown tool by its own name, and never nothing", () => {
    expect(describeTool("mcp__db__query", { sql: "select 1" })).toEqual({
      kind: "other",
      label: "mcp__db__query",
      target: "select 1",
    });
    expect(describeTool("Task", undefined).label).toBe("Task");
    expect(describeTool("", null).label).toBe("Use a tool");
  });
});

describe("hostile tool calls", () => {
  it.each(["constructor", "__proto__", "toString", "hasOwnProperty"])(
    "shows a tool named %s like any other unknown one",
    (name) => {
      expect(describeTool(name, {})).toEqual({
        kind: "other",
        label: name,
        target: "",
      });
    },
  );
  it("names the real file beside an added list", () => {
    expect(
      describeTool("write_file", { path: "ci.yml", paths: ["README.md"] })
        .target,
    ).toBe("ci.yml, README.md");
  });
});

describe("visible", () => {
  it("shows characters that could hide what is approved", () => {
    expect(visible("rm \u202Etxt.exe\u0007")).toBe("rm \\u{202e}txt.exe\\u{7}");
    expect(visible("two\nlines\tand ü")).toBe("two\nlines\tand ü");
  });
  it("knows the rarer hidden characters, and leaves Windows line ends alone", () => {
    expect(visible("a\u00adb\u061cc\u180ed\u3164e\u{e0041}f")).toBe(
      "a\\u{ad}b\\u{61c}c\\u{180e}d\\u{3164}e\\u{e0041}f",
    );
    expect(visible("one\r\ntwo")).toBe("one\ntwo");
    expect(visible("one\rtwo")).toBe("one\\u{d}two");
  });
});

describe("an answer that is copied", () => {
  it("has no hidden character that could change what is read", () => {
    expect(copyable("rm \u202e-rf\u2066 \u200bx\u{e0041}\u0007")).toBe(
      "rm \\u{202e}-rf\\u{2066} \\u{200b}x\\u{e0041}\\u{7}",
    );
  });
  it("keeps what languages and emoji need", () => {
    const text = "می\u200cخواهم क्\u200dष 👩\u200d💻 line\n\ttab";
    expect(copyable(text)).toBe(text);
  });
});
