import { useId, useRef, useState } from "react";
import { AlertTriangle, ChevronRight, Plus } from "lucide-react";
import { runTitle, sessionKey, runKey, type Need } from "./attention";
import { useNewLook } from "./look";
import { RenameField } from "./RenameField";
import { RowMenu } from "./RowMenu";
import { runDot, runStatus } from "./Runs";
import { age, rowWords, type RowWords, type Sign } from "./sessionWords";
import { noArchive, noDelete } from "./tidy";
import type { Run, SearchHit, Session } from "./types";

export function SignMark({ sign }: { sign?: Sign }) {
  if (!sign) return null;
  return sign === "fault" ? (
    <AlertTriangle size={14} aria-hidden="true" />
  ) : (
    <i className={sign === "pen" ? "pen" : "end-bar"} aria-hidden="true" />
  );
}

/** One session or run. In the new look it says what is going on in it. */
function Row({
  title,
  tip,
  dot,
  words,
  updated,
  selected,
  open,
}: {
  title: string;
  tip: string;
  dot: string;
  words: RowWords | null;
  updated: number;
  selected: boolean;
  open: () => void;
}) {
  const isNew = useNewLook(),
    stateId = useId();
  const live = isNew && words?.live;
  return (
    <button
      className={`session-item ${selected ? "selected" : ""} ${live ? "live" : ""}`}
      aria-current={selected ? "true" : undefined}
      aria-label={isNew ? title : undefined}
      aria-describedby={isNew ? stateId : undefined}
      onClick={open}
      title={tip}
    >
      {!isNew && <span className={`status-dot ${dot}`} />}
      <span className="row-title">{title}</span>
      {isNew && (
        <span
          id={stateId}
          className={`row-state ${words?.strong ? "strong" : ""} ${words?.sign === "fault" ? "fault" : ""}`}
        >
          <SignMark sign={words?.sign} />
          <span>{words?.text ?? age(updated, Date.now() / 1000)}</span>
        </span>
      )}
    </button>
  );
}

/** What can be done with a session in the list. */
export type SessionActions = {
  rename: (session: Session, title: string) => void;
  archive: (session: Session, archived: boolean) => void;
  /** Asks first. */
  remove: (session: Session) => void;
};

/** A session's row with its menu. In the old look it is only the row. */
function SessionRow({
  item,
  runs,
  actions,
  ...row
}: Omit<Parameters<typeof Row>[0], "title" | "dot" | "updated"> & {
  item: Session;
  runs: readonly Run[];
  actions: SessionActions;
}) {
  const isNew = useNewLook(),
    [renaming, setRenaming] = useState(false),
    place = useRef<HTMLDivElement>(null);
  const shown = (
    <Row title={item.title} dot={item.status} updated={item.updated} {...row} />
  );
  if (!isNew) return shown;
  if (renaming)
    return (
      <RenameField
        title={item.title}
        save={(title) => actions.rename(item, title)}
        done={(back) => {
          setRenaming(false);
          if (back)
            requestAnimationFrame(() =>
              place.current?.querySelector("button")?.focus(),
            );
        }}
      />
    );
  return (
    <div ref={place}>
      <RowMenu
        label={item.title}
        actions={[
          { name: "Rename", act: () => setRenaming(true) },
          item.archived
            ? {
                name: "Back to the list",
                act: () => actions.archive(item, false),
              }
            : {
                name: "Archive",
                about: "Out of the list. Nothing is deleted.",
                not: noArchive(item, runs),
                act: () => actions.archive(item, true),
              },
          {
            name: "Delete…",
            not: noDelete(item, runs),
            danger: true,
            act: () => actions.remove(item),
          },
        ]}
      >
        {shown}
      </RowMenu>
    </div>
  );
}

const runWords = (run: Run, news: string | null): RowWords | null => {
  const text = runStatus[run.status] ?? run.status;
  if (run.status === "running" || run.status === "keeping")
    return { live: true, sign: "pen", text };
  if (news === "finished")
    return { live: true, strong: true, sign: "end", text };
  if (news === "failed") return { live: true, sign: "fault", text };
  return run.status === "done" ? null : { live: false, text };
};

