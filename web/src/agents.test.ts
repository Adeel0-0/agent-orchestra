import { describe, expect, it } from "vitest";
import { agentRow, agentRows, fixOf, notReady } from "./agents";
import type { Health } from "./types";

const health = (o: Partial<Health>): Health => ({
  id: "codex",
  name: "Codex",
  ready: true,
  path: "C:\\codex.exe",
  logged_in: true,
  fix: null,
  models: [],
  models_error: null,
  ...o,
});

describe("what the page says about an agent", () => {
  it("is ready, with the version its program named", () => {
    expect(agentRow(health({ version: "codex-cli 0.166.0" }))).toEqual({
      id: "codex",
      name: "Codex",
      ready: true,
      word: "Ready",
      about: "0.166.0",
      fix: null,
    });
    // No number, no version: not a line of anything a program printed.
    expect(agentRow(health({ version: "fixture" })).about).toBe("");
    expect(agentRow(health({})).about).toBe("");
  });
  it("doesn't call an agent ready whose sign-in nobody can check", () => {
    const row = agentRow(
      health({ id: "antigravity", logged_in: null, version: "1.5.14" }),
    );
    expect(row.word).toBe("Installed");
    expect(row.about).toBe("1.5.14. Its sign-in can’t be checked from here.");
    expect(row.ready).toBe(true);
  });
  it("says of OpenRouter only that there is a key", () => {
    const row = agentRow(
      health({
        id: "openrouter",
        version: "Public HTTPS API (key presence only; v1.2 not checked)",
      }),
    );
    expect(row.word).toBe("Ready");
    expect(row.about).toBe("A key is saved. Its credit isn’t checked.");
  });
  it("tells a missing sign-in, key and program apart", () => {
    const out = { ready: false, logged_in: false };
    expect(
      agentRow(health({ ...out, id: "claude", fix: "claude  (then /login)" })),
    ).toMatchObject({
      word: "Sign in needed",
      fix: { command: "claude", note: "then /login" },
    });
    expect(
      agentRow(
        health({ ...out, id: "openrouter", fix: "orchestra openrouter-key" }),
      ),
    ).toMatchObject({
      word: "Needs a key",
      fix: { command: "orchestra openrouter-key", note: "" },
    });
    expect(
      agentRow(
        health({
          ready: false,
          path: null,
          logged_in: null,
          fix: "npm install -g @openai/codex",
        }),
      ),
    ).toMatchObject({
      word: "Not installed",
      fix: { command: "npm install -g @openai/codex", note: "" },
    });
  });
  it("offers no command to copy when the server only explains", () => {
    // The key store can't be read: there is no path, and the text is the error.
    const row = agentRow(
      health({
        id: "openrouter",
        ready: false,
        path: null,
        logged_in: false,
        fix: "The credential store is locked",
      }),
    );
    expect(row.word).toBe("Not ready");
    expect(row.fix).toEqual({
      command: null,
      note: "The credential store is locked",
    });
  });
  it("keeps a command whole, with its own brackets", () => {
    expect(
      fixOf(
        "irm https://antigravity.google/cli/install.ps1 | iex   (PowerShell)",
      ),
    ).toEqual({
      command: "irm https://antigravity.google/cli/install.ps1 | iex",
      note: "PowerShell",
    });
    expect(fixOf("run (this) now")).toEqual({
      command: "run (this) now",
      note: "",
    });
  });
});

describe("the table of agents", () => {
  it("names them while they are checked for the first time", () => {
    const rows = agentRows([], true);
    expect(rows.map((row) => row.name)).toEqual([
      "Codex",
      "Claude Code",
      "Antigravity",
      "OpenRouter",
    ]);
    expect(new Set(rows.map((row) => row.word))).toEqual(
      new Set(["Checking…"]),
    );
  });
  it("stays in its order when the answer comes", () => {
    const list = ["openrouter", "other", "claude", "codex"].map((id) =>
      health({ id }),
    );
    expect(agentRows(list, false).map((row) => row.id)).toEqual([
      "codex",
      "claude",
      "openrouter",
      "other",
    ]);
  });
  it("says so when the check failed", () => {
    expect(agentRows([], false)[0]).toMatchObject({
      word: "Not checked",
      ready: null,
      fix: null,
    });
  });
  it("keeps what is known while it checks again", () => {
    expect(agentRows([health({})], true)).toHaveLength(1);
    expect(agentRows([health({})], true)[0].word).toBe("Ready");
  });
  it("knows who can't start, and only of those it has checked", () => {
    const list = [health({ id: "claude", ready: false, logged_in: false })];
    expect(notReady(list, "claude")?.word).toBe("Sign in needed");
    expect(notReady(list, "codex")).toBeNull();
    expect(notReady([health({})], "codex")).toBeNull();
  });
});
