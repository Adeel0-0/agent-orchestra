import {
  memo,
  useEffect,
  useMemo,
  useRef,
  type CSSProperties,
  type RefObject,
} from "react";
import { ChevronRight } from "lucide-react";
import { diffRows, pieces, type DiffRow, type Range } from "./diffRows";
import type { FileDiff } from "./timeline";

/** A tab is this wide in the lines (`tab-size` in look.css). */
const TAB = 4,
  /** A line indented further than this still wraps under its own start, but no deeper. */
  DEEPEST = 40,
  /** With more lines than this, those out of view are not laid out. */
  LONG = 3000;

/** The text of a line. A long one wraps under its own indent. */
function Code({
  text,
  path,
  mark,
}: {
  text: string;
  path: string;
  mark?: Range;
}) {
  const lead = /^[ \t]*/.exec(text)![0],
    indent = [...lead].reduce(
      (at, char) => (char === "\t" ? at + TAB - (at % TAB) : at + 1),
      0,
    );
  return (
    <span
      className="diff-code"
      style={{ "--indent": Math.min(indent, DEEPEST) } as CSSProperties}
    >
      {lead && <span className="diff-indent">{lead}</span>}
      {pieces(text, path, mark).map((piece, index) => {
        const shown = index ? piece.text : piece.text.slice(lead.length),
          Tag = piece.marked ? "mark" : piece.kind ? "span" : null;
        return Tag ? (
          <Tag key={index} className={piece.kind && `code-${piece.kind}`}>
            {shown}
          </Tag>
        ) : (
          shown
        );
      })}
    </span>
  );
}

const SIGNS = { added: "+", removed: "−", same: "" };
const plural = (count: number, word: string) =>
  `${count} ${word}${count === 1 ? "" : "s"}`;

function Line({ row, path }: { row: DiffRow; path: string }) {
  if (row.kind === "hole")
    return (
      <div className="diff-hole">
        <span>{plural(row.count, "unchanged line")}</span>
      </div>
    );
  if (row.kind === "note")
    return <div className="diff-hole note">{row.text}</div>;
  return (
    <div className={`diff-line ${row.kind}`} data-line={row.line}>
      <span className="diff-sign">{SIGNS[row.kind]}</span>
      <Code
        text={row.text}
        path={path}
        mark={"mark" in row ? row.mark : undefined}
      />
    </div>
  );
}

/** All lines of a file. They are drawn again only when they changed. */
export const DiffLines = memo(function DiffLines({ file }: { file: FileDiff }) {
  const rows = useMemo(() => diffRows(file.lines), [file.lines]);
  return (
    <pre
      aria-label={`Diff for ${file.path}`}
      style={{ "--rows": rows.length } as CSSProperties}
    >
      {rows.map((row, index) => (
        <Line key={index} row={row} path={file.path} />
      ))}
    </pre>
  );
});

/** Every changed file below the other, each under its own name. */
export function DiffFiles({
  files,
  untracked,
  selected,
  onSelect,
  isFolded,
  onFold,
  scroller,
  restoring,
}: {
  files: readonly FileDiff[];
  untracked: readonly string[];
  /** The file at the top, which the old look shows alone. */
  selected: string;
  onSelect: (path: string) => void;
  isFolded: (path: string) => boolean;
  onFold: (path: string, folded: boolean) => void;
  scroller: RefObject<HTMLDivElement | null>;
  /** The page puts the user back where they were. */
  restoring: boolean;
}) {
  const sections = useRef(new Map<string, HTMLElement>());
  const start = useRef({ selected, restoring });
  function show(path: string) {
    onFold(path, false);
    const box = scroller.current,
      section = sections.current.get(path);
    if (box && section)
      box.scrollTop +=
        section.getBoundingClientRect().top - box.getBoundingClientRect().top;
    onSelect(path);
  }
  useEffect(() => {
    // Coming from the old look, or back to it, the same file is in view.
    const { selected: path, restoring: later } = start.current;
    if (!later && path && path !== files[0]?.path) show(path);
    // Only when the list appears.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  function look() {
    const top = scroller.current!.getBoundingClientRect().top;
    const at = files
      .filter((file) => {
        const section = sections.current.get(file.path);
        return section && section.getBoundingClientRect().top <= top + 1;
      })
      .at(-1);
    if (at && at.path !== selected) onSelect(at.path);
  }
  return (
    <div
      className="diff-view all"
      ref={scroller}
      data-file={selected}
      data-long={files.reduce((sum, file) => sum + file.lines.length, 0) > LONG}
      tabIndex={0}
      role="region"
      aria-label="Changed files"
      onScroll={look}
    >
      {files.map((file) => {
        const open = !isFolded(file.path),
          cut = file.path.lastIndexOf("/") + 1;
        return (
          <section
            key={file.path}
            className="diff-file"
            ref={(element) => {
              if (element) sections.current.set(file.path, element);
              else sections.current.delete(file.path);
            }}
          >
            <header>
              <button
                className="file-item"
                title={file.path}
                onClick={() => show(file.path)}
              >
                <span className="file-folder">{file.path.slice(0, cut)}</span>
                <b>{file.path.slice(cut)}</b>
              </button>
              <button
                className="file-fold"
                aria-expanded={open}
                aria-label={`Lines of ${file.path}`}
                onClick={() => onFold(file.path, open)}
              >
                <ChevronRight size={14} aria-hidden="true" />
              </button>
              <span className="counts">
                <span className="add-count">+{file.added}</span>{" "}
                <span className="remove-count">−{file.removed}</span>
              </span>
            </header>
            {open && <DiffLines file={file} />}
          </section>
        );
      })}
      {untracked.map((path) => (
        <div className="untracked-file" key={path}>
          <span>{path}</span>
          <small>New file</small>
        </div>
      ))}
    </div>
  );
}
