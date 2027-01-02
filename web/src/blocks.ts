/** Cuts an answer into its outermost Markdown blocks, so that a long one is not read again from
 * its start for every word that comes. Not to cut is always right. A cut is made only where
 * nothing before it can reach across: at a blank line, before a line without an indent. */

/** A line that opens a fence: its indent, its signs and what follows them. */
const FENCE = /^([ \t]*)(`{3,}(?=[^`]*$)|~{3,})(.*)$/;
/** Lists go on over blank lines, and what is in them is indented. */
const ITEM = /^[ \t]*(?:[-*+]|\d{1,9}[.)])(?:[ \t]|$)/;
/** These kinds of HTML go on over blank lines, until their own end. */
const HTML: [start: RegExp, end: RegExp][] = [
  [
    /^ {0,3}<(?:script|pre|style|textarea)(?:[\s>]|$)/i,
    /<\/(?:script|pre|style|textarea)>/i,
  ],
  [/^ {0,3}<!--/, /-->/],
  [/^ {0,3}<\?/, /\?>/],
  [/^ {0,3}<![a-z]/i, />/],
  [/^ {0,3}<!\[CDATA\[/, /\]\]>/],
];
/** Other HTML goes on until a blank line. */
const TAG = /^ {0,3}<\/?[a-z]/i;
/** The address of a link that is written elsewhere as [name]. */
const ADDRESS = /^ {0,3}\[(?!\^)[^\]]+\]:[ \t]*\S/;
/** An indent of this many characters makes code of it, outside a list. */
const CODE_INDENT = 4;

/** How many characters the addresses may add to all blocks together. */
const MOST_ADDED = 50_000;

const indentOf = (line: string) => line.length - line.trimStart().length;
const closes = (line: string, fence: string) => {
  const text = line.trim();
  return text.length >= fence.length && text === fence[0].repeat(text.length);
};

export function blocks(text: string): string[] {
  const all: string[] = [],
    addresses: string[] = [];
  let lines: string[] = [],
    blank = false,
    inList = false,
    inTags = false,
    /** The block has nothing but addresses so far. */
    onlyAddresses = true,
    /** Only a whole reader of Markdown can tell what the next line is: no more cuts. */
    lost = false,
    fence: string | null = null,
    fenceIndent = 0,
    until: RegExp | null = null;
  const finish = () => {
    if (lines.some((line) => line.trim())) all.push(lines.join("\n"));
    lines = [];
    inList = false;
    onlyAddresses = true;
  };
  for (const line of text.replaceAll("\r\n", "\n").split("\n")) {
    const isBlank = !line.trim(),
      isIndented = /^\s/.test(line);
    // Without its indent a line has left the list, if this fence was in one.
    if (fence !== null && fenceIndent > 0 && inList && !isBlank && !isIndented)
      lost = true;
    if (fence !== null || until || lost) {
      lines.push(line);
      if (fence !== null && closes(line, fence)) {
        const more = indentOf(line) - fenceIndent;
        if (fenceIndent === 0 ? more < CODE_INDENT : more <= 0) fence = null;
        else if (fenceIndent > 0) lost = true;
      }
      if (until?.test(line)) until = null;
      blank = isBlank;
      continue;
    }
    const isItem = ITEM.test(line);
    if (blank && !isBlank && !isIndented && !(isItem && inList)) finish();
    // Only at the start of a block: in a paragraph it is text.
    onlyAddresses &&= isBlank || ADDRESS.test(line);
    if (onlyAddresses && !isBlank) addresses.push(line);
    lines.push(line);
    blank = isBlank;
    if (isBlank) {
      inTags = false;
      continue;
    }
    inList ||= isItem;
    inTags ||= TAG.test(line);
    const [, indent, signs] = FENCE.exec(afterMarker(line)) ?? [];
    if (signs && (indent.length < CODE_INDENT || inList)) {
      if (inTags) lost = true; // whether it is a fence there
      fence = signs;
      fenceIndent = line.indexOf(signs);
      continue;
    }
    const html = HTML.find(([start]) => start.test(line));
    if (html && !html[1].test(line)) until = html[1];
  }
  finish();
  if (!addresses.length) return all;
  // Every block is read by itself, so it gets the addresses that it may name.
  const known = `${addresses.join("\n")}\n\n`,
    named = all.filter((block) => block.includes("[")).length;
  // With many of both, one reading of the whole is less work.
  if (known.length * named > MOST_ADDED) return [text];
  return all.map((block) => (block.includes("[") ? known + block : block));
}

/** A fence can stand on the line of its list item. */
const afterMarker = (line: string) =>
  line.replace(/^([ \t]*(?:[-*+]|\d{1,9}[.)])[ \t]+)+/, "");

export type Code = { info: string; text: string; open: boolean };

/** The block as code, if it is one fence and nothing else: then nobody has to read it as
 * Markdown, however long it grows. */
export function asCode(block: string): Code | null {
  const end = block.indexOf("\n"),
    first = end < 0 ? block : block.slice(0, end);
  const [, indent, signs, info] = FENCE.exec(first) ?? [];
  if (!signs || indent) return null;
  const lines = end < 0 ? [] : block.slice(end + 1).split("\n"),
    close = lines.findIndex(
      (line) => /^ {0,3}\S/.test(line) && closes(line, signs),
    );
  if (close >= 0 && lines.slice(close + 1).some((line) => line.trim()))
    return null;
  return {
    info: info.trim(),
    text: (close < 0 ? lines : lines.slice(0, close)).join("\n"),
    open: close < 0,
  };
}

/** A last line of which nobody knows yet what it will be: "-" under a line would make a heading
 * of it for a moment, and "[ ]" is a word before it is a box. */
const UNDECIDED =
  /^[ \t]*(?:[-=*_+#>|`~]+|\d{1,9}[.)]?|[-*+][ \t]+\[[ xX]?\]?|\[)[ \t]*$/;
const count = (text: string, sign: string) => text.split(sign).length - 1;

/** The block that is being written, as it will look when it goes on: so that no sign of Markdown
 * stands there for a moment and then turns into something else. */
export function steady(block: string): string {
  const lines = block.split("\n");
  if (UNDECIDED.test(lines.at(-1)!)) lines.pop();
  // The first row of a table is one only when the line under it is complete.
  let row = lines.length;
  while (row > 0 && /^[ \t]*\|/.test(lines[row - 1])) row--;
  if (lines.length - row > 0 && lines.length - row < 3) lines.length = row;
  const from = lines.lastIndexOf("") + 1;
  return [...lines.slice(0, from), closed(lines.slice(from).join("\n"))].join(
    "\n",
  );
}

/** Ends the code, the strong words or the link that are open at the end of a text. */
function closed(text: string): string {
  if (count(text, "`") % 2) return `${text}\``;
  // A link shows its words until its address is complete.
  const words = text.replace(/!?\[([^[\]\n]*)(?:\]\([^)\n]*|\])?$/, "$1");
  if (count(words.replace(/`[^`]*`/g, ""), "**") % 2 === 0) return words;
  return /\*\*\s*$/.test(words)
    ? words.replace(/\*\*\s*$/, "")
    : `${words.trimEnd()}**`;
}
