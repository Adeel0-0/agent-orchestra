import { useEffect, useState, type ReactNode } from "react";
import {
  Check,
  ChevronRight,
  Terminal,
  FilePenLine,
  AlertTriangle,
  LoaderCircle,
  Ban,
  FileText,
  Info,
  Search,
  Wrench,
} from "lucide-react";
import type { Api } from "./api";
import { Approval } from "./ApprovalCard";
import { attachment } from "./images";
import type { Entry } from "./timeline";
import { SentTime } from "./SentTime";
import { describeTool, visible } from "./tools";
import { Words } from "./Words";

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
function Tool({ row }: { row: Entry }) {
  const tool = describeTool(row.name ?? "", row.input),
    Icon = ICONS[tool.kind],
    // A conversation can have hundreds of them, each with the whole output of a command.
    [open, setOpen] = useState(false);
  return (
    <details
      className={`tool-card ${row.status}`}
      onToggle={(event) => setOpen(event.currentTarget.open)}
    >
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
      {open && (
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
      )}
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

/** What every row of one session needs to know. */
export type RowContext = {
  api: Api;
  sid: string;
  player: string;
  agent: string;
  /** The agent, and the model if one was chosen. */
  author: string;
  onError: (message: string) => void;
  onAnswered?: (allow: boolean, record: string, byKey: boolean) => void;
};

export function Usage({ row }: { row: Entry }) {
  return (
    <>
      {Number(row.data?.input_tokens ?? 0).toLocaleString()} input ·{" "}
      {Number(row.data?.output_tokens ?? 0).toLocaleString()} output tokens
      {row.data?.cost_usd != null
        ? ` · $${Number(row.data.cost_usd).toFixed(5)}`
        : ""}
    </>
  );
}

/** One thing that happened: a message, a step, a request or a notice. */
export function TranscriptRow({
  row,
  context,
  live = false,
  actions,
}: {
  row: Entry;
  context: RowContext;
  /** It may still be written. */
  live?: boolean;
  /** What can be done with the message. */
  actions?: ReactNode;
}) {
  const { api, sid, player, agent, author, onError, onAnswered } = context;
  if (row.kind === "message")
    return (
      <article className={`message ${row.role}`} data-row={row.key}>
        <div className="message-author">
          {row.role === "user" ? "You" : author}
        </div>
        <div className="message-copy">
          <Words text={row.text ?? ""} live={live} />
        </div>
        {(row.at !== undefined || actions) && (
          <div className="message-aside">
            {row.at !== undefined && <SentTime at={row.at} />}
            {actions}
          </div>
        )}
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
    );
  if (row.kind === "tool") return <Tool row={row} />;
  if (row.kind === "permission")
    return (
      <Approval
        row={row}
        player={player}
        agent={agent}
        api={api}
        sid={sid}
        onError={onError}
        onAnswered={onAnswered}
      />
    );
  if (row.kind === "reasoning")
    return (
      <details className="reasoning">
        <summary>Reasoning</summary>
        <Words text={row.text ?? ""} live={live} />
      </details>
    );
  if (row.kind === "usage")
    return (
      <div className="usage">
        <Usage row={row} />
      </div>
    );
  return (
    <div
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
      .blob(attachment(sid, name), abort.signal)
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
