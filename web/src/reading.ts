import remarkGfm from "remark-gfm";
import type { Options } from "react-markdown";
import { visible } from "./tools";

/** How the words of agents are read: as Markdown with tables, task lists and struck words. They
 * are not trusted, so nothing in them becomes HTML, and nothing is loaded from elsewhere. */
type Node = {
  type: string;
  value?: string;
  label?: string | null;
  identifier?: string;
  tagName?: string;
  properties?: Record<string, unknown>;
  children?: Node[];
};
const walk = (node: Node, change: (child: Node) => void | false) => {
  if (change(node) === false) return;
  node.children?.forEach((child) => walk(child, change));
};

const text = (value: string): Node => ({ type: "text", value });

/** Notes stay where they were written, as text. A link from a word to its note would need names
 * that other answers on this page may have too. */
const plainNotes = () => (tree: unknown) =>
  walk(tree as Node, (node) => {
    const mark = `[^${node.label ?? node.identifier ?? ""}]`;
    if (node.type === "footnoteReference") Object.assign(node, text(mark));
    if (node.type !== "footnoteDefinition") return;
    const [first, ...others] = node.children ?? [];
    const words = [text(`${mark}: `), ...(first?.children ?? [])];
    Object.assign(node, {
      type: "blockquote",
      children: [{ type: "paragraph", children: words }, ...others],
    });
  });

/** A line break is the only HTML that means something here: tables have no other way. */
const lineBreaks = () => (tree: unknown) =>
  walk(tree as Node, (node) => {
    if (node.type === "raw" && /^<br\s*\/?>$/i.test(node.value ?? ""))
      Object.assign(node, {
        type: "element",
        tagName: "br",
        properties: {},
        children: [],
      });
  });

/** Shows hidden characters: in code always, because it is there to be copied and run, and with
 * `all` in every word. Markdown can write any character by its number, so this comes after it
 * was read. Blocks of code do it themselves. */
const showHidden = (all: boolean) => () => (tree: unknown) => {
  const show = (node: Node) => {
    // HTML that isn't read as such becomes text after this.
    if ((node.type === "text" || node.type === "raw") && node.value)
      node.value = visible(node.value);
    // Of a picture the page shows only this.
    if (typeof node.properties?.alt === "string")
      node.properties.alt = visible(node.properties.alt);
  };
  walk(tree as Node, (node) => {
    if (node.tagName === "pre") return false;
    if (all) show(node);
    else if (node.tagName === "code") node.children?.forEach(show);
  });
};

export const REMARK: Options["remarkPlugins"] = [
  // "~5 MB to ~10 MB" is not struck.
  [remarkGfm, { singleTilde: false }],
  plainNotes,
];
export const REHYPE: Options["rehypePlugins"] = [lineBreaks, showHidden(false)];
export const REHYPE_ALL: Options["rehypePlugins"] = [
  lineBreaks,
  showHidden(true),
];
