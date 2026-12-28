import { type ReactNode, useEffect, useRef, useState } from "react";
import { FileDiff, ChevronRight, RefreshCw, X } from "lucide-react";
import { DiffFiles } from "./DiffFiles";
import { useNewLook } from "./look";
import type { FileDiff as ChangedFile } from "./timeline";
import type { DiffResult } from "./types";
/** Loading, failed, finished and really empty are different things. */
function emptyText(
  diff: DiffResult | null,
  error: string,
  status: string | null,
): { title: string; text?: string; retry?: boolean } {
  if (status === null)
    return {
      title: "No session open",
      text: "Changes appear here when an agent works in this project.",
    };
  if (status === "merged")
    return { title: "Merged", text: "The separate copy was removed." };
  if (status === "discarded")
    return { title: "Discarded", text: "The separate copy was deleted." };
  if (!diff)
    return error
      ? { title: "Couldn’t read the changes", text: error, retry: true }
      : { title: "Reading changes…" };
  if (diff.base_commit === null)
    return {
      title: "Nothing to compare with",
      text: "This folder had no Git commit when the session began.",
    };
  return { title: "No changes since this session began" };
}

export function DiffPane({
  diff,
  files,
  session,
  error,
  status,
  isolated,
  refresh,
  close,
  restore,
  behind = false,
  children,
}: {
  diff: DiffResult | null;
  /** The files in `diff`. */
  files: readonly ChangedFile[];
  session: string | null;
  /** Why the last request failed, if it did. */
  error: string;
  /** The session's status, or null without a session. */
  status: string | null;
  isolated: boolean;
  refresh: () => void;
  close: () => void;
  /** The file and place the user was reading, when they come back. */
  restore: { file: string; diffTop: number } | null;
  /** An open drawer lies over it. */
  behind?: boolean;
  children?: ReactNode;
}) {
  const isNew = useNewLook();
  const [chosen, setChosen] = useState(""),
    // By session and path, so that a file is still folded when the user comes back.
    [folded, setFolded] = useState<ReadonlySet<string>>(new Set());
  const foldKey = (path: string) => `${session} ${path}`;
  const selected = files.find((file) => file.path === chosen) ?? files[0];
  const lines = useRef<HTMLDivElement>(null),
    restored = useRef<object | null>(null);
  useEffect(() => {
    if (!restore || restored.current === restore) return;
    if (!files.some((file) => file.path === restore.file)) return;
    if (selected?.path !== restore.file) {
      setChosen(restore.file);
      return;
    }
    restored.current = restore;
    if (lines.current) lines.current.scrollTop = restore.diffTop;
  }, [files, restore, selected?.path]);
  const empty = emptyText(diff, error, status);
  return (
    <aside className="changes" aria-label="Changes" inert={behind}>
      <div className="pane-heading">
        <FileDiff size={16} />
        <h2>Changes</h2>
        <span className="count">
          {files.length + (diff?.untracked.length ?? 0)}
        </span>
        <button
          className="icon-button"
          aria-label="Refresh changes"
          onClick={refresh}
        >
          <RefreshCw size={14} />
        </button>
        <button
          className="icon-button compact-only"
          aria-label="Close changes"
          onClick={close}
        >
          <X size={15} />
        </button>
      </div>
      {children}
      {diff && error && (
        <p className="pane-note stale" role="alert">
          These changes may be out of date. {error}{" "}
          <button className="link-button" onClick={refresh}>
            Try again
          </button>
        </p>
      )}
      {files.length === 0 && !diff?.untracked.length ? (
        <div className="changes-empty">
          <FileDiff size={28} />
          <strong>{empty.title}</strong>
          {empty.text && <p>{empty.text}</p>}
          {empty.retry && (
            <button className="button" onClick={refresh}>
              Try again
            </button>
          )}
        </div>
      ) : isNew ? (
        <DiffFiles
          // Not the bare id: the review bar beside it has that key.
          key={`files ${session}`}
          files={files}
          untracked={diff?.untracked ?? []}
          selected={selected?.path ?? ""}
          onSelect={setChosen}
          isFolded={(path) => folded.has(foldKey(path))}
          onFold={(path, fold) =>
            setFolded((now) => {
              const next = new Set(now);
              if (fold) next.add(foldKey(path));
              else next.delete(foldKey(path));
              return next;
            })
          }
          scroller={lines}
          restoring={
            restore !== null &&
            restored.current !== restore &&
            files.some((file) => file.path === restore.file)
          }
        />
      ) : (
        <>
          <div className="file-list">
            {files.map((file) => (
              <button
                key={file.path}
                className={`file-item ${selected === file ? "selected" : ""}`}
                onClick={() => setChosen(file.path)}
              >
                <ChevronRight size={13} />
                <span>{file.path}</span>
                <span className="add-count">+{file.added}</span>
                <span className="remove-count">−{file.removed}</span>
              </button>
            ))}
            {diff?.untracked.map((path) => (
              <div className="untracked-file" key={path}>
                <FileDiff size={14} />
                <span>{path}</span>
                <small>New file</small>
              </div>
            ))}
          </div>
          {selected && (
            <div className="diff-view" ref={lines} data-file={selected.path}>
              <div className="diff-file-title">{selected.path}</div>
              <pre aria-label={`Diff for ${selected.path}`}>
                {selected.lines
                  .filter((line) => !line.startsWith("diff --git "))
                  .map((line, index) => (
                    <div
                      key={index}
                      className={`diff-line ${line.startsWith("+") && !line.startsWith("+++") ? "added" : line.startsWith("-") && !line.startsWith("---") ? "removed" : line.startsWith("@@") ? "hunk" : ""}`}
                    >
                      {line || " "}
                    </div>
                  ))}
              </pre>
            </div>
          )}
        </>
      )}
      {diff?.truncated && (
        <p className="pane-note">
          Large diff truncated. Inspect the remaining changes in your Git
          client.
        </p>
      )}
      <footer className={`changes-footer ${isolated ? "own" : ""}`}>
        {isolated
          ? "Changes in this session’s own copy"
          : "All changes in the project folder since this session began, also those of other sessions and your own"}
      </footer>
    </aside>
  );
}