/** The sessions and runs of the open project. */
export function SessionList({
  sessions,
  sessionId,
  status,
  shown,
  runs,
  runView,
  needs,
  agentName,
  search,
  hits,
  partial,
  onSearch,
  openSession,
  openHit,
  openRun,
  newSession,
  newRun,
  actions,
}: {
  sessions: readonly Session[];
  sessionId: string | null;
  /** What the open session is doing, which its events tell first. */
  status: string;
  /** The open session can be seen, and no page stands over it. */
  shown: boolean;
  runs: readonly Run[];
  runView: string | null;
  needs: readonly Need[];
  agentName: (id: string) => string;
  search: string;
  hits: readonly SearchHit[] | null;
  /** The search stopped before it had read everything. */
  partial: boolean;
  onSearch: (text: string) => void;
  openSession: (id: string) => void;
  openHit: (id: string) => void;
  openRun: (id: string) => void;
  newSession: () => void;
  newRun: () => void;
  actions: SessionActions;
}) {
  const isNew = useNewLook(),
    archived = sessions.filter((item) => item.archived),
    // An archived session that is open can be seen in the list.
    openedOne = archived.some((item) => item.id === sessionId),
    [unfolded, setUnfolded] = useState(false),
    showArchived = unfolded || openedOne;
  const newsOf = (key: string) =>
    needs.find((need) => need.key === key)?.kind ?? null;
  const row = (item: Session) => (
    <SessionRow
      key={item.id}
      item={item}
      runs={runs}
      actions={actions}
      tip={`${item.title} — ${agentName(item.player)}`}
      words={rowWords(
        item.id === sessionId ? status : item.status,
        agentName(item.player),
        newsOf(sessionKey(item.id)),
      )}
      selected={shown && item.id === sessionId}
      open={() => openSession(item.id)}
    />
  );
  return (
    <div className="session-list">
      {sessions.length > 0 && (
        <input
          className="session-search"
          aria-label="Search sessions"
          placeholder={isNew ? "Search inside sessions" : "Search sessions"}
          value={search}
          onChange={(event) => onSearch(event.target.value)}
        />
      )}
      {hits &&
        (hits.length === 0 ? (
          <p className="rail-empty">
            {partial
              ? "No match in the sessions searched so far. Try more specific words."
              : "No sessions match."}
          </p>
        ) : (
          hits.map((hit) => (
            <button
              key={hit.session_id}
              className={`session-item search-hit ${hit.session_id === sessionId ? "selected" : ""}`}
              onClick={() => openHit(hit.session_id)}
            >
              <span>{hit.title}</span>
              {hit.where !== "title" && (
                <small>
                  {hit.where === "prompt" ? "You: " : "Agent: "}
                  {hit.snippet}
                </small>
              )}
            </button>
          ))
        ))}
      {!hits && sessions.filter((item) => !item.archived).map(row)}
      {!isNew && (
        <button className="new-session-inline" onClick={newSession}>
          <Plus size={14} />
          New session
        </button>
      )}
      {runs.length > 0 && <p className="run-heading">Runs</p>}
      {runs.map((run) => (
        <Row
          key={run.id}
          title={runTitle(run)}
          tip={run.state.prompt}
          dot={runDot(run.status)}
          words={runWords(run, newsOf(runKey(run.id)))}
          updated={run.updated}
          selected={run.id === runView}
          open={() => openRun(run.id)}
        />
      ))}
      {!isNew && (
        <button className="new-session-inline" onClick={newRun}>
          <Plus size={14} />
          New run
        </button>
      )}
      {!hits && archived.length > 0 && (
        <div className="archived">
          <button
            className="archived-fold"
            aria-expanded={showArchived}
            onClick={() => setUnfolded(!showArchived)}
          >
            <ChevronRight size={14} aria-hidden="true" />
            Archived <span>{archived.length}</span>
          </button>
          {showArchived && archived.map(row)}
        </div>
      )}
    </div>
  );
}
