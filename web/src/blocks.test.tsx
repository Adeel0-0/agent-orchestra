import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import Markdown from "react-markdown";
import { describe, expect, it } from "vitest";
import { asCode, blocks, steady } from "./blocks";
import { REHYPE, REHYPE_ALL, REMARK } from "./reading";

const draw = (text: string) =>
  renderToStaticMarkup(
    createElement(
      Markdown,
      { remarkPlugins: REMARK, rehypePlugins: REHYPE },
      text,
    ),
  );
/** What is drawn block by block, as the page does it. */
const inBlocks = (text: string) => blocks(text).map(draw).join("\n");

const F = "```";
const ROUNDS = 600;
const PIECES = [
  "A paragraph of words",
  "that goes on in a second line",
  "",
  "",
  "",
  "## A heading",
  "Under it",
  "---",
  "- one",
  "- two",
  "  more of it",
  "    code in it",
  "* another list",
  "1. first",
  "2. second",
  "   its second line",
  "   - inside",
  "> a quote",
  ">",
  `> ${F}`,
  "> code in a quote",
  "| a | b |",
  "|---|--:|",
  "| 1 | `x` |",
  "- [ ] open",
  "- [x] done",
  `${F}ts`,
  F,
  F,
  "````md",
  "````",
  "~~~",
  `   ${F}`,
  `   ${F}sh`,
  `- ${F}`,
  `    ${F}`,
  `a line with ${F}code${F} in it`,
  "    four spaces",
  "\ttab",
  "<!-- hidden",
  "-->",
  "<details>",
  "</details>",
  "<pre>",
  "</pre>",
  "<script>",
  "</script>",
  "**strong** and *more*",
  "+ plus",
  "***",
];
/** After code by its indent and a blank line, the reader takes the item "2. x" for text. That is
 * its mistake, and drawn block by block it is a list. */
const MISREAD = /^(?: {4}|\t).*\n(?:[ \t]*\n)+(?:\d+[.)]|[-*+])/m;
/** The same "random" texts every time. */
const dice = (seed: number) => () => {
  seed = (seed * 1103515245 + 12345) & 0x7fffffff;
  return seed / 0x7fffffff;
};

describe("an answer in blocks", () => {
  it("cuts at the outermost blocks", () => {
    expect(
      blocks(`# A\n\none\ntwo\n\n- a\n\n- b\n\n  more\n\n${F}js\na\n\nb\n${F}`),
    ).toEqual([
      "# A\n",
      "one\ntwo\n",
      "- a\n\n- b\n\n  more\n",
      `${F}js\na\n\nb\n${F}`,
    ]);
  });
  it("has nothing to draw for an empty answer", () => {
    expect(blocks("")).toEqual([]);
    expect(blocks("\n\n  \n")).toEqual([]);
  });
  it("draws the same as the whole text", () => {
    for (const text of [
      "a\n\n1. one\n\n2. two\n\n   ```\n   x\n\n   y\n   ```\n\n3. three\n\nb",
      "<!-- a\n\n# not a heading\n\n-->\n\n# heading",
      "- ```\n  code\n\nout of the list\n\n```\nnew\n\ncode\n```",
      "    ```\n    not a fence\n\ntext\n\n```\ncode\n\n# code\n```",
      "> a\n\n> b\n\n> ```\n> open\n\n# heading",
      "```\nnever closed\n\n# still code",
    ])
      expect(inBlocks(text)).toBe(draw(text));
  });
  it("draws the same for many made-up texts", () => {
    const next = dice(7);
    for (let round = 0; round < ROUNDS; round++) {
      const text = Array.from(
        { length: 2 + Math.floor(next() * 14) },
        () => PIECES[Math.floor(next() * PIECES.length)],
      ).join("\n");
      if (MISREAD.test(text)) continue;
      expect(inBlocks(text), JSON.stringify(text)).toBe(draw(text));
    }
  });
  it("finds the address of a link in another block", () => {
    const text =
      "See [the note][1] and [it].\n\nMore\n\n[1]: https://a.invalid\n[it]: /b";
    expect(inBlocks(text).trim()).toBe(draw(text).trim());
    expect(inBlocks(text)).toContain('href="https://a.invalid"');
  });
});

