/** Slash commands typed in the composer. They act on the workspace and are never
 * sent to the agent. */
export type Command =
  | { kind: "none" }
  | { kind: "new" | "stop" | "verify" | "help" }
  | { kind: "model"; arg: string }
  | { kind: "unknown"; arg: string };

export const COMMANDS = [
  { name: "/new", help: "Start a new session" },
  { name: "/stop", help: "Stop the running turn" },
  { name: "/verify", help: "Run the project's verify command" },
  { name: "/model", help: "Switch model: /model <id>" },
  { name: "/help", help: "List these commands" },
];

/** A command is a first word starting with "/" and containing no other "/", so a
 * prompt that begins with a path like /src/app.ts still goes to the agent. */
export function parseCommand(text: string): Command {
  const trimmed = text.trim();
  const match = /^\/([A-Za-z]+)(?:\s+([\s\S]*))?$/.exec(trimmed);
  if (!match || text.trimStart() !== text) return { kind: "none" };
  const name = match[1].toLowerCase(),
    arg = (match[2] ?? "").trim();
  switch (name) {
    case "new":
    case "stop":
    case "verify":
    case "help":
      // "/new feature: add login" is a prompt, not a command with junk after it.
      return arg ? { kind: "none" } : { kind: name };
    case "model":
      return { kind: "model", arg };
    default:
      return { kind: "unknown", arg: "/" + match[1] };
  }
}

export const commandHelp = () =>
  COMMANDS.map((c) => `${c.name}: ${c.help}`).join(" · ");
export const unknownCommand = (name: string) =>
  `Unknown command ${name}. Type /help for the list, or start the message with a space to send it to the agent as it is.`;
