import { memo, useMemo, useRef, useState } from "react";
import { Check } from "lucide-react";
import Markdown, { type Components } from "react-markdown";
import { asCode, blocks, steady } from "./blocks";
import { colored, coloredLength, languageOf } from "./code";
import { CopyButton } from "./CopyButton";
import { useNewLook } from "./look";
import { REHYPE, REHYPE_ALL, REMARK } from "./reading";
import { visible } from "./tools";

/** A line with more characters than this may not fit, and can be wrapped. */
const LONG_LINE = /[^\n]{73}/;

/** Code, with its language, its colours and a way to copy it. Hidden characters are shown, and
 * copied as they are shown: what runs is what the user saw. */
const Code = memo(function Code({
  info,
  text: written,
  open = false,
}: {
  info: string;
  text: string;
  /** It is still being written. */
  open?: boolean;
}) {
  const isNew = useNewLook(),
    [wraps, setWraps] = useState(false),
    box = useRef<HTMLElement>(null);
  const text = useMemo(() => visible(written), [written]),
    language = languageOf(info),
    until = isNew ? coloredLength(text, open) : 0,
    start = text.slice(0, until);
  // The same elements as long as the colours are the same: a long code has thousands of them.
  const painted = useMemo(
    () =>
      colored(start, languageOf(info))?.map((piece, index) =>
        piece.kind ? (
          <span key={index} className={`code-${piece.kind}`}>
            {piece.text}
          </span>
        ) : (
          piece.text
        ),
      ) ?? start,
    [start, info],
  );
  const code = (
    <code ref={box}>
      {/* By itself while more comes, so that only the last lines are laid out again. */}
      <span className={until < text.length ? "code-done" : undefined}>
        {painted}
      </span>
      {text.slice(until)}
    </code>
  );
  if (!isNew) return <pre>{code}</pre>;
  const isLong = LONG_LINE.test(text);
  return (
    <div className="code-block">
      <div className="code-head">
        <span className="code-language">{language.name || "Text"}</span>
        {isLong && (
          <button
            type="button"
            className="quiet-button"
            aria-pressed={wraps}
            onClick={() => setWraps(!wraps)}
          >
            Wrap lines
          </button>
        )}
        <CopyButton
          label="Copy code"
          text={() => text}
          shown={() => box.current}
        />
      </div>
      <pre data-wraps={wraps}>{code}</pre>
    </div>
  );
});

type Node = {
  value?: string;
  properties?: { className?: unknown };
  children?: Node[];
};
const LANGUAGE = "language-";

/** Links leave the page alone: they open in a new tab, or the browser. A picture is only its
 * description, because the page loads nothing from elsewhere. */
const PARTS: Components = {
  a: ({ href, children }) => (
    <a href={href} target="_blank" rel="noreferrer">
      {children}
    </a>
  ),
  img: ({ alt }) => <>{alt}</>,
  // Code in a list or a quote; the blocks by themselves never come here.
  pre: ({ node }) => {
    const code = (node as Node | undefined)?.children?.[0],
      names = code?.properties?.className,
      language = (Array.isArray(names) ? names.map(String) : []).find((name) =>
        name.startsWith(LANGUAGE),
      );
    return (
      <Code
        info={language?.slice(LANGUAGE.length) ?? ""}
        text={(code?.children?.[0]?.value ?? "").replace(/\n$/, "")}
      />
    );
  },
  table: ({ children }) => (
    <div className="table-scroll">
      <table>{children}</table>
    </div>
  ),
  // A list of what is done, by the agent: nothing to click.
  input: ({ checked }) => (
    <span
      className="task-box"
      role="img"
      aria-label={checked ? "Done:" : "Not done:"}
    >
      {checked && <Check size={12} strokeWidth={2.5} aria-hidden="true" />}
    </span>
  ),
};

const Block = memo(function Block({
  text,
  live,
  showAll,
}: {
  text: string;
  live: boolean;
  showAll: boolean;
}) {
  const code = asCode(text);
  if (code)
    return <Code info={code.info} text={code.text} open={live && code.open} />;
  return (
    <Markdown
      components={PARTS}
      remarkPlugins={REMARK}
      rehypePlugins={showAll ? REHYPE_ALL : REHYPE}
    >
      {live ? steady(text) : text}
    </Markdown>
  );
});

/** What an agent or the user wrote, as Markdown. While it is being written only its last block
 * is read again, and when it is finished nothing is. */
export const Words = memo(function Words({
  text,
  live = false,
  showAll = false,
}: {
  text: string;
  /** More of it may come. */
  live?: boolean;
  /** Hidden characters are shown in all of it, not only in code. */
  showAll?: boolean;
}) {
  const all = blocks(text);
  return all.map((block, index) => (
    <Block
      key={index}
      text={block}
      live={live && index === all.length - 1}
      showAll={showAll}
    />
  ));
});
