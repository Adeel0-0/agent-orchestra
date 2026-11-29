import { useEffect, useState, type FormEvent } from "react";
import { Plus, ShieldCheck, Trash2, Trophy } from "lucide-react";
import type { Api } from "./api";
import type { Model, PlayerSpec, Run, RunMember } from "./types";

type Agent = { id: string; name: string };
type Slot = { player: string; model: string; fallback: string };

const runStatus: Record<string, string> = {
  running: "Running",
  done: "Finished",
  kept: "Kept",
  failed: "Failed",
  cancelled: "Stopped",
  interrupted: "Interrupted",
};
/** Maps a run status onto the session status dot colours. */
export const runDot = (status: string) =>
  ({
    running: "running",
    done: "idle",
    kept: "idle",
    failed: "error",
    cancelled: "interrupted",
    interrupted: "interrupted",
  })[status] ?? "idle";

export function runLabel(run: Run) {
  const first = run.state.prompt.split("\n")[0].slice(0, 48);
  return `${run.kind === "race" ? "Race" : "Relay"}: ${first}`;
}

function toSpec(slot: Slot): PlayerSpec {
  return {
    player: slot.player,
    model: slot.model.trim() || null,
    ...(slot.fallback
      ? { fallback: [{ player: slot.fallback, model: null }] }
      : {}),
  };
}

function SlotEditor({
  label,
  slot,
  agents,
  onChange,
  onRemove,
}: {
  label: string;
  slot: Slot;
  agents: Agent[];
  onChange: (slot: Slot) => void;
  onRemove?: () => void;
}) {
  return (
    <fieldset className="run-slot">
      <legend>{label}</legend>
      <select
        aria-label={`${label} agent`}
        value={slot.player}
        onChange={(event) =>
          onChange({ ...slot, player: event.target.value, model: "" })
        }
      >
        {agents.map((agent) => (
          <option key={agent.id} value={agent.id}>
            {agent.name}
          </option>
        ))}
      </select>
      <input
        aria-label={`${label} model`}
        list="run-models"
        value={slot.model}
        placeholder={
          slot.player === "openrouter" ? "Choose a model" : "Agent default"
        }
        onChange={(event) => onChange({ ...slot, model: event.target.value })}
      />
      <select
        aria-label={`${label} fallback`}
        title="If this agent hits a usage limit, continue with another one in the same folder"
        value={slot.fallback}
        onChange={(event) =>
          onChange({ ...slot, fallback: event.target.value })
        }
      >
        <option value="">No fallback</option>
        {agents
          .filter((agent) => agent.id !== "openrouter")
          .map((agent) => (
            <option key={agent.id} value={agent.id}>
              On usage limit: {agent.name}
            </option>
          ))}
      </select>
      {onRemove && (
        <button
          type="button"
          className="icon-button"
          aria-label={`Remove ${label}`}
          onClick={onRemove}
        >
          <Trash2 size={14} />
        </button>
      )}
    </fieldset>
  );
}

