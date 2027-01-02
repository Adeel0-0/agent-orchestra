import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { AlertTriangle, Check, CircleAlert, X } from "lucide-react";
import type { Api } from "./api";
import { Approval } from "./ApprovalCard";
import type { Need, NeedKind } from "./attention";
import { useSessionEvents } from "./hooks";
import { useNewLook } from "./look";
import { timeline } from "./timeline";

const WORDS: Record<NeedKind, string> = {
  approval: "needs approval",
  blocked: "is blocked",
  failed: "failed",
  finished: "finished",
};
export const needWords = (need: Need) => `${need.title} ${WORDS[need.kind]}`;
const Mark = ({ kind }: { kind: NeedKind }) =>
  kind === "approval" ? (
    <CircleAlert size={14} />
  ) : kind === "finished" ? (
    <Check size={14} />
  ) : (
    <AlertTriangle size={14} />
  );

/** Everything that waits for the user, in all projects. While the sidebar is in use (`held`)
 * no line comes, goes or moves, so a click never hits another session; the line at the foot
 * tells what is new meanwhile. */
export function NeedsList({
  needs,
  held,
  projectName,
  agentName,
  open,
}: {
  needs: readonly Need[];
  held: boolean;
  projectName: (id: string) => string;
  agentName: (id: string) => string;
  open: (need: Need) => void;
}) {
  const isNew = useNewLook();
  const shown = useRef<string[]>([]),
    known = useRef(new Map<string, Need>());
  for (const need of needs) known.current.set(need.key, need);
  const now = needs.map((need) => need.key);
  if (!held) shown.current = now;
  if (!shown.current.length) return null;
  return (
    <section className="needs" aria-label="Needs you">
      <h2>Needs you</h2>
      {shown.current.map((key) => {
        const need = known.current.get(key)!,
          waits = now.includes(key),
          what = waits ? WORDS[need.kind] : "settled",
          // A run has more than one agent.
          who = isNew && waits && need.player ? agentName(need.player) : "";
        return (
          <button
            key={key}
            className={`need ${need.kind} ${waits ? "" : "settled"}`}
            aria-label={`Go to ${needWords(need)}`}
            onClick={() => open(need)}
          >
            <Mark kind={need.kind} />
            <span>
              <strong>{need.title}</strong>
              <small>
                {isNew ? (
                  <>
                    <b>{who ? `${who} ${what}` : what}</b>{" "}
                    {projectName(need.projectId)}
                  </>
                ) : (
                  <>
                    {what} · {projectName(need.projectId)}
                  </>
                )}
              </small>
            </span>
          </button>
        );
      })}
    </section>
  );
}

/** One line that is always there, so nothing jumps when something new appears in it. */
export function Foot({
  needs,
  note,
  open,
  home,
  back,
  keys,
}: {
  needs: readonly Need[];
  note: string;
  open: (need: Need) => void;
  /** The keys that do something right now, and what. Only the new look shows them. */
  keys: readonly (readonly [key: string, does: string])[];
  /** The session the user came from, after a jump. */
  home: string | null;
  back: () => void;
}) {
  const isNew = useNewLook();
  const [first, ...rest] = needs;
  return (
    <section className="foot" aria-label="Next for you">
      {home !== null && (
        <button className="foot-back" onClick={back}>
          Back to {home}
          <kbd aria-hidden="true">Alt+←</kbd>
        </button>
      )}
      {note && <span className="foot-note">{note}</span>}
      {first ? (
        <button
          className={`foot-need ${first.kind}`}
          onClick={() => open(first)}
        >
          <Mark kind={first.kind} />
          <span className="may-mark">{needWords(first)}</span>
          <kbd aria-hidden="true">F8</kbd>
        </button>
      ) : (
        !note && <span className="foot-quiet">Nothing needs you</span>
      )}
      {rest.length > 0 && (
        <span className="foot-quiet">{rest.length} more</span>
      )}
      {isNew && (
        <span className="foot-keys">
          {keys.map(([key, does]) => (
            <span key={key}>
              <kbd>{key}</kbd> {does}
            </span>
          ))}
        </span>
      )}
    </section>
  );
}

/** Another session's request, opened over the conversation: the diff stays as it is, and so
 * does the open session. */
export function RequestPeek({
  api,
  need,
  player,
  agent,
  project,
  close,
  openSession,
  onError,
  onAnswered,
}: {
  api: Api;
  need: Need;
  player: string;
  agent: string;
  project: string;
  close: () => void;
  openSession: () => void;
  /** Said by the page: the panel may be closed by then. */
  onError: (message: string) => void;
  onAnswered: (allow: boolean, record: string, byKey: boolean) => void;
}) {
  const [settled, setSettled] = useState(false);
  const box = useRef<HTMLElement>(null);
  const sid = need.sessionId!;
  const { events, connection } = useSessionEvents(api, sid, () => undefined);
  const row = timeline(events).find(
    (entry) => entry.kind === "permission" && !entry.answered,
  );
  const ready = Boolean(row),
    opened = useRef(false);
  // At once, not a moment later: by then the answer may have closed the panel and given the
  // focus back, and it would be lost with the panel.
  useLayoutEffect(() => {
    const first = !opened.current,
      at = document.activeElement;
    opened.current = true;
    // Answered elsewhere, or closing: whoever works somewhere else by now keeps the focus.
    if (!ready && !first && at && at !== document.body) return;
    // The request itself, once it is there; before that the panel, so Escape works.
    (
      box.current?.querySelector<HTMLElement>(".approval") ?? box.current
    )?.focus({ preventScroll: true });
  }, [ready]);
  // The events of a long session arrive in parts, so "nothing waits" needs a moment.
  const nothing = connection === "connected" && events.length > 0 && !row;
  useEffect(() => {
    if (!nothing) {
      setSettled(false);
      return;
    }
    const timer = setTimeout(() => setSettled(true), 800);
    return () => clearTimeout(timer);
  }, [nothing, events.length]);
  return (
    <section
      ref={box}
      className="peek"
      aria-label={`Request from ${need.title}`}
      tabIndex={-1}
    >
      <div className="peek-heading">
        <strong>{need.title}</strong>
        <span>{project}</span>
        <button className="link-button" onClick={openSession}>
          Open session
        </button>
        <button
          className="icon-button"
          aria-label="Close request"
          onClick={close}
        >
          <X size={15} />
        </button>
      </div>
      {row ? (
        <Approval
          key={row.key}
          row={row}
          player={player}
          agent={agent}
          api={api}
          sid={sid}
          onError={onError}
          onAnswered={onAnswered}
        />
      ) : (
        <p className="peek-wait" role="status">
          {settled
            ? "This request is no longer waiting."
            : connection === "reconnecting"
              ? "Connection lost. Trying again…"
              : "Loading the request…"}
        </p>
      )}
    </section>
  );
}
