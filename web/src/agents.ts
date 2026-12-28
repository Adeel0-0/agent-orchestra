import type { Health } from "./types";

export type Agent = { id: string; name: string };
export const AGENTS: readonly Agent[] = [
  { id: "codex", name: "Codex" },
  { id: "claude", name: "Claude Code" },
  { id: "antigravity", name: "Antigravity" },
  { id: "openrouter", name: "OpenRouter" },
];
export const agentName = (id: string) =>
  AGENTS.find((agent) => agent.id === id)?.name ?? id;

/** What to do about an agent that isn't ready. Without a command the note is all there is. */
export type Fix = { command: string | null; note: string };
export type AgentRow = {
  id: string;
  name: string;
  /** Null when it isn't known. */
  ready: boolean | null;
  word: string;
  about: string;
  fix: Fix | null;
};

/** The server's hint: a command, and sometimes more about it, "claude  (then /login)". */
export function fixOf(hint: string): Fix {
  const parts = /^(.*?)\s{2,}\((.*)\)$/.exec(hint.trim());
  return parts
    ? { command: parts[1], note: parts[2] }
    : { command: hint.trim(), note: "" };
}

/** A program prints what it likes; only a version number is shown. */
const versionOf = (text: string | null | undefined) =>
  /\d+(?:\.\d+)+[\w.+-]*/.exec(text ?? "")?.[0] ?? "";

/** One agent, in words that say no more than the server checked (`registry.rs`): Antigravity
 * has no way to ask for its sign-in, and of OpenRouter only the key is looked for. */
export function agentRow(health: Health): AgentRow {
  const { id, ready, path, logged_in, fix } = health,
    base = { id, name: agentName(id), ready, about: "", fix: null };
  if (ready) {
    const version = versionOf(health.version);
    if (id === "openrouter")
      return {
        ...base,
        word: "Ready",
        about: "A key is saved. Its credit isn’t checked.",
      };
    return logged_in === null
      ? {
          ...base,
          word: "Installed",
          about: `${version ? `${version}. ` : ""}Its sign-in can’t be checked from here.`,
        }
      : { ...base, word: "Ready", about: version };
  }
  // Checked, and yet no place: the server couldn't look, and its text is the reason.
  if (!path && logged_in === false)
    return {
      ...base,
      word: "Not ready",
      fix: fix ? { command: null, note: fix } : null,
    };
  return {
    ...base,
    word: !path
      ? "Not installed"
      : id === "openrouter"
        ? "Needs a key"
        : "Sign in needed",
    fix: fix ? fixOf(fix) : null,
  };
}

const place = ({ id }: { id: string }) => {
  const at = AGENTS.findIndex((agent) => agent.id === id);
  return at < 0 ? AGENTS.length : at;
};

/** The table, always in one order. Before the first answer the agents have their names, so
 * nothing jumps. */
export const agentRows = (
  health: readonly Health[],
  checking: boolean,
): AgentRow[] =>
  health.length
    ? [...health].sort((a, b) => place(a) - place(b)).map(agentRow)
    : AGENTS.map(({ id, name }) => ({
        id,
        name,
        ready: null,
        word: checking ? "Checking…" : "Not checked",
        about: "",
        fix: null,
      }));

/** Why this agent can't start, if the last check found a reason. */
export function notReady(
  health: readonly Health[],
  id: string,
): AgentRow | null {
  const found = health.find((item) => item.id === id);
  return found && !found.ready ? agentRow(found) : null;
}
