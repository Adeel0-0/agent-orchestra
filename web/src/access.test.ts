import { describe, expect, it } from "vitest";
import { accessName, accessText } from "./access";

// What each agent really does is set in crates/orchestra/src/players (codexapp.rs, claude.rs,
// antigravity.rs) and src/tools/policy.rs, and in the Go files they match.
describe("access texts", () => {
  it("names the three levels without promising a question", () => {
    expect(["read-only", "edit", "full"].map(accessName)).toEqual([
      "Read only",
      "Edit",
      "Full access",
    ]);
  });
  it.each(["codex", "claude", "antigravity"])(
    "says that %s never asks when it may only read",
    (agent) => {
      expect(accessText(agent, "read-only")).toMatch(/never asks/);
    },
  );
  it("says who asks before what", () => {
    expect(accessText("openrouter", "read-only")).toMatch(
      /asks you before each edit and each command/i,
    );
    expect(accessText("codex", "edit")).toMatch(/asks before commands/i);
    expect(accessText("claude", "edit")).toMatch(/without asking/);
    expect(accessText("antigravity", "edit")).toMatch(/without asking/);
    expect(accessText("openrouter", "edit")).toMatch(
      /asks before each command.*no sandbox/i,
    );
  });
  it.each(["codex", "claude", "antigravity", "openrouter", "new-agent"])(
    "is plain about full access for %s",
    (agent) => {
      expect(accessText(agent, "full")).toMatch(/without asking/);
    },
  );
});
