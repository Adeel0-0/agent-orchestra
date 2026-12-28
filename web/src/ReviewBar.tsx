import { useState } from "react";
import {
  GitBranch,
  GitCommitHorizontal,
  GitMerge,
  GitPullRequest,
  ShieldCheck,
  Trash2,
} from "lucide-react";
import { useNewLook } from "./look";
import type { ReviewQuestion, ReviewState, VerifyState } from "./types";

type Action = "commit" | "merge" | "pr" | "discard" | "verify";
type Act = (
  action: Action,
  extra?: Record<string, unknown>,
) => Promise<boolean | ReviewQuestion>;

/** Review controls for the selected session: commit, merge back, pull request,
 * discard (isolated sessions only) and verify (any session with a verify command). */
export function ReviewBar({
  review,
  verify,
  busy,
  act,
}: {
  review: ReviewState | null;
  verify: VerifyState | null;
  busy: boolean;
  act: Act;
}) {
  const isNew = useNewLook();
  const [mode, setMode] = useState<Action | null>(null),
    [text, setText] = useState(""),
    [question, setQuestion] = useState<
      | (ReviewQuestion & { action: Action; extra?: Record<string, unknown> })
      | null
    >(null),
    [working, setWorking] = useState(false),
    [showOutput, setShowOutput] = useState(false);
  if (!review) return null;
  const closed = review.status === "merged" || review.status === "discarded";
  const broken = !closed && Boolean(review.problem);
  const live = review.isolated && !closed;
  const dirty = review.dirty ?? 0,
    ahead = review.ahead ?? 0;
  const disabled = busy || working;
  const run = async (action: Action, extra?: Record<string, unknown>) => {
    setWorking(true);
    const result = await act(action, extra);
    setWorking(false);
    setQuestion(
      typeof result === "object" ? { ...result, action, extra } : null,
    );
    if (result === true) {
      setMode(null);
      setText("");
    }
  };
  const open = (next: Action, initial = "") => {
    setQuestion(null);
    setMode(next);
    setText(initial);
  };
  return (
    <section className="review-bar" aria-label="Review">
      {broken && (
        <p className="review-problem" role="alert">
          <strong>This session&apos;s copy can&apos;t be reviewed.</strong>{" "}
          {review.problem}
        </p>
      )}
      {live && !broken && (
        <div className="review-branch">
          <GitBranch size={14} />
          <span className="branch-name">{review.branch ?? "?"}</span>
          <span aria-hidden="true">→</span>
          <span className="branch-name">{review.target_branch ?? "?"}</span>
          <small>
            {dirty} uncommitted · {ahead} commit{ahead === 1 ? "" : "s"} ahead
          </small>
        </div>
      )}
      {closed && (
        <p className="review-note">
          This session was {review.status}. Send a message to start a new one.
        </p>
      )}
      {review.isolated === false && (
        <p className="review-note">
          Works directly in the project folder. Start an isolated session to
          review changes on their own branch.
        </p>
      )}
      <div className="review-actions">
        {live && !broken && (
          <>
            <button
              className="button"
              disabled={disabled || dirty === 0}
              title={dirty === 0 ? "No uncommitted changes" : undefined}
              onClick={() => open("commit")}
            >
              <GitCommitHorizontal size={14} /> Commit
            </button>
            <button
              className="button"
              disabled={
                disabled || dirty > 0 || ahead === 0 || !review.target_branch
              }
              title={
                dirty > 0
                  ? "Commit or discard changes first"
                  : ahead === 0
                    ? "No commits to merge"
                    : undefined
              }
              onClick={() => open("merge")}
            >
              <GitMerge size={14} /> Merge
            </button>
            <button
              className="button"
              disabled={
                disabled ||
                dirty > 0 ||
                ahead === 0 ||
                !review.has_remote ||
                !review.gh_available
              }
              title={
                !review.gh_available
                  ? "Install the GitHub CLI (gh) to open pull requests"
                  : !review.has_remote
                    ? "The project has no remote"
                    : undefined
              }
              onClick={() => open("pr", "")}
            >
              <GitPullRequest size={14} /> Pull request
            </button>
          </>
        )}
        {live && (
          <button
            className="button danger"
            disabled={disabled}
            onClick={() => open("discard")}
          >
            <Trash2 size={14} /> Discard
          </button>
        )}
        {review.verify_command && !closed && (
          <button
            className="button"
            disabled={disabled || verify?.running === true}
            title={review.verify_command}
            onClick={() => void run("verify")}
          >
            <ShieldCheck size={14} /> Verify
          </button>
        )}
      </div>
      {mode === "commit" && (
        <form
          className="review-form"
          onSubmit={(event) => {
            event.preventDefault();
            void run("commit", { message: text });
          }}
        >
          <input
            autoFocus
            aria-label="Commit message"
            placeholder="Commit message"
            value={text}
            onChange={(event) => setText(event.target.value)}
          />
          <button className="button primary" disabled={working || !text.trim()}>
            Commit
          </button>
          <button
            type="button"
            className="button"
            onClick={() => setMode(null)}
          >
            Cancel
          </button>
        </form>
      )}
      {question && (
        <div className="review-confirm" role="alert">
          {isNew && <strong className="review-ask">Push anyway?</strong>}
          <span>{question.text}</span>
          <button
            className="button danger"
            disabled={working}
            onClick={() =>
              void run(question.action, {
                ...question.extra,
                confirm: question.confirm,
              })
            }
          >
            Push anyway
          </button>
          <button className="button" onClick={() => setQuestion(null)}>
            Cancel
          </button>
        </div>
      )}
      {mode === "pr" && !question && (
        <form
          className="review-form"
          onSubmit={(event) => {
            event.preventDefault();
            void run("pr", text.trim() ? { title: text } : {});
          }}
        >
          <input
            autoFocus
            aria-label="Pull request title"
            placeholder="Title (default: session title)"
            value={text}
            onChange={(event) => setText(event.target.value)}
          />
          <button className="button primary" disabled={working}>
            Push and open
          </button>
          <button
            type="button"
            className="button"
            onClick={() => setMode(null)}
          >
            Cancel
          </button>
        </form>
      )}
      {(mode === "merge" || mode === "discard") && (
        <div className="review-confirm" role="alert">
          {isNew && (
            <strong className="review-ask">
              {mode === "merge"
                ? `Merge into ${review.target_branch}?`
                : "Discard this copy?"}
            </strong>
          )}
          <span>
            {mode === "merge"
              ? `Merge ${review.branch} into ${review.target_branch} in your project folder, then remove the session's worktree?`
              : "Delete this session's worktree, its uncommitted work and its branch? This cannot be undone."}
          </span>
          <button
            className={`button ${mode === "discard" ? "danger" : "primary"}`}
            disabled={working}
            onClick={() =>
              void run(mode, mode === "discard" ? { confirm: true } : undefined)
            }
          >
            {mode === "merge" ? "Merge" : "Discard"}
          </button>
          <button className="button" onClick={() => setMode(null)}>
            Cancel
          </button>
        </div>
      )}
      {verify && (
        <div
          className={`verify-badge ${verify.running ? "running" : verify.ok ? "passed" : "failed"}`}
        >
          <ShieldCheck size={14} />
          <span>{verify.message}</span>
          {verify.output && (
            <button
              className="link-button"
              onClick={() => setShowOutput((v) => !v)}
            >
              {showOutput ? "Hide output" : "Output"}
            </button>
          )}
        </div>
      )}
      {verify && showOutput && verify.output && (
        <pre className="verify-output">{verify.output}</pre>
      )}
    </section>
  );
}