/** The "New run" form: a race between agents, or a relay with a reviewer. */
export function RunForm({
  agents,
  models,
  busy,
  submit,
  cancel,
}: {
  agents: Agent[];
  models: Model[];
  busy: boolean;
  submit: (body: Record<string, unknown>) => Promise<void>;
  cancel: () => void;
}) {
  const fresh = (player: string): Slot => ({ player, model: "", fallback: "" });
  const [kind, setKind] = useState<"race" | "relay">("race"),
    [prompt, setPrompt] = useState(""),
    [entrants, setEntrants] = useState<Slot[]>([
      fresh("codex"),
      fresh("claude"),
    ]),
    [implementer, setImplementer] = useState(fresh("codex")),
    [reviewer, setReviewer] = useState(fresh("claude")),
    [rounds, setRounds] = useState(3);
  const onSubmit = (event: FormEvent) => {
    event.preventDefault();
    void submit(
      kind === "race"
        ? { kind, prompt, entrants: entrants.map(toSpec) }
        : {
            kind,
            prompt,
            implementer: toSpec(implementer),
            reviewer: toSpec(reviewer),
            max_rounds: rounds,
          },
    );
  };
  return (
    <form onSubmit={onSubmit} className="run-form">
      <div className="run-kind" role="radiogroup" aria-label="Run type">
        {(["race", "relay"] as const).map((value) => (
          <label key={value} className={kind === value ? "selected" : ""}>
            <input
              type="radio"
              name="run-kind"
              value={value}
              checked={kind === value}
              onChange={() => setKind(value)}
            />
            <strong>{value === "race" ? "Race" : "Relay"}</strong>
            <small>
              {value === "race"
                ? "Several agents do the same task in separate copies. You keep the best one."
                : "One agent implements, another reviews, until the reviewer approves."}
            </small>
          </label>
        ))}
      </div>
      <label className="field">
        Task
        <textarea
          aria-label="Run task"
          value={prompt}
          rows={4}
          required
          onChange={(event) => setPrompt(event.target.value)}
          placeholder="Describe the change you want"
        />
      </label>
      <datalist id="run-models">
        {models.map((item) => (
          <option key={item.id} value={item.id} />
        ))}
      </datalist>
      {kind === "race" ? (
        <>
          {entrants.map((slot, index) => (
            <SlotEditor
              key={index}
              label={`Entrant ${index + 1}`}
              slot={slot}
              agents={agents}
              onChange={(next) =>
                setEntrants((list) =>
                  list.map((item, i) => (i === index ? next : item)),
                )
              }
              onRemove={
                entrants.length > 2
                  ? () =>
                      setEntrants((list) => list.filter((_, i) => i !== index))
                  : undefined
              }
            />
          ))}
          {entrants.length < 4 && (
            <button
              type="button"
              className="button"
              onClick={() => setEntrants((list) => [...list, fresh("codex")])}
            >
              <Plus size={14} /> Add entrant
            </button>
          )}
        </>
      ) : (
        <>
          <SlotEditor
            label="Implementer"
            slot={implementer}
            agents={agents}
            onChange={setImplementer}
          />
          <SlotEditor
            label="Reviewer"
            slot={reviewer}
            agents={agents}
            onChange={setReviewer}
          />
          <label className="field">
            Review rounds at most
            <select
              aria-label="Review rounds"
              value={rounds}
              onChange={(event) => setRounds(Number(event.target.value))}
            >
              {[1, 2, 3, 4, 5].map((n) => (
                <option key={n} value={n}>
                  {n}
                </option>
              ))}
            </select>
          </label>
        </>
      )}
      <p className="field-help">
        Every agent works in its own isolated copy of the project on a new
        branch. Nothing reaches your project until you merge.
      </p>
      <div className="dialog-actions">
        <button type="button" className="button" onClick={cancel}>
          Cancel
        </button>
        <button className="button primary" disabled={busy || !prompt.trim()}>
          Start {kind}
        </button>
      </div>
    </form>
  );
}

