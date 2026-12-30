import { useEffect, type FormEvent, type RefObject } from "react";
import { X } from "lucide-react";
import { FixCommand } from "./AgentTable";
import { notReady } from "./agents";
import type { Api } from "./api";
import { ErrorLine } from "./ErrorLine";
import { Menu, MenuChoice, MenuList } from "./Menu";
import {
  cast,
  MAX_ENTRANTS,
  MIN_ENTRANTS,
  ROUNDS,
  slot,
  taskWarnings,
  taskWords,
  type Kind,
  type Slot,
  type Task,
} from "./newTask";
import { PendingImages, takesImages } from "./PendingImages";
import { AccessMenu, AgentMenu, ModelMenu } from "./Pickers";
import type { Health, Project, Run, Session } from "./types";

const KINDS: [kind: Kind, name: string, about: string][] = [
  ["one", "One agent", "One conversation. You follow it and answer."],
  ["race", "Race", "Several agents do the same task. You keep one."],
  ["relay", "Relay", "One writes, another reviews, in rounds."],
];
/** A sentence or two are written large, a whole page of them isn't. */
const LARGE_LETTERS = 280,
  LARGE_LINES = 6;
const isLong = (text: string) =>
  text.length > LARGE_LETTERS || text.split("\n").length > LARGE_LINES;
const START: Record<Kind, string> = {
  one: "Start",
  race: "Start race",
  relay: "Start relay",
};

/** Where one agent can work. */
const PLACES = [
  [false, "Project folder", "It changes your files directly."],
  [
    true,
    "Separate copy",
    "It works in another folder on a new Git branch. You decide what to merge.",
  ],
] as const;

/** In the header: where the new session will be. */
export function NewSessionTitle({
  projects,
  project,
  open,
}: {
  projects: readonly Project[];
  project: Project;
  open: (id: string) => void;
}) {
  const twice = (name: string) =>
    projects.filter((item) => item.name === name).length > 1;
  return (
    <>
      New session in{" "}
      {projects.length > 1 ? (
        <span className="chip in-title">
          <select
            aria-label="Project"
            value={project.id}
            onChange={(event) => open(event.target.value)}
          >
            {projects.map((item) => (
              <option key={item.id} value={item.id}>
                {twice(item.name) ? `${item.name}, ${item.path}` : item.name}
              </option>
            ))}
          </select>
        </span>
      ) : (
        project.name
      )}
    </>
  );
}

/** One choice beside the task: its name, and the control itself. */
const Choice = ({
  name,
  children,
}: {
  name: string;
  children: React.ReactNode;
}) => (
  <div className="choice">
    <span aria-hidden="true">{name}</span>
    {children}
  </div>
);

/** The page of a new session. The task is the page; who does it stands beside it, and what
 * Start will do below it. */
