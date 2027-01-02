import rehypeHighlight, { type Options } from "rehype-highlight";
import { visible } from "./tools";

type Grammar = NonNullable<Options["languages"]>[string];

/** PowerShell, which isn't in the usual set, and is what agents write on Windows. */
const powershell: Grammar = (hljs) => ({
  name: "PowerShell",
  case_insensitive: true,
  keywords: {
    $pattern: "-?[a-z]+",
    keyword:
      "begin break catch class continue data do dynamicparam else elseif end enum exit filter finally for foreach from function if in param process return switch throw trap try until using while",
    literal: "",
  },
  contains: [
    hljs.COMMENT("<#", "#>"),
    hljs.COMMENT(/(?<![^\s;(){}])#/, "$"),
    { scope: "string", begin: /@"/, end: /^"@/ },
    { scope: "string", begin: /@'/, end: /^'@/ },
    // A backslash is only a backslash here.
    {
      scope: "string",
      begin: /"/,
      end: /"/,
      contains: [{ begin: /`[\s\S]|""/ }],
    },
    { scope: "string", begin: /'/, end: /'/, contains: [{ begin: /''/ }] },
    { scope: "literal", begin: /\$(?:true|false|null)\b/ },
    { begin: /\$\{[^}]*\}|\$[\w:]+/ },
    { scope: "title", begin: /\b[a-z]+-[a-z][a-z\d]*\b/ },
    { scope: "number", begin: /\b\d+(?:\.\d+)?(?:kb|mb|gb|tb)?\b/ },
  ],
});

/** What a language is called, and the names that agents write for it. A Map, because an agent
 * may write "constructor". */
const NAMES = new Map<string, string>(
  Object.entries({
    TypeScript: "ts typescript mts cts",
    TSX: "tsx",
    JavaScript: "js javascript mjs cjs node",
    JSX: "jsx",
    JSON: "json jsonc json5 jsonl",
    Python: "py python python3",
    Rust: "rs rust",
    Go: "go golang",
    Shell: "sh shell zsh console shellsession terminal",
    Bash: "bash",
    PowerShell: "powershell ps ps1 pwsh",
    "Command Prompt": "cmd bat batch dos",
    HTML: "html htm",
    XML: "xml svg",
    CSS: "css",
    SCSS: "scss",
    SQL: "sql",
    YAML: "yaml yml",
    TOML: "toml",
    INI: "ini",
    Markdown: "md markdown",
    Diff: "diff patch",
    Java: "java",
    Kotlin: "kt kotlin",
    Swift: "swift",
    C: "c h",
    "C++": "c++ cpp cc hpp",
    "C#": "c# cs csharp",
    PHP: "php",
    Ruby: "rb ruby",
    Lua: "lua",
    GraphQL: "graphql gql",
    Dockerfile: "dockerfile docker",
    Makefile: "makefile make",
    Text: "text txt plaintext plain",
  }).flatMap(([name, words]) => words.split(" ").map((word) => [word, name])),
);
const MOST_LETTERS = 24;

export type Language = {
  /** As written, in small letters: what the colours go by. */
  id: string;
  /** What the page calls it; "" when nothing was said. */
  name: string;
};

/** The language that stands behind the signs of a fence: "ts", "ts title=…", "ts:src/a.ts". */
export function languageOf(info: string): Language {
  const word = /^[^\s:{,=]*/.exec(info.trim())![0],
    id = word.toLowerCase();
  return {
    id,
    name: NAMES.get(id) ?? visible(word).slice(0, MOST_LETTERS),
  };
}

export type Kind = "word" | "value" | "name" | "note" | "added" | "removed";
export type Colored = { text: string; kind?: Kind };

/** Few looks for the many classes of highlight.js; the others stay plain. */
const KINDS = new Map<string, Kind>(
  Object.entries({
    word: "keyword selector-tag name section",
    value: "string regexp number literal symbol char link code",
    name: "title built_in type selector-class selector-id attr attribute",
    note: "comment quote meta doctag",
    added: "addition",
    removed: "deletion",
  } satisfies Record<Kind, string>).flatMap(([kind, words]) =>
    words.split(" ").map((word) => [`hljs-${word}`, kind as Kind]),
  ),
);
/** Beyond this, colours cost more time than anybody spends on reading the block. */
export const MOST_COLORED = 100_000;

type Hast = {
  type: string;
  value?: string;
  tagName?: string;
  properties?: { className?: string[] };
  children?: Hast[];
};
type Colorer = (tree: Hast, file: { message: () => void }) => void;
const colorers = [
  rehypeHighlight({
    aliases: {
      typescript: ["mts", "cts"],
      javascript: ["node"],
      json: ["json5", "jsonl"],
      shell: ["terminal"],
      python: ["python3"],
    },
  }),
  rehypeHighlight({
    languages: { powershell },
    aliases: { powershell: ["ps", "ps1", "pwsh"] },
  }),
] as unknown as Colorer[];
const KNOWS_NOTHING = { message: () => {} };

/** The pieces of a code whose look differs, or null when it stays plain. */
export function colored(text: string, { id }: Language): Colored[] | null {
  if (!id || text.length > MOST_COLORED) return null;
  const code: Hast = {
    type: "element",
    tagName: "code",
    properties: { className: [`language-${id}`] },
    children: [{ type: "text", value: text }],
  };
  const tree: Hast = {
    type: "root",
    children: [{ type: "element", tagName: "pre", children: [code] }],
  };
  for (const color of colorers) color(tree, KNOWS_NOTHING);
  const pieces: Colored[] = [];
  const add = (node: Hast, kind?: Kind) => {
    if (node.type === "text" && node.value) {
      const last = pieces.at(-1);
      if (last && last.kind === kind) last.text += node.value;
      else pieces.push({ text: node.value, kind });
    }
    const own = node.properties?.className?.map((name) => KINDS.get(name));
    node.children?.forEach((child) => add(child, own?.find(Boolean) ?? kind));
  };
  code.children!.forEach((child) => add(child));
  return pieces.some((piece) => piece.kind) ? pieces : null;
}

/** Code shorter than this is coloured anew for every word that comes. */
const SHORT = 8192,
  STEPS = 64;

/** How much of a code gets colours: all of it, as far as colours go. Long code that is still
 * being written is coloured in steps of whole lines, and its last lines stay plain until the
 * next step, or every word would cost as much as the whole. */
export function coloredLength(text: string, open: boolean): number {
  const most = Math.min(text.length, MOST_COLORED);
  if (most === text.length && (!open || most < SHORT)) return most;
  const step = open ? 2 ** Math.floor(Math.log2(most)) / STEPS : 1;
  return text.lastIndexOf("\n", Math.floor(most / step) * step - 1) + 1;
}