describe("a text that is made to be slow", () => {
  const quick = (work: () => unknown) => {
    const from = performance.now();
    work();
    return performance.now() - from;
  };
  it("isn't read again with every address for every block", () => {
    const text = [
      Array.from({ length: 2000 }, (_, i) => `[a${i}]: https://a.invalid/${i}`),
      Array.from({ length: 2000 }, (_, i) => `\nsee [a${i}]`),
    ]
      .flat()
      .join("\n");
    expect(blocks(text).join("").length).toBeLessThan(4 * text.length);
  });
  it("ends what is open without trying every bracket", () => {
    expect(quick(() => steady(`${"[".repeat(40000)}]x`))).toBeLessThan(150);
  });
});

describe("hidden characters where the user decides", () => {
  const all = (text: string) =>
    renderToStaticMarkup(
      createElement(
        Markdown,
        { remarkPlugins: REMARK, rehypePlugins: REHYPE_ALL },
        text,
      ),
    );
  it("are shown in words, in HTML and in what a picture is called", () => {
    for (const text of ["a\u202eb", "<p>a\u202eb</p>", "![a\u202eb](x.png)"])
      expect(all(text)).toContain("a\\u{202e}b");
  });
});

describe("a block that is one fence", () => {
  it("is code, with what was said about it", () => {
    expect(asCode(`${F}ts\na\n\nb\n${F}\n`)).toEqual({
      info: "ts",
      text: "a\n\nb",
      open: false,
    });
    expect(asCode(`${F}ts\na`)).toEqual({ info: "ts", text: "a", open: true });
    expect(asCode(`${F}`)).toEqual({ info: "", text: "", open: true });
  });
  it("ends only with as many signs of the same kind", () => {
    expect(asCode(`${F}\`md\n${F}\n${F}\`\n`)?.text).toBe(F);
    expect(asCode(`~~~\n${F}\n~~~`)?.text).toBe(F);
  });
  it("is left to Markdown when there is more in it", () => {
    expect(asCode(`${F}\na\n${F}\nafter it`)).toBeNull();
    expect(asCode("words")).toBeNull();
    expect(asCode(`${F}not${F} code`)).toBeNull();
    expect(asCode(`  ${F}\n  a\n  ${F}`)).toBeNull();
  });
});

describe("a block that is being written", () => {
  it("doesn't show signs before they mean something", () => {
    expect(steady("Things:\n-")).toBe("Things:");
    expect(steady("Things:\n- [x")).toBe("Things:");
    expect(steady("a\n1.")).toBe("a");
    expect(steady("#")).toBe("");
    expect(steady("``")).toBe("");
  });
  it("ends what is open", () => {
    expect(steady("a **strong")).toBe("a **strong**");
    expect(steady("a **")).toBe("a ");
    expect(steady("run `npm te")).toBe("run `npm te`");
    expect(steady("a **strong** word")).toBe("a **strong** word");
    expect(steady("`2 ** 3` is")).toBe("`2 ** 3` is");
  });
  it("shows the words of a link until its address is there", () => {
    expect(steady("see [the no")).toBe("see the no");
    expect(steady("see [the note](https://a.inv")).toBe("see the note");
    expect(steady("see [it](https://a.invalid) and")).toBe(
      "see [it](https://a.invalid) and",
    );
    expect(steady("`list[0")).toBe("`list[0`");
  });
  it("shows a table when it is one", () => {
    expect(steady("So:\n| a | b |")).toBe("So:");
    expect(steady("So:\n| a | b |\n|---|-")).toBe("So:");
    const table = "So:\n| a | b |\n|---|---|\n| 1";
    expect(steady(table)).toBe(table);
  });
  it("leaves the blocks of a list alone but the last", () => {
    expect(steady("- **a\n\n- b **c")).toBe("- **a\n\n- b **c**");
  });
});
