import { useRef, useState } from "react";
import { AlertTriangle, ShieldCheck } from "lucide-react";
import type { Api } from "./api";
import { describeApproval } from "./approval";
import type { Entry } from "./timeline";
import { visible } from "./tools";

/** Nobody reads a request faster than this, so a key that comes sooner was meant for
 * something else. */
const READ_MS = 300;
const content = (input: unknown) => JSON.stringify(input, null, 2) ?? "";
export function Approval({
  row,
  player,
  agent,
  api,
  sid,
  onError,
  onAnswered,
}: {
  row: Entry;
  /** Who asks: the id, and the name to show. */
  player: string;
  agent: string;
  api: Api;
  sid: string;
  onError: (message: string) => void;
  onAnswered?: (allow: boolean, record: string, byKey: boolean) => void;
}) {
  const shownAt = useRef(Date.now());
  const [pending, setPending] = useState(false),
    [answered, setAnswered] = useState<boolean | null>(null);
  const ask = describeApproval(player, agent, row.name ?? "", row.input);
  async function answer(allow: boolean, byKey = false) {
    if (pending) return;
    setPending(true);
    try {
      await api.request(
        `/api/sessions/${sid}/permissions/${encodeURIComponent(row.id!)}`,
        "POST",
        { allow },
      );
      setAnswered(allow);
      onAnswered?.(allow, ask.record, byKey);
    } catch (error) {
      onError(
        `Couldn’t send your answer. ${error instanceof Error ? error.message : String(error)}`,
      );
    } finally {
      setPending(false);
    }
  }
  const done = row.answered || answered !== null,
    allowed = row.allow ?? answered;
  const raw = (
    <details className="approval-raw">
      <summary>Show raw request</summary>
      <pre>{visible(content(row.input))}</pre>
    </details>
  );
  if (done)
    return (
      <section className="approval answered" aria-label="Action approval">
        <p>
          <ShieldCheck size={15} />
          <span>
            {allowed === true
              ? "You allowed: "
              : allowed === false
                ? "You denied: "
                : "Not answered, the turn ended: "}
            <code>{ask.record}</code>
          </span>
        </p>
        {raw}
      </section>
    );
  return (
    <section
      className="approval"
      aria-label="Action approval"
      tabIndex={-1}
      onKeyDown={(event) => {
        const key = event.key.toLowerCase();
        if (event.ctrlKey || event.metaKey || event.altKey || event.repeat)
          return;
        if (key !== "a" && key !== "d") return;
        event.preventDefault();
        // Too soon for anyone to have read it, or more than one known action: no quick yes.
        if (Date.now() - shownAt.current < READ_MS) return;
        if (key === "d" || ask.quick) void answer(key === "a", true);
      }}
    >
      <div className="approval-heading">
        <ShieldCheck size={18} />
        <strong className="may-mark">{ask.title}</strong>
      </div>
      {ask.command !== null && (
        <Lines text={ask.command} className="command" label="Command" />
      )}
      {ask.files.map((file) => (
        <p key={file} className="approval-file">
          <code>{file}</code>
        </p>
      ))}
      {ask.before !== null && (
        <Lines text={ask.before} className="change removed" label="Before" />
      )}
      {ask.after !== null && (
        <Lines text={ask.after} className="change added" label="After" />
      )}
      {ask.warnings.map((warning) => (
        <p key={warning} className="approval-warning">
          <AlertTriangle size={14} />
          <strong>{warning}</strong>
        </p>
      ))}
      <div className="approval-facts">
        {ask.facts.map(([name, value]) => (
          <p key={name} className="approval-fact">
            <span>{name}</span> <code>{value}</code>
          </p>
        ))}
        {row.text && (
          <p className="approval-fact">
            <span>{agent} says:</span> <span>{visible(row.text)}</span>
          </p>
        )}
      </div>
      <div className="approval-actions">
        <button
          className="button primary"
          disabled={pending}
          aria-keyshortcuts={ask.quick ? "A" : undefined}
          onClick={() => answer(true)}
        >
          {ask.allow}
          {ask.quick && <kbd aria-hidden="true">A</kbd>}
        </button>
        <button
          className="button"
          disabled={pending}
          aria-keyshortcuts="D"
          onClick={() => answer(false)}
        >
          Deny
          <kbd aria-hidden="true">D</kbd>
        </button>
        {ask.scope && <span>{ask.scope}</span>}
      </div>
      {raw}
    </section>
  );
}
/** Text to approve. A long one says how long it is, so that no part goes unnoticed. */
function Lines({
  text,
  className,
  label,
}: {
  text: string;
  className?: string;
  label: string;
}) {
  const count = text.split("\n").length;
  return (
    <>
      {count > 1 && (
        <p className="approval-count">
          {label}, {count} lines
        </p>
      )}
      <pre className={className} aria-label={label}>
        {text || " "}
      </pre>
    </>
  );
}
