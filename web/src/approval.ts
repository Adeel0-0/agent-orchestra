import { describeTool, fields, filesOf, visible } from "./tools";

/** A permission request in plain words. All of it comes from a model, so it may be made to
 * look smaller than it is: what isn't expected is said, never left out. */
export type ApprovalText = {
  title: string;
  command: string | null;
  files: string[];
  /** What an edit replaces, and with what; "" is a real answer. */
  before: string | null;
  after: string | null;
  facts: [string, string][];
  /** What reaches further than it looks, or isn't known. */
  warnings: string[];
  allow: string;
  /** Said only when it is true. */
  scope: string | null;
  /** One known action: a single key may answer it. */
  quick: boolean;
  /** What was asked, in one line, for after the answer. */
  record: string;
};

/** The fields each agent's server sends (`codexapp/turn.rs`, `tools/schemas.rs`). OpenRouter's
 * are the model's own arguments, so it can add any other. */
const EXPECTED = new Map([
  ["codex run_command", ["command", "cwd", "network"]],
  ["codex edit_file", ["paths", "grant_root"]],
  ["openrouter run_command", ["command", "timeout"]],
  ["openrouter edit_file", ["path", "old", "new"]],
  ["openrouter write_file", ["path", "content"]],
]);

const text = (value: unknown) =>
  typeof value === "string" ? visible(value) : null;
const given = (value: unknown) =>
  value !== undefined && value !== null && value !== false;
const lastPart = (path: string) =>
  path.split(/[\\/]/).filter(Boolean).at(-1) ?? path;

function networkWarning(network: unknown): string {
  const host = text(fields(network).host) || text(network);
  return host
    ? `It also asks for network access: ${host}. Nothing says for how long.`
    : "It also asks for network access, and didn’t say which sites or for how long.";
}

export function describeApproval(
  player: string,
  agent: string,
  tool: string,
  input: unknown,
): ApprovalText {
  const all = fields(input),
    { kind } = describeTool(tool, input),
    isCommand = kind === "command",
    isEdit = kind === "edit";
  const expected = EXPECTED.get(`${player} ${tool}`),
    unknown = Object.keys(all).filter((key) => !expected?.includes(key));
  // Only Codex's server sets these. From a model they would be a claim, not a fact.
  const own = (key: string) => (expected?.includes(key) ? all[key] : undefined);

  const command = text(all.command) || null,
    files = filesOf(all).map(visible),
    root = text(own("grant_root")) || null,
    cwd = text(own("cwd")) || null,
    network = given(own("network"));
  const writes = tool.toLowerCase().startsWith("write"),
    after = writes ? text(all.content) : (text(all.new) ?? text(all.content)),
    before = writes || after === null ? null : text(all.old);

  const warnings: string[] = [];
  if (isCommand && command === null)
    warnings.push(`${agent} didn’t say which command.`);
  if (isEdit && files.length === 0)
    warnings.push(`${agent} didn’t say which files.`);
  if (network) warnings.push(networkWarning(all.network));
  if (root)
    warnings.push(
      `It may then write anywhere in ${root} until this session ends, without asking again.`,
    );
  else if (given(own("grant_root")))
    warnings.push(
      "It asks for a lasting permission that Orchestra can’t read. See the raw request.",
    );
  if (isEdit && after === null)
    warnings.push(
      "Orchestra can’t show the edit itself, or whether it moves or deletes files.",
    );
  else if (isEdit && after === "")
    warnings.push(writes ? "It empties the file." : "It deletes this text.");
  if (!expected)
    warnings.push(
      "Orchestra doesn’t know this kind of request. Read the raw request before you answer.",
    );
  else if (unknown.length)
    warnings.push(
      `The request has parts that Orchestra doesn’t know: ${visible(unknown.sort().join(", "))}. See the raw request.`,
    );

  const what = isCommand
    ? "run a command"
    : isEdit
      ? `edit ${files.length === 1 ? "a file" : files.length ? `${files.length} files` : "files"}`
      : `use ${visible(tool) || "a tool"}`;
  const title = `${agent} wants to ${what}`,
    single = Boolean(expected) && !unknown.length && !given(own("grant_root"));
  return {
    title,
    command,
    files,
    before,
    after,
    facts: cwd ? [["Runs in", cwd]] : [],
    warnings,
    allow: root
      ? `Allow edits in ${lastPart(root)} until this session ends`
      : isCommand
        ? "Allow command"
        : isEdit
          ? "Allow edit"
          : "Allow",
    scope: single && !network ? "This action only" : null,
    quick: single && (isCommand ? command !== null : files.length > 0),
    record: `${command ?? (files.join(", ") || title)}${root ? `, and edits anywhere in ${root} until this session ends` : ""}${network ? ", with network access" : ""}`,
  };
}