/** One run: members, relay rounds, verification, and the race's Keep buttons. */
export function RunView({
  api,
  runId,
  agentName,
  openSession,
  changed,
}: {
  api: Api;
  runId: string;
  agentName: (id: string) => string;
  openSession: (sid: string) => void;
  changed: () => void;
}) {
  const [run, setRun] = useState<Run | null>(null),
    [error, setError] = useState(""),
    [keeping, setKeeping] = useState<string | null>(null),
    [working, setWorking] = useState(false);
  useEffect(() => {
    let stop = false,
      timer = 0,
      last = "";
    const load = async () => {
      try {
        const next = await api.request<Run>(`/api/runs/${runId}`);
        if (stop) return;
        setRun(next);
        if (next.status !== last) {
          last = next.status;
          changed();
        }
        if (next.status === "running") timer = window.setTimeout(load, 1500);
      } catch (e) {
        if (!stop) setError(e instanceof Error ? e.message : String(e));
      }
    };
    void load();
    return () => {
      stop = true;
      clearTimeout(timer);
    };
    // changed is a fresh closure on every render; the run id is what matters.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [api, runId]);
  if (!run) return <p className="review-note">{error || "Loading run…"}</p>;
  const act = async (path: string, body?: unknown) => {
    setWorking(true);
    setError("");
    try {
      const next = await api.request<Run | { ok: boolean }>(
        `/api/runs/${run.id}/${path}`,
        "POST",
        body,
      );
      if ("state" in next) setRun(next);
      else setRun(await api.request<Run>(`/api/runs/${run.id}`));
      changed();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setWorking(false);
      setKeeping(null);
    }
  };
  const member = (m: RunMember) => {
    const verify = run.state.verify[m.session_id];
    const label =
      m.role === "entrant"
        ? `Entrant ${m.slot}`
        : m.role === "implementer"
          ? "Implementer"
          : "Reviewer";
    return (
      <li
        key={m.session_id}
        className={`run-member ${m.active ? "" : "replaced"} ${run.state.winner === m.session_id ? "winner" : ""}`}
      >
        <div>
          <strong>{label}</strong> · {agentName(m.player)}
          {m.model ? ` · ${m.model}` : ""}
          {!m.active && <small> (replaced after a usage limit)</small>}
          {run.state.winner === m.session_id && (
            <small className="winner-tag">
              <Trophy size={12} /> kept
            </small>
          )}
        </div>
        <div className="run-member-actions">
          {verify && (
            <span className={`verify-badge ${verify.ok ? "passed" : "failed"}`}>
              <ShieldCheck size={13} />
              {verify.message}
            </span>
          )}
          <button
            className="link-button"
            onClick={() => openSession(m.session_id)}
          >
            Open session
          </button>
          {run.kind === "race" &&
            run.status === "done" &&
            m.active &&
            (keeping === m.session_id ? (
              <span className="review-confirm">
                <span>
                  Commit and merge this entry into your project, and discard the
                  others?
                </span>
                <button
                  className="button primary"
                  disabled={working}
                  onClick={() => void act("keep", { session_id: m.session_id })}
                >
                  Keep and merge
                </button>
                <button className="button" onClick={() => setKeeping(null)}>
                  Cancel
                </button>
              </span>
            ) : (
              <button
                className="button"
                disabled={working}
                onClick={() => setKeeping(m.session_id)}
              >
                <Trophy size={14} /> Keep this one
              </button>
            ))}
        </div>
      </li>
    );
  };
  return (
    <div className="run-view">
      <p className="run-status">
        <span className={`status-dot ${runDot(run.status)}`} />
        {runStatus[run.status] ?? run.status}
        {run.status === "running" && (
          <button
            className="button danger"
            disabled={working}
            onClick={() => void act("cancel")}
          >
            Stop run
          </button>
        )}
      </p>
      <blockquote className="run-prompt">{run.state.prompt}</blockquote>
      {error && (
        <p className="global-error" role="alert">
          {error}
        </p>
      )}
      {run.state.error && (
        <p className="global-error" role="alert">
          {run.state.error}
        </p>
      )}
      <ul className="run-members">{run.state.members.map(member)}</ul>
      {run.state.rounds.length > 0 && (
        <ol className="run-rounds" aria-label="Review rounds">
          {run.state.rounds.map((r) => (
            <li key={r.round}>
              <details>
                <summary>
                  Round {r.round}:{" "}
                  {r.verdict === "approve"
                    ? "approved"
                    : r.verdict === "changes"
                      ? "changes requested"
                      : "no verdict (treated as changes)"}
                </summary>
                <pre className="verify-output">{r.review}</pre>
              </details>
            </li>
          ))}
        </ol>
      )}
      {run.state.notes.length > 0 && (
        <ul className="run-notes">
          {run.state.notes.map((note, i) => (
            <li key={i}>{note}</li>
          ))}
        </ul>
      )}
      {run.kind === "relay" && run.status === "done" && (
        <p className="review-note">
          The reviewer&apos;s verdict is advice from another agent, not a check.
          Read the changes, then open the implementer session to commit, merge
          or open a pull request from its review bar.
        </p>
      )}
    </div>
  );
}
