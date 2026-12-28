import { useId } from "react";
import { AlertTriangle, Plus } from "lucide-react";
import { runTitle, sessionKey, runKey, type Need } from "./attention";
import { useNewLook } from "./look";
import { runDot, runStatus } from "./Runs";
import { age, rowWords, type RowWords, type Sign } from "./sessionWords";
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
}) {
  const isNew = useNewLook();
  const newsOf = (key: string) =>
    needs.find((need) => need.key === key)?.kind ?? null;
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
      {!hits &&
        sessions.map((item) => (
          <Row
            key={item.id}
            title={item.title}
            tip={`${item.title} — ${agentName(item.player)}`}
            dot={item.status}
            words={rowWords(
              item.id === sessionId ? status : item.status,
              agentName(item.player),
              newsOf(sessionKey(item.id)),
            )}
            updated={item.updated}
            selected={shown && item.id === sessionId}
            open={() => openSession(item.id)}
          />
        ))}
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
    </div>
  );
}