export function NewSession({
  api,
  task,
  change,
  project,
  sessions,
  runs,
  health,
  check,
  hint,
  error,
  dismiss,
  starting,
  box,
  agentBox,
  addImages,
  removeImage,
  start,
}: {
  api: Api;
  task: Task;
  change: (part: Partial<Task>) => void;
  project: Project;
  sessions: readonly Session[];
  runs: readonly Run[];
  health: readonly Health[];
  check: () => void;
  /** What a command said. */
  hint: string;
  /** What went wrong, here instead of at the top of the conversation. */
  error: string;
  dismiss: () => void;
  starting: boolean;
  box: RefObject<HTMLTextAreaElement | null>;
  agentBox: RefObject<HTMLElement | null>;
  addImages: (files: File[]) => void;
  removeImage: (index: number) => void;
  start: () => void;
}) {
  // Here the user writes at once, and after a way round goes on at the end.
  useEffect(() => {
    const field = box.current;
    field?.focus();
    field?.setSelectionRange(field.value.length, field.value.length);
  }, [box]);

  const agent = (
    label: string,
    value: Slot,
    onChange: (next: Slot) => void,
    first?: boolean,
  ) => (
    <AgentMenu
      label={`${label} agent`}
      value={value.player}
      health={health}
      button={first ? agentBox : undefined}
      change={(player) => onChange(slot(player))}
    />
  );
  const model = (
    label: string,
    value: Slot,
    onChange: (next: Slot) => void,
  ) => (
    <ModelMenu
      api={api}
      label={`${label} model`}
      player={value.player}
      value={value}
      change={(choice) => onChange({ ...value, ...choice })}
    />
  );
  const setEntrant = (index: number) => (next: Slot) =>
    change({
      entrants: task.entrants.map((item, at) => (at === index ? next : item)),
    });

  const missing = [...new Set(cast(task).map(({ player }) => player))]
    .map((id) => notReady(health, id))
    .filter((row) => row !== null);
  const one = {
      player: task.agent,
      model: task.model,
      effort: task.effort,
    },
    setOne = ({ player, ...choice }: Slot) =>
      change({ agent: player, ...choice });
  const submit = (event?: FormEvent) => {
    event?.preventDefault();
    if (!starting && task.text.trim()) start();
  };

  return (
    <form
      className="page new-session"
      aria-label="New session"
      onSubmit={submit}
      {...takesImages(addImages)}
    >
      <ErrorLine text={error} dismiss={dismiss} />
      <div className="page-scroll">
        <div className="page-grid">
          <div
            className="kinds"
            role="radiogroup"
            aria-label="Kind of session"
            onKeyDown={(event) => {
              // It would press Start, and set several agents to work.
              if (event.key === "Enter") event.preventDefault();
            }}
          >
            {KINDS.map(([kind, name, about]) => (
              <label key={kind}>
                <input
                  type="radio"
                  name="kind"
                  value={kind}
                  aria-label={name}
                  aria-describedby={`kind-${kind}`}
                  checked={task.kind === kind}
                  onChange={() => change({ kind })}
                />
                <b>{name}</b>
                <span id={`kind-${kind}`}>{about}</span>
              </label>
            ))}
          </div>
          <div className="task">
            <textarea
              ref={box}
              className={isLong(task.text) ? "long" : undefined}
              aria-label={task.kind === "one" ? "Message" : "Run task"}
              aria-describedby="task-words"
              placeholder={`Describe a task for ${project.name}`}
              value={task.text}
              onChange={(event) => change({ text: event.target.value })}
              onKeyDown={(event) => {
                if (
                  event.key === "Enter" &&
                  !event.shiftKey &&
                  !event.nativeEvent.isComposing
                ) {
                  event.preventDefault();
                  submit();
                }
              }}
            />
            {task.kind === "one" && (
              <PendingImages images={task.images} remove={removeImage} />
            )}
          </div>
          <div className="choices">
            {task.kind === "one" && (
              <>
                <Choice name="Agent">
                  {agent("Session", one, setOne, true)}
                </Choice>
                <Choice name="Model">{model("Session", one, setOne)}</Choice>
                <Choice name="Access">
                  <AccessMenu
                    label="Session permissions"
                    player={task.agent}
                    value={task.access}
                    change={(access) => change({ access })}
                  />
                </Choice>
                <Choice name="Works in">
                  <Menu
                    label="Works in"
                    text={task.separate ? "Separate copy" : "Project folder"}
                  >
                    {(close) => (
                      <MenuList label="Works in">
                        {PLACES.map(([separate, name, about]) => (
                          <MenuChoice
                            key={name}
                            name={name}
                            about={about}
                            chosen={task.separate === separate}
                            choose={() => {
                              close();
                              change({ separate });
                            }}
                          />
                        ))}
                      </MenuList>
                    )}
                  </Menu>
                </Choice>
              </>
            )}
            {task.kind === "race" && (
              <>
                {task.entrants.map((item, index) => {
                  const label = `Entrant ${index + 1}`;
                  return (
                    <Choice key={index} name={label}>
                      {agent(label, item, setEntrant(index), index === 0)}
                      {model(label, item, setEntrant(index))}
                      {task.entrants.length > MIN_ENTRANTS && (
                        <button
                          type="button"
                          className="icon-button"
                          aria-label={`Remove ${label}`}
                          onClick={() => {
                            change({
                              entrants: task.entrants.filter(
                                (_, at) => at !== index,
                              ),
                            });
                            // The button is gone: the focus goes to what took its place.
                            agentBox.current?.focus();
                          }}
                        >
                          <X size={14} />
                        </button>
                      )}
                    </Choice>
                  );
                })}
                {task.entrants.length < MAX_ENTRANTS && (
                  <Choice name="">
                    <button
                      type="button"
                      className="link-button"
                      onClick={() =>
                        change({ entrants: [...task.entrants, slot("codex")] })
                      }
                    >
                      Add entrant
                    </button>
                  </Choice>
                )}
              </>
            )}
            {task.kind === "relay" && (
              <>
                <Choice name="Writes">
                  {agent(
                    "Writes: Implementer",
                    task.writer,
                    (writer) => change({ writer }),
                    true,
                  )}
                  {model("Writes: Implementer", task.writer, (writer) =>
                    change({ writer }),
                  )}
                </Choice>
                <Choice name="Reviews">
                  {agent("Reviews: Reviewer", task.reviewer, (reviewer) =>
                    change({ reviewer }),
                  )}
                  {model("Reviews: Reviewer", task.reviewer, (reviewer) =>
                    change({ reviewer }),
                  )}
                </Choice>
                <Choice name="Rounds">
                  <Menu label="Review rounds" text={`Up to ${task.rounds}`}>
                    {(close) => (
                      <MenuList label="Review rounds">
                        {ROUNDS.map((rounds) => (
                          <MenuChoice
                            key={rounds}
                            name={`Up to ${rounds}`}
                            chosen={task.rounds === rounds}
                            choose={() => {
                              close();
                              change({ rounds });
                            }}
                          />
                        ))}
                      </MenuList>
                    )}
                  </Menu>
                </Choice>
              </>
            )}
          </div>
        </div>
      </div>
      <div className="page-dock">
        <div className="page-write">
          <div className="task-words">
            {hint && <p role="status">{hint}</p>}
            {missing.map((row) => (
              <p key={row.id}>
                <b>
                  {row.name}: {row.word.toLowerCase()}.
                </b>{" "}
                {row.fix &&
                  (row.fix.command === null ? (
                    row.fix.note
                  ) : (
                    <>
                      Run <FixCommand fix={row.fix} /> in a terminal.
                    </>
                  ))}{" "}
                <button type="button" className="link-button" onClick={check}>
                  Check again
                </button>
              </p>
            ))}
            {taskWarnings(task, sessions, runs).map((text) => (
              <p key={text}>{text}</p>
            ))}
            <p id="task-words" className="task-tell">
              {taskWords(task, project)}
            </p>
          </div>
          <button
            className="button primary"
            aria-describedby="task-words"
            disabled={!task.text.trim() || starting}
          >
            {starting ? "Starting…" : START[task.kind]}
            <kbd aria-hidden="true">Enter</kbd>
          </button>
        </div>
      </div>
    </form>
  );
}
