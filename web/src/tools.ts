/** One vocabulary for the tools of all agents. Each agent has its own names and puts the
 * file or command in another field (`path`, `paths`, `file_path`, ...). */
export type ToolKind = "read" | "edit" | "command" | "search" | "other";
export type ToolText = { kind: ToolKind; label: string; target: string };

/** A Map, because a model may call a tool "constructor". */
const KNOWN = new Map<string, [ToolKind, string]>(
  Object.entries({
    read_file: ["read", "Read file"],
    read: ["read", "Read file"],
    list_dir: ["read", "List folder"],
    ls: ["read", "List folder"],
    edit_file: ["edit", "Edit file"],
    edit: ["edit", "Edit file"],
    multiedit: ["edit", "Edit file"],
    notebookedit: ["edit", "Edit file"],
    write_file: ["edit", "Write file"],
    write: ["edit", "Write file"],
    run_command: ["command", "Run command"],
    shell: ["command", "Run command"],
    bash: ["command", "Run command"],
    powershell: ["command", "Run command"],
    grep: ["search", "Search text"],
    glob: ["search", "Find files"],
    web_search: ["search", "Search the web"],
    websearch: ["search", "Search the web"],
    webfetch: ["read", "Read web page"],
    todo_list: ["other", "Update task list"],
    todowrite: ["other", "Update task list"],
  }),
);
const FILES = ["path", "file_path", "notebook_path"];
const TARGETS = ["command", "pattern", "query", "url"];

export const fields = (input: unknown): Record<string, unknown> =>
  input && typeof input === "object" && !Array.isArray(input)
    ? (input as Record<string, unknown>)
    : {};
const isText = (value: unknown): value is string =>
  typeof value === "string" && value !== "";

/** Every file a request names, in whichever field: an agent decides what is in it. */
export const filesOf = (all: Record<string, unknown>): string[] => [
  ...new Set(
    [
      ...FILES.map((key) => all[key]),
      ...(Array.isArray(all.paths) ? all.paths : []),
    ].filter(isText),
  ),
];

export function describeTool(name: string, input: unknown): ToolText {
  const all = fields(input),
    files = filesOf(all),
    [kind, label] = KNOWN.get(name.toLowerCase()) ?? [
      "other" as const,
      name || "Use a tool",
    ];
  const other = [...TARGETS.map((key) => all[key]), ...Object.values(all)];
  return {
    kind,
    label:
      files.length > 1 && kind === "edit"
        ? `Edit ${files.length} files`
        : label,
    target:
      kind === "search" && isText(all.pattern)
        ? [all.pattern, ...files].join(" in ")
        : files.join(", ") || (other.find(isText) ?? ""),
  };
}

/** Text that the user approves, with the characters shown that could hide a part of it:
 * control characters, those without a width, and those that turn the direction of the text. */
export const visible = (text: string) =>
  text
    .replaceAll("\r\n", "\n")
    .replace(
      /[\u0000-\u0008\u000b-\u001f\u007f-\u009f\u00ad\u061c\u115f\u1160\u180e\u200b-\u200f\u2028-\u202e\u2060-\u206f\u3164\ufeff\uffa0\u{e0000}-\u{e007f}]/gu,
      (char) => `\\u{${char.codePointAt(0)!.toString(16)}}`,
    );

/** An answer as it goes to the clipboard, and from there maybe into a terminal. Like `visible`,
 * but joiners and marks of direction stay: Persian, Hindi and many emoji are made with them. */
export const copyable = (text: string) =>
  text.replace(/[^\u00ad\u200c-\u200f]+/g, visible);
