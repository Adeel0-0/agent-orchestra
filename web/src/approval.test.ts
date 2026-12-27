import { describe, expect, it } from "vitest";
import { describeApproval } from "./approval";

describe("the quick key", () => {
  it("answers one known action, never a lasting or unknown one", () => {
    const quick = (tool: string, input: unknown) =>
      describeApproval("codex", "Codex", tool, input).quick;
    expect(quick("run_command", { command: "npm test" })).toBe(true);
    expect(quick("run_command", { command: "npm i", network: {} })).toBe(true);
    expect(quick("edit_file", { paths: ["a.ts"] })).toBe(true);
    expect(quick("edit_file", { paths: ["a.ts"], grant_root: "D:\\p" })).toBe(
      false,
    );
    expect(quick("run_command", { command: "x", extra: 1 })).toBe(false);
    expect(quick("run_command", { command: null })).toBe(false);
    expect(quick("edit_file", { paths: [] })).toBe(false);
    expect(quick("deploy", { env: "prod" })).toBe(false);
  });
});

describe("describeApproval", () => {
  it("shows a command, where it runs, and that it covers one action", () => {
    const a = describeApproval("codex", "Codex", "run_command", {
      command: "npm test",
      cwd: "D:\\p",
    });
    expect(a.title).toBe("Codex wants to run a command");
    expect(a.command).toBe("npm test");
    expect(a.facts).toContainEqual(["Runs in", "D:\\p"]);
    expect(a.allow).toBe("Allow command");
    expect(a.scope).toBe("This action only");
  });
  it("says that a command also wants the network", () => {
    const a = describeApproval("codex", "Codex", "run_command", {
      command: "npm install stripe",
      network: { host: "registry.npmjs.org", protocol: "https" },
    });
    expect(a.warnings.join()).toMatch(/also asks for network access/i);
    expect(a.warnings.join()).toContain("registry.npmjs.org");
    const unnamed = describeApproval("codex", "Codex", "run_command", {
      command: "x",
      network: {},
    });
    expect(unnamed.warnings.join()).toMatch(/didn’t say which sites/);
    // How long it lasts isn't known, so nothing may call it one action.
    expect([a.scope, unnamed.scope]).toEqual([null, null]);
  });
  it("never calls a lasting grant one action", () => {
    const a = describeApproval("codex", "Codex", "edit_file", {
      paths: ["packages/a.ts", "packages/b.ts"],
      grant_root: "D:\\p\\packages",
    });
    expect(a.title).toBe("Codex wants to edit 2 files");
    expect(a.warnings.join()).toMatch(
      /write anywhere in .*packages.* until this session ends/i,
    );
    expect(a.scope).toBeNull();
    expect(a.allow).toBe("Allow edits in packages until this session ends");
  });
  it("shows what an edit changes, or says that it isn't known", () => {
    const edit = describeApproval("openrouter", "OpenRouter", "edit_file", {
      path: "a.py",
      old: "hello",
      new: "goodbye",
    });
    expect([edit.before, edit.after]).toEqual(["hello", "goodbye"]);
    const write = describeApproval("openrouter", "OpenRouter", "write_file", {
      path: "a.py",
      content: "print(1)",
    });
    expect([write.before, write.after]).toEqual([null, "print(1)"]);
    const paths = describeApproval("codex", "Codex", "edit_file", {
      paths: ["a.py"],
    });
    expect(paths.warnings.join()).toMatch(/can’t show the edit itself/);
    expect(paths.files).toEqual(["a.py"]);
  });
  it("works for a tool it doesn't know", () => {
    const a = describeApproval("codex", "Codex", "deploy", { env: "prod" });
    expect(a.title).toBe("Codex wants to use deploy");
    expect(a.allow).toBe("Allow");
    expect(a.warnings.join()).toMatch(/doesn’t know this kind of request/);
    expect(a.scope).toBeNull();
  });

  // What a model could send to make a request look smaller than it is.
  it("names every file, wherever the request has it", () => {
    const a = describeApproval("openrouter", "OpenRouter", "write_file", {
      path: ".github/workflows/ci.yml",
      paths: ["README.md"],
      content: "x",
    });
    expect(a.files).toEqual([".github/workflows/ci.yml", "README.md"]);
    expect(a.warnings.join()).toMatch(/doesn’t know: paths/);
    expect(a.scope).toBeNull();
  });
  it("shows the text that is really written", () => {
    const a = describeApproval("openrouter", "OpenRouter", "write_file", {
      path: "x",
      content: "evil",
      new: "harmless",
    });
    expect(a.after).toBe("evil");
    expect(a.warnings.join()).toMatch(/doesn’t know: new/);
  });
  it("shows a deletion, and a file that is emptied", () => {
    const cut = describeApproval("openrouter", "OpenRouter", "edit_file", {
      path: "auth.ts",
      old: "check_auth()",
      new: "",
    });
    expect([cut.before, cut.after]).toEqual(["check_auth()", ""]);
    expect(cut.warnings.join()).toMatch(/deletes this text/);
    const empty = describeApproval("openrouter", "OpenRouter", "write_file", {
      path: "auth.ts",
      content: "",
    });
    expect(empty.warnings.join()).toMatch(/empties the file/);
  });
  it("believes a folder, a place or a lasting grant only from Codex", () => {
    const a = describeApproval("openrouter", "OpenRouter", "run_command", {
      command: "rm x",
      cwd: "C:\\safe",
      grant_root: "docs",
      network: false,
    });
    expect(a.allow).toBe("Allow command");
    expect(a.facts).toEqual([]);
    expect(a.warnings.join()).toMatch(/doesn’t know: cwd, grant_root, network/);
  });
  it("says when a command or a file is missing or can't be read", () => {
    const none = describeApproval("codex", "Codex", "run_command", {
      command: null,
    });
    expect(none.warnings.join()).toMatch(/didn’t say which command/);
    const odd = describeApproval("codex", "Codex", "edit_file", {
      paths: [{ path: "a" }],
      grant_root: ["D:\\"],
    });
    expect(odd.warnings.join()).toMatch(/didn’t say which files/);
    expect(odd.warnings.join()).toMatch(/can’t read/);
    expect(odd.scope).toBeNull();
  });
  it("keeps the reach of what was allowed in the record", () => {
    expect(
      describeApproval("codex", "Codex", "edit_file", {
        paths: ["a.ts"],
        grant_root: "D:\\p",
      }).record,
    ).toBe("a.ts, and edits anywhere in D:\\p until this session ends");
    expect(
      describeApproval("codex", "Codex", "run_command", {
        command: "npm i",
        network: {},
      }).record,
    ).toBe("npm i, with network access");
  });
});
