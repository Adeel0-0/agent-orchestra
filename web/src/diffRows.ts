/** One line of a diff as the page shows it. `line` is its number in the new file, or in the
 * old one for a removed line; `mark` is the part that changed. */
export type Range = [from: number, to: number];
export type DiffRow =
  | { kind: "hole"; count: number }
  | { kind: "same"; line: number; text: string }
  | { kind: "added" | "removed"; line: number; text: string; mark?: Range }
  | { kind: "note"; text: string };
type Changed = Extract<DiffRow, { kind: "added" | "removed" }>;

const HUNK = /^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@/;
/** Lines between a file's name and its first hunk that say nothing to a reader. */
const PLUMBING = /^(diff --git |index |--- |\+\+\+ |similarity index )/;
/** Beyond this, comparing every removed with every added line costs more than it shows. */
const MOST_PAIRS = 2500;

/** What a new file is by its mode, when it isn't an ordinary one. */
const NEW_FILE: Record<string, string> = {
  "new file mode 100755": "New file, can be run as a program",
  "new file mode 120000": "New symbolic link",
  "new file mode 160000": "New submodule",
};

const note = (line: string): DiffRow => ({
  kind: "note",
  text: line.startsWith("new file mode")
    ? (NEW_FILE[line.trim()] ?? "New file")
    : line.startsWith("deleted file mode")
      ? "Deleted"
      : line.replace(/^\\ /, ""),
});

/** The changed middle of two lines, in whole words; null when they have little in common. */
export function wordChange(a: string, b: string): [Range, Range] | null {
  let start = 0,
    end = 0;
  while (start < a.length && start < b.length && a[start] === b[start]) start++;
  while (
    end < a.length - start &&
    end < b.length - start &&
    a[a.length - 1 - end] === b[b.length - 1 - end]
  )
    end++;
  while (start > 0 && /\w/.test(a[start - 1])) start--;
  while (end > 0 && /\w/.test(a[a.length - end])) end--;
  const indent = (line: string) => line.length - line.trimStart().length,
    lead = indent(a);
  if (lead !== indent(b)) return null;
  const shared = start - lead + end;
  return shared < Math.min(a.length, b.length) / 2
    ? null
    : [
        [start, a.length - end],
        [start, b.length - end],
      ];
}

/** Marks what changed in each removed line and the first added line that is like it. */
function pair(removed: readonly Changed[], added: readonly Changed[]) {
  if (removed.length * added.length > MOST_PAIRS) return [...removed, ...added];
  const old = removed.map((row) => ({ ...row })),
    fresh = added.map((row) => ({ ...row }));
  for (const row of old) {
    for (const other of fresh) {
      const change = other.mark ? null : wordChange(row.text, other.text);
      if (!change) continue;
      [row.mark, other.mark] = change;
      break;
    }
  }
  // A line that only gained or lost its end has nothing to mark on one side.
  return [...old, ...fresh].map(({ mark, ...row }) =>
    mark && mark[1] > mark[0] ? { ...row, mark } : row,
  );
}

