import type { ReactNode } from "react";
import { ChevronDown, PanelLeft, PanelRight, Plus } from "lucide-react";
import { shortcut } from "./composer";
import { useNewLook } from "./look";
import { SignMark } from "./SessionList";
import { sessionWords } from "./sessionWords";
import type { FileDiff } from "./timeline";

const STATUS: Record<string, string> = {
  idle: "Ready",
  running: "Working",
  waiting_permission: "Approval needed",
  cancelled: "Stopped",
  interrupted: "Interrupted",
  cleanup_failed: "Needs attention",
  error: "Error",
  cancelling: "Stopping",
  merged: "Merged",
  discarded: "Discarded",
};

/** What the open session is doing. The new look names the agent, since the line with the
 * folder and the agent isn't there. */
function State({
  status,
  agent,
  began,
}: {
  status: string;
  agent: string;
  began: boolean;
}) {
  const isNew = useNewLook(),
    words = sessionWords(status, agent, began);
  return (
    <span className={`session-state ${status}`}>
      {isNew ? (
        <>
          <SignMark sign={words.sign} />
          <span>{words.text}</span>
        </>
      ) : (
        <>
          <span className={`status-dot ${status}`} />
          {STATUS[status] ?? status}
        </>
      )}
    </span>
  );
}

/** How much there is to review, on the button that shows it. */
function Amount({
  files,
  untracked,
}: {
  files: FileDiff[];
  untracked: number;
}) {
  const count = files.length + untracked,
    sum = (of: "added" | "removed") =>
      files.reduce((total, file) => total + file[of], 0);
  if (!count) return <span className="amount">Changes</span>;
  return (
    <span className="amount">
      <b>
        {count} file{count === 1 ? "" : "s"}
      </b>
      {files.length > 0 && (
        <span className="counts">
          <span className="add-count">+{sum("added")}</span>{" "}
          <span className="remove-count">−{sum("removed")}</span>
        </span>
      )}
    </span>
  );
}

/** In the new look it isn't part of the header: it works while the page behind an open drawer
 * doesn't, and comes before the list for the Tab key. */
export const RailToggle = ({ toggle }: { toggle: () => void }) => (
  <button
    className="icon-button rail-toggle"
    aria-label="Toggle projects"
    onClick={toggle}
  >
    <PanelLeft size={17} />
  </button>
);

export function WorkspaceHeader({
  project,
  title,
  session,
  files,
  untracked,
  showDiff,
  toggleRail,
  toggleDiff,
  newSession,
  page = null,
  openSettings = null,
}: {
  /** The open project's name, or null before one is open. */
  project: string | null;
  title: string | null;
  session: { status: string; agent: string; began: boolean } | null;
  files: FileDiff[];
  untracked: number;
  showDiff: boolean;
  toggleRail: () => void;
  toggleDiff: () => void;
  newSession: () => void;
  /** The title of a page that stands over the conversation; what belongs to that isn't shown. */
  page?: ReactNode;
  /** On the first run there is no list yet to open the settings from, and no title. */
  openSettings?: (() => void) | null;
}) {
  const isNew = useNewLook(),
    state = session && <State {...session} />;
  if (page || openSettings)
    return (
      <header className="workspace-header">
        {page && (
          <div className="header-context">
            <h1>{page}</h1>
          </div>
        )}
        {openSettings && (
          <div className="header-right">
            <button
              className="link-button"
              aria-label="Settings"
              onClick={openSettings}
            >
              Settings
            </button>
            <kbd aria-hidden="true">{shortcut(",").replace("+", " ")}</kbd>
          </div>
        )}
      </header>
    );
  return (
    <header className="workspace-header">
      {!isNew && <RailToggle toggle={toggleRail} />}
      <div className="header-context">
        {isNew ? (
          <>
            <strong title={title ?? undefined}>
              {title ?? "New conversation"}
            </strong>
            {state}
            {project && <span className="header-project">{project}</span>}
          </>
        ) : (
          <>
            <span>{project ?? "Your workspace"}</span>
            <ChevronDown size={12} />
            <strong>{title ?? "New conversation"}</strong>
          </>
        )}
      </div>
      <div className="header-right">
        {!isNew && state}
        <button
          className="icon-button header-new"
          aria-label="New session"
          title={`New session (${shortcut("N")})`}
          onClick={newSession}
        >
          <Plus size={18} />
        </button>
        {project !== null && (
          <button
            className={`icon-button ${showDiff ? "pressed" : ""} ${isNew ? "header-changes" : ""}`}
            aria-label="Toggle changes"
            aria-expanded={isNew ? showDiff : undefined}
            onClick={toggleDiff}
          >
            {isNew && <Amount files={files} untracked={untracked} />}
            <PanelRight size={17} />
          </button>
        )}
      </div>
    </header>
  );
}
