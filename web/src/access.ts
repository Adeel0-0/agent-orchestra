/** What an agent may do at each level, in words that match what the server really asks it to
 * do: `codexapp.rs`, `claude.rs`, `antigravity.rs` and `tools/policy.rs`. Three of the four
 * agents never ask when they may only read, so no text may promise that. */
const NAMES: Record<string, string> = {
  "read-only": "Read only",
  edit: "Edit",
  full: "Full access",
};
export const ACCESS_LEVELS = Object.keys(NAMES);
export const accessName = (level: string) => NAMES[level] ?? level;

const FULL =
  "Runs any command and changes any file without asking, also outside the project.";
const PLAN =
  "Reads the project and makes a plan. It changes nothing and never asks.";
const TEXTS: Record<string, Record<string, string>> = {
  codex: {
    "read-only": "Reads the project. It changes nothing and never asks.",
    edit: "Edits files in the project. Asks before commands it doesn’t know are safe.",
    full: FULL,
  },
  claude: {
    "read-only": PLAN,
    edit: "Edits files and runs commands without asking. Claude Code itself blocks what it judges risky.",
    full: FULL,
  },
  antigravity: {
    "read-only": PLAN,
    edit: "Edits files and runs commands in its own sandbox, without asking.",
    full: FULL,
  },
  openrouter: {
    "read-only":
      "Reads the project. Asks you before each edit and each command.",
    edit: "Edits project files without asking. Asks before each command. Commands have no sandbox.",
    full: "Edits files and runs commands without asking. Commands have no sandbox.",
  },
};
const UNKNOWN: Record<string, string> = {
  "read-only": "Reads the project.",
  edit: "Edits files in the project.",
  full: FULL,
};

export const accessText = (agent: string, level: string) =>
  (TEXTS[agent] ?? UNKNOWN)[level] ?? "";
/** The agents that can stop and wait for an answer while they may edit. */
export const asksWhenEditing = (agent: string) =>
  agent === "codex" || agent === "openrouter";
