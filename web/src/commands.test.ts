import { describe, expect, it } from "vitest";
import { parseCommand, COMMANDS } from "./commands";
import { isFresh, notificationFor } from "./notify";
import { imageProblem, MAX_IMAGES, MAX_IMAGE_BYTES } from "./images";

describe("slash commands", () => {
  it("leaves ordinary prompts alone", () => {
    expect(parseCommand("Explain the parser")).toEqual({ kind: "none" });
    expect(parseCommand("  /path/to/file is broken")).toEqual({ kind: "none" });
    expect(parseCommand("")).toEqual({ kind: "none" });
  });
  it("parses the known commands", () => {
    expect(parseCommand("/new")).toEqual({ kind: "new" });
    expect(parseCommand("/stop ")).toEqual({ kind: "stop" });
    expect(parseCommand("/VERIFY")).toEqual({ kind: "verify" });
    expect(parseCommand("/help")).toEqual({ kind: "help" });
    expect(parseCommand("/model openai/gpt-x")).toEqual({
      kind: "model",
      arg: "openai/gpt-x",
    });
    expect(parseCommand("/model")).toEqual({ kind: "model", arg: "" });
  });
  it("sends prompts that merely start like a command to the agent", () => {
    // Commands without arguments only match when typed alone.
    expect(parseCommand("/new feature: add login")).toEqual({ kind: "none" });
    expect(parseCommand("/stop the server after the tests")).toEqual({
      kind: "none",
    });
    expect(parseCommand("/verify that the cache works")).toEqual({
      kind: "none",
    });
  });
  it("reports unknown commands instead of sending them to the agent", () => {
    expect(parseCommand("/deploy now")).toEqual({
      kind: "unknown",
      arg: "/deploy",
    });
  });
  it("documents every command", () => {
    expect(COMMANDS.map((c) => c.name)).toEqual([
      "/new",
      "/stop",
      "/verify",
      "/model",
      "/help",
    ]);
  });
});

describe("desktop notifications", () => {
  const ev = (type: string, extra: object = {}) => ({ seq: 1, type, ...extra });
  it("notifies about approvals, finished turns and verification", () => {
    expect(
      notificationFor(
        ev("permission.requested", { tool: "run_command" }),
        "Fix tests",
      ),
    ).toEqual({
      title: "Approval needed",
      body: "Fix tests: run_command",
    });
    expect(
      notificationFor(
        ev("turn.completed", { stop_reason: "end_turn" }),
        "Fix tests",
      )?.title,
    ).toBe("Turn finished");
    expect(
      notificationFor(
        ev("turn.completed", { stop_reason: "error" }),
        "Fix tests",
      )?.title,
    ).toBe("Turn stopped with an error");
    expect(
      notificationFor(
        ev("verify.result", {
          ok: false,
          message: "Verification failed (exit 1)",
        }),
        "x",
      ),
    ).toEqual({
      title: "Verification failed",
      body: "x: Verification failed (exit 1)",
    });
  });
  it("never announces replayed history", () => {
    const opened = 1000;
    const old = { seq: 7, type: "turn.completed", timestamp: 900 };
    const fresh = { seq: 8, type: "turn.completed", timestamp: 1001 };
    expect(isFresh(old, 0, opened)).toBe(false); // recorded before the tab opened it
    expect(isFresh(fresh, 0, opened)).toBe(true);
    expect(isFresh(fresh, 8, opened)).toBe(false); // already announced
    expect(isFresh({ seq: 9, type: "x" }, 0, opened)).toBe(false); // no timestamp
  });
  it("stays quiet for streaming events and user-initiated stops", () => {
    expect(notificationFor(ev("text.delta", { text: "hi" }), "x")).toBeNull();
    expect(
      notificationFor(ev("turn.completed", { stop_reason: "cancelled" }), "x"),
    ).toBeNull();
  });
});

describe("pasted images", () => {
  it("accepts supported images within the limits", () => {
    expect(imageProblem({ type: "image/png", size: 1000 }, 0)).toBeNull();
    expect(
      imageProblem({ type: "image/webp", size: MAX_IMAGE_BYTES }, 3),
    ).toBeNull();
  });
  it("explains what is wrong", () => {
    expect(imageProblem({ type: "image/svg+xml", size: 10 }, 0)).toMatch(
      /PNG, JPEG/,
    );
    expect(imageProblem({ type: "application/pdf", size: 10 }, 0)).toMatch(
      /PNG, JPEG/,
    );
    expect(
      imageProblem({ type: "image/png", size: MAX_IMAGE_BYTES + 1 }, 0),
    ).toMatch(/5 MB/);
    expect(imageProblem({ type: "image/png", size: 10 }, MAX_IMAGES)).toMatch(
      /at most 4/,
    );
  });
});