export function diffRows(lines: readonly string[]): DiffRow[] {
  const rows: DiffRow[] = [];
  let removed: Changed[] = [],
    added: Changed[] = [];
  let oldLine = 1,
    newLine = 1,
    oldLeft = 0,
    newLeft = 0;
  const flush = () => {
    rows.push(...pair(removed, added));
    removed = [];
    added = [];
  };
  for (const line of lines) {
    // The header says how long a hunk is, so a removed "-- x" isn't taken for a file name.
    if (oldLeft > 0 || newLeft > 0) {
      const text = line.slice(1);
      if (line[0] === "-") {
        if (added.length) flush();
        removed.push({ kind: "removed", line: oldLine++, text });
        oldLeft--;
        continue;
      }
      if (line[0] === "+") {
        added.push({ kind: "added", line: newLine++, text });
        newLeft--;
        continue;
      }
      if (line[0] === " " || line === "") {
        flush();
        rows.push({ kind: "same", line: newLine++, text });
        oldLine++;
        oldLeft--;
        newLeft--;
        continue;
      }
    }
    flush();
    const hunk = HUNK.exec(line);
    if (hunk) {
      const [oldFrom, oldCount, newFrom, newCount] = [1, 2, 3, 4].map((at) =>
        Number(hunk[at] ?? 1),
      );
      // With no line on its side, a header names the line before.
      const from = newCount === 0 ? newFrom + 1 : newFrom,
        left = from - newLine;
      if (left > 0) rows.push({ kind: "hole", count: left });
      oldLine = oldCount === 0 ? oldFrom + 1 : oldFrom;
      newLine = from;
      oldLeft = oldCount;
      newLeft = newCount;
    } else if (line.startsWith("diff --git ")) {
      // The other kind of a file that changed its type starts at its own first line.
      oldLine = 1;
      newLine = 1;
    } else if (line && !PLUMBING.test(line)) rows.push(note(line));
  }
  flush();
  return rows;
}

const C_LIKE = String.raw`//.*$|/\*.*?(?:\*/|$)|^\s*\*(?: .*)?$`;
const WORDS: [files: RegExp, words: string, comment: string][] = [
  [
    /\.[cm]?[jt]sx?$/,
    "import export from type interface enum const let var function return for of in if else switch case break continue while do try catch finally throw new class extends implements async await yield default static typeof void",
    C_LIKE,
  ],
  [
    /\.py$/,
    "import from def class return if elif else for while in not and or is with as try except finally raise lambda yield async await pass break continue global",
    "#.*$",
  ],
  [
    /\.go$/,
    "package import func return if else for range type struct interface map chan go defer switch case default var const select break continue",
    C_LIKE,
  ],
  [
    /\.rs$/,
    "use mod pub fn let mut struct enum impl trait match if else for in while loop return const static async await move where break continue unsafe",
    C_LIKE,
  ],
];
const LANGUAGES = WORDS.map(([files, words, comment]) => ({
  files,
  // Strings come first, so that nothing inside them counts.
  tokens: new RegExp(
    String.raw`("(?:[^"\\]|\\.)*"|'(?:[^'\\]|\\.)*'|${"`"}(?:[^${"`"}\\]|\\.)*${"`"})|(${comment})|(?<![\w.$])(${words.split(" ").join("|")})(?![\w$])`,
    "g",
  ),
}));

export type Piece = { text: string; kind?: "word" | "note"; marked: boolean };

/** Cuts a line where its look changes: keywords, comments and what changed. Only for a few
 * languages, by their file names; others are shown plain. */
export function pieces(text: string, path: string, mark?: Range): Piece[] {
  const spans: { from: number; to: number; kind?: Piece["kind"] }[] = [];
  const tokens = LANGUAGES.find(({ files }) => files.test(path))?.tokens;
  let at = 0;
  const add = (to: number, kind?: Piece["kind"]) => {
    if (to > at) spans.push({ from: at, to, kind });
    at = to;
  };
  if (tokens)
    for (const found of text.matchAll(tokens)) {
      if (!found[0] || found[1] !== undefined) continue;
      add(found.index);
      add(
        found.index + found[0].length,
        found[2] === undefined ? "word" : "note",
      );
    }
  add(text.length);
  const [from, to] = mark ?? [0, 0];
  return spans.flatMap((span) => {
    const cuts = [span.from, from, to, span.to]
      .filter((cut) => cut >= span.from && cut <= span.to)
      .sort((a, b) => a - b);
    return cuts.slice(1).flatMap((end, index) =>
      end > cuts[index]
        ? [
            {
              text: text.slice(cuts[index], end),
              kind: span.kind,
              marked: cuts[index] >= from && end <= to,
            },
          ]
        : [],
    );
  });
}
