import { useState, type ReactNode } from "react";
import { Check, X } from "lucide-react";
import Markdown, { type Components } from "react-markdown";
import type { Api } from "./api";
import { remarks } from "./runWords";
import type { Words } from "./sessionWords";
import { visible } from "./tools";
import type { Run, RunMember, VerifyState } from "./types";

/** What the page of a run can ask of the rest of the window. */
export type RunContext = {
  api: Api;
  agentName: (id: string) => string;
  /** Opens a session of the run; `review` with its changes beside it. */
  openSession: (run: Run, member: RunMember, review?: boolean) => void;
  /** Opens the request that a session waits for, over this page. */
  answer: (run: Run, member: RunMember) => void;
};
export type RunParts = {
  run: Run;
  context: RunContext;
  /** Stops the run, or keeps one of its entrants. Says whether that went well. */
  act: (path: "cancel" | "keep", body?: unknown) => Promise<boolean>;
  /** Says beside the title how the run stands. */
  onState: (words: Words) => void;
  /** Opens a question at the foot of the page. */
  ask: (question: Question) => void;
};

/** A question the user opened. It is asked at the foot of the page, where requests are. */
export type Question = {
  title: string;
  warnings?: string[];
  text: ReactNode;
  yes: string;
  /** On the button while it is done. */
  doing: string;
  no: string;
  act: () => Promise<boolean>;
};

/** The sentence under the task, and what the server has to say about the run. */
export function RunWords({
  id,
  run,
  children,
}: {
  id?: string;
  run: Run;
  children: ReactNode;
}) {
  const notes = remarks(run);
  return (
    <>
      {run.state.error && (
        <p className="run-fault" role="alert">
          {visible(run.state.error)}
        </p>
      )}
      <p id={id} className="run-why">
        {children}
      </p>
      {notes.length > 0 && (
        <ul className="run-remarks" aria-label="Notes">
          {notes.map((note, index) => (
            <li key={index}>{visible(note)}</li>
          ))}
        </ul>
      )}
    </>
  );
}

/** What an agent wrote, as in the conversation: links open outside, and a picture is only its
 * description, because the page loads nothing from elsewhere. */
const PARTS: Components = {
  a: ({ href, children }) => (
    <a href={href} target="_blank" rel="noreferrer">
      {children}
    </a>
  ),
  img: ({ alt }) => <>{alt}</>,
};
/** Markdown has a way to write any character by its number, so hidden ones are shown after it
 * was read, not before. */
type Leaf = { type: string; value?: string; children?: Leaf[] };
const showHidden = () => (tree: unknown) => {
  const walk = (node: Leaf) => {
    if (node.type === "text" && node.value) node.value = visible(node.value);
    node.children?.forEach(walk);
  };
  walk(tree as Leaf);
};
export const AgentWords = ({ text }: { text: string }) => (
  <div className="message-copy run-words">
    <Markdown components={PARTS} rehypePlugins={[showHidden]}>
      {text}
    </Markdown>
  </div>
);

/** The project's own check, which Orchestra ran: it is the only one that isn't an agent's
 * word. `result` is what the run recorded, `last` what the session's events tell. */
export function CheckResult({
  result,
  last,
}: {
  result: { ok: boolean; message: string } | undefined;
  last: VerifyState | null;
}) {
  const [open, setOpen] = useState(false);
  if (!result)
    return (
      <span className="run-check">
        {last?.running
          ? "Orchestra is checking it"
          : "Not checked by Orchestra"}
      </span>
    );
  const output =
    last && !last.running && last.ok === result.ok ? last.output : "";
  return (
    <>
      <span
        className={`run-check ${result.ok ? "passed" : "failed"}`}
        title={visible(result.message)}
      >
        {result.ok ? (
          <Check size={14} aria-hidden="true" />
        ) : (
          <X size={14} aria-hidden="true" />
        )}
        <b>Orchestra’s check {result.ok ? "passed" : "failed"}</b>
        {output && (
          <button
            className="link-button"
            aria-expanded={open}
            onClick={() => setOpen(!open)}
          >
            {open ? "Hide output" : "Output"}
          </button>
        )}
      </span>
      {open && output && <pre className="verify-output">{visible(output)}</pre>}
    </>
  );
}
