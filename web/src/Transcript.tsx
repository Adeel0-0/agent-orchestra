import { useEffect, useMemo, useRef, useState } from "react";
import Markdown, { type Components } from "react-markdown";
import {
  Check,
  ChevronRight,
  Terminal,
  FilePenLine,
  ShieldCheck,
  AlertTriangle,
  ArrowDown,
  LoaderCircle,
  Ban,
  FileText,
  Info,
  Search,
  Wrench,
} from "lucide-react";
import type { Api } from "./api";
import type { StreamEvent } from "./types";
import { describeApproval } from "./approval";
import { timeline, type Entry } from "./timeline";
import { describeTool, visible } from "./tools";
const ICONS = {
  read: FileText,
  edit: FilePenLine,
  command: Terminal,
  search: Search,
  other: Wrench,
};
const STATUS: Record<string, string> = {
  running: "Running",
  done: "Done",
  failed: "Failed",
  denied: "Denied by you",
  cancelled: "Stopped",
  error: "Failed",
};
const content = (input: unknown) => JSON.stringify(input, null, 2) ?? "";
function Approval({
  row,
  player,
  agent,
  api,
  sid,
  onError,
}: {
  row: Entry;
  /** Who asks: the id, and the name to show. */
  player: string;
  agent: string;
  api: Api;
  sid: string;
  onError: (message: string) => void;
}) {
  const [pending, setPending] = useState(false),
    [answered, setAnswered] = useState<boolean | null>(null);
  async function answer(allow: boolean) {
    setPending(true);
    try {
      await api.request(
        `/api/sessions/${sid}/permissions/${encodeURIComponent(row.id!)}`,
        "POST",
        { allow },
      );
      setAnswered(allow);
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
  const ask = describeApproval(player, agent, row.name ?? "", row.input);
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
    <section className="approval" aria-label="Action approval">
      <div className="approval-heading">
        <ShieldCheck size={18} />
        <strong>{ask.title}</strong>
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
      {ask.facts.map(([name, value]) => (
        <p key={name}>
          {name} <code>{value}</code>
        </p>
      ))}
      {row.text && (
        <p>
          {agent} says: {visible(row.text)}
        </p>
      )}
      <div className="approval-actions">
        <button
          className="button primary"
          disabled={pending}
          onClick={() => answer(true)}
        >
          {ask.allow}
        </button>
        <button
          className="button"
          disabled={pending}
          onClick={() => answer(false)}
        >
          Deny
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
function Tool({ row }: { row: Entry }) {
  const tool = describeTool(row.name ?? "", row.input),
    Icon = ICONS[tool.kind];
  return (
    <details className={`tool-card ${row.status}`}>
      <summary>
        <span className="tool-icon">
          <Icon size={15} />
        </span>
        <span className="tool-name">{visible(tool.label)}</span>
        <span className="tool-summary">{visible(tool.target)}</span>
        <span className="tool-status">
          {row.status === "running" ? (
            <LoaderCircle size={13} className="spin" />
          ) : row.status === "done" ? (
            <Check size={13} />
          ) : row.status === "denied" || row.status === "cancelled" ? (
            <Ban size={13} />
          ) : (
            <AlertTriangle size={13} />
          )}{" "}
          {STATUS[row.status ?? ""] ?? row.status}
        </span>
        <ChevronRight size={14} className="disclosure" />
      </summary>
      <div className="tool-body">
        <span className="field-caption">Input</span>
        <pre>{content(row.input)}</pre>
        {row.output && (
          <>
            <span className="field-caption">Output</span>
            <pre>{row.output}</pre>
          </>
        )}
      </div>
    </details>
  );
}
/** The address of a pull request is a link where the text has it, or after it. */
function NoticeText({ text, url }: { text: string; url?: string }) {
  if (!url) return text;
  const at = text.indexOf(url);
  const link = (
    <a href={url} target="_blank" rel="noreferrer">
      {url}
    </a>
  );
  return at < 0 ? (
    <>
      {text} {link}
    </>
  ) : (
    <>
      {text.slice(0, at)}
      {link}
      {text.slice(at + url.length)}
    </>
  );
}

/** Links leave the page alone: they open in a new tab, or the browser. */
const LINKS: Components = {
  a: ({ href, children }) => (
    <a href={href} target="_blank" rel="noreferrer">
      {children}
    </a>
  ),
};

export function Transcript({
  events,
  player,
  agent,
  author,
  api,
  sid,
  onError,
  active,
}: {
  events: StreamEvent[];
  player: string;
  agent: string;
  /** The agent, and the model if one was chosen. */
  author: string;
  api: Api;
  sid: string;
  onError: (s: string) => void;
  active: boolean;
}) {
  const rows = useMemo(() => timeline(events), [events]);
  const scroller = useRef<HTMLDivElement>(null),
    near = useRef(true);
  const [showJump, setShowJump] = useState(false);
  useEffect(() => {
    near.current = true;
    setShowJump(false);
  }, [sid]);
  useEffect(() => {
    if (near.current && scroller.current)
      scroller.current.scrollTop = scroller.current.scrollHeight;
    else setShowJump(true);
  }, [events]);
  return (
    <div className="transcript-wrap">
      <div
        className="transcript"
        ref={scroller}
        onScroll={() => {
          const element = scroller.current!;
          near.current =
            element.scrollHeight - element.scrollTop - element.clientHeight <
            120;
          if (near.current) setShowJump(false);
        }}
      >
        <div className="transcript-content">
          {rows.length === 0 && (
            <div className="conversation-empty">
              <span className="conversation-mark">◎</span>
              <h2>What are we working on?</h2>
              <p>
                Ask your agent to explore the project, make a change, or check
                its work.
              </p>
              <p className="quiet">
                Actions and changes will appear here as they happen.
              </p>
            </div>
          )}
          {rows.map((row) =>
            row.kind === "message" ? (
              <article key={row.key} className={`message ${row.role}`}>
                <div className="message-author">
                  {row.role === "user" ? "You" : author}
                </div>
                <div className="message-copy">
                  <Markdown components={LINKS}>{row.text ?? ""}</Markdown>
                </div>
                {row.images && row.images.length > 0 && (
                  <div className="message-images">
                    {row.images.map((img) => (
                      <AttachmentImage
                        key={img.name}
                        api={api}
                        sid={sid}
                        name={img.name}
                      />
                    ))}
                  </div>
                )}
              </article>
            ) : row.kind === "tool" ? (
              <Tool key={row.key} row={row} />
            ) : row.kind === "permission" ? (
              <Approval
                key={`${sid}-${row.key}`}
                row={row}
                player={player}
                agent={agent}
                api={api}
                sid={sid}
                onError={onError}
              />
            ) : row.kind === "reasoning" ? (
              <details key={row.key} className="reasoning">
                <summary>Reasoning</summary>
                <Markdown components={LINKS}>{row.text ?? ""}</Markdown>
              </details>
            ) : row.kind === "usage" ? (
              <div key={row.key} className="usage">
                {Number(row.data?.input_tokens ?? 0).toLocaleString()} input ·{" "}
                {Number(row.data?.output_tokens ?? 0).toLocaleString()} output
                tokens
                {row.data?.cost_usd != null
                  ? ` · $${Number(row.data.cost_usd).toFixed(5)}`
                  : ""}
              </div>
            ) : (
              <div
                key={row.key}
                className={`transcript-notice ${row.kind} ${row.tone ?? ""}`}
                role={row.kind === "error" ? "alert" : undefined}
              >
                {row.tone === "good" ? (
                  <Check size={15} />
                ) : row.tone === "info" ? (
                  <Info size={15} />
                ) : (
                  <AlertTriangle size={15} />
                )}
                <span>
                  <NoticeText text={row.text ?? ""} url={row.url} />
                </span>
              </div>
            ),
          )}
          {active && (
            <div className="thinking" role="status">
              <span className="thinking-dots" />
              Working on this turn…
            </div>
          )}
        </div>
      </div>
      {showJump && (
        <button
          className="jump-latest button"
          onClick={() => {
            near.current = true;
            scroller.current?.scrollTo({ top: scroller.current.scrollHeight });
            setShowJump(false);
          }}
        >
          <ArrowDown size={14} />
          Latest messages
        </button>
      )}
    </div>
  );
}

/** A pasted image from the session's attachments. The request needs the launch
 * token, so the image is fetched and shown through a temporary object URL. */
function AttachmentImage({
  api,
  sid,
  name,
}: {
  api: Api;
  sid: string;
  name: string;
}) {
  const [url, setUrl] = useState<string | null>(null),
    [failed, setFailed] = useState(false);
  useEffect(() => {
    const abort = new AbortController();
    let objectUrl: string | null = null;
    api
      .blob(
        `/api/sessions/${encodeURIComponent(sid)}/attachments/${encodeURIComponent(name)}`,
        abort.signal,
      )
      .then((blob) => {
        objectUrl = URL.createObjectURL(blob);
        setUrl(objectUrl);
      })
      .catch(() => !abort.signal.aborted && setFailed(true));
    return () => {
      abort.abort();
      if (objectUrl) URL.revokeObjectURL(objectUrl);
    };
  }, [api, sid, name]);
  if (failed) return <span className="image-missing">Image unavailable</span>;
  return url ? (
    <a href={url} target="_blank" rel="noreferrer" className="message-image">
      <img src={url} alt="Image you attached" />
    </a>
  ) : (
    <span className="message-image loading" aria-label="Loading image" />
  );
}
