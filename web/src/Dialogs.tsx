import type { ReactNode } from "react";
import { FolderOpen } from "lucide-react";
import { ACCESS_LEVELS, accessName, accessText } from "./access";
import { AGENTS, agentName } from "./agents";
import { Dialog } from "./Dialog";
import { useNewLook } from "./look";
import type { Task } from "./newTask";
import { startsHere } from "./startsHere";
import type { Model, Project } from "./types";

/** The answers of a dialog. The new look has the one that goes on first, as in a request. */
function Actions({
  cancel,
  children,
}: {
  cancel: () => void;
  children: ReactNode;
}) {
  const isNew = useNewLook();
  return (
    <div className="dialog-actions">
      {isNew && children}
      <button type="button" className="button" onClick={cancel}>
        Cancel
      </button>
      {!isNew && children}
    </div>
  );
}

/** For computers without a folder window: the path is typed. */
export function FolderDialog({
  path,
  write,
  error,
  busy,
  open,
  close,
}: {
  path: string;
  write: (path: string) => void;
  error: string;
  busy: boolean;
  open: () => void;
  close: () => void;
}) {
  return (
    <Dialog title="Open a project" error={error} close={close}>
      <p className="dialog-copy">
        Enter the full path to a folder on this machine. Your files stay in
        place.
      </p>
      <form
        className="folder"
        onSubmit={(event) => {
          event.preventDefault();
          open();
        }}
      >
        <label className="field">
          Folder path
          <input
            ref={startsHere}
            spellCheck={false}
            value={path}
            onChange={(event) => write(event.target.value)}
            placeholder={"D:\\projects\\my-project"}
            required
          />
        </label>
        <Actions cancel={close}>
          <button className="button primary" disabled={busy || !path.trim()}>
            Open project
          </button>
        </Actions>
      </form>
    </Dialog>
  );
}

/** Asked before a blocked session is let go on. */
export function RecoverDialog({
  yes,
  close,
}: {
  yes: () => void;
  close: () => void;
}) {
  return (
    <Dialog
      title="Are the leftover processes stopped?"
      label="Close question"
      close={close}
    >
      <p className="dialog-copy question">
        Confirm that you inspected and stopped any leftover agent or command
        processes. This confirmation does not stop them for you.
      </p>
      <Actions cancel={close}>
        <button className="button primary" onClick={yes}>
          They are stopped
        </button>
      </Actions>
    </Dialog>
  );
}

/** Before a session is deleted for good. */
export function DeleteDialog({
  title,
  agent,
  error,
  busy,
  yes,
  close,
}: {
  title: string;
  agent: string;
  error: string;
  busy: boolean;
  yes: () => void;
  close: () => void;
}) {
  return (
    <Dialog
      title="Delete this session?"
      label="Close question"
      error={error}
      close={close}
    >
      <p className="dialog-copy question">
        <b>{title}</b>
        <br />
        The conversation and its pictures are deleted for good. Your project’s
        files stay as they are, and so does what {agent} keeps itself about the
        conversation.
      </p>
      <Actions cancel={close}>
        <button className="button danger" disabled={busy} onClick={yes}>
          Delete
        </button>
      </Actions>
    </Dialog>
  );
}

/** The old look's way to another project; the new one has `Finder.tsx`. */
export function ProjectsDialog({
  projects,
  filter,
  write,
  open,
  close,
}: {
  projects: readonly Project[];
  filter: string;
  write: (filter: string) => void;
  open: (id: string) => void;
  close: () => void;
}) {
  return (
    <Dialog title="Switch project" close={close}>
      <label className="field">
        Find a project
        <input
          ref={startsHere}
          value={filter}
          onChange={(event) => write(event.target.value)}
          placeholder="Search by name or path"
        />
      </label>
      <div className="project-search-results">
        {projects
          .filter((item) =>
            `${item.name} ${item.path}`
              .toLowerCase()
              .includes(filter.toLowerCase()),
          )
          .map((item) => (
            <button key={item.id} onClick={() => open(item.id)}>
              <FolderOpen size={17} />
              <span>
                <strong>{item.name}</strong>
                <small>{item.path}</small>
              </span>
            </button>
          ))}
      </div>
    </Dialog>
  );
}

/** The old look's form for an empty session; the new one has `NewSession.tsx`. */
export function SessionDialog({
  task,
  change,
  project,
  models,
  error,
  busy,
  create,
  close,
}: {
  task: Task;
  change: (part: Partial<Task>) => void;
  project: string;
  models: readonly Model[];
  error: string;
  busy: boolean;
  create: () => void;
  close: () => void;
}) {
  return (
    <Dialog title="New session" error={error} close={close}>
      <p className="dialog-copy">
        A fresh conversation in <strong>{project}</strong>.
      </p>
      <form
        onSubmit={(event) => {
          event.preventDefault();
          create();
        }}
      >
        <label className="field">
          Agent
          <select
            aria-label="Session agent"
            value={task.agent}
            onChange={(event) =>
              change({ agent: event.target.value, model: "" })
            }
          >
            {AGENTS.map((item) => (
              <option key={item.id} value={item.id}>
                {item.name}
              </option>
            ))}
          </select>
        </label>
        <label className="field">
          Model
          <input
            aria-label="Session model"
            list="session-models"
            value={task.model}
            onChange={(event) => change({ model: event.target.value })}
            placeholder={
              task.agent === "openrouter"
                ? "Choose a model"
                : "Use agent default"
            }
          />
          <datalist id="session-models">
            {models.map((item) => (
              <option key={item.id} value={item.id} />
            ))}
          </datalist>
        </label>
        <label className="field">
          Permissions
          <select
            aria-label="Session permissions"
            value={task.access}
            onChange={(event) => change({ access: event.target.value })}
          >
            {ACCESS_LEVELS.map((level) => (
              <option key={level} value={level}>
                {accessName(level)}
              </option>
            ))}
          </select>
        </label>
        <p className="field-help">
          {agentName(task.agent)}: {accessText(task.agent, task.access)}
        </p>
        <label className="check-field">
          <input
            type="checkbox"
            checked={task.separate}
            onChange={(event) => change({ separate: event.target.checked })}
          />
          <span>
            <strong>Isolated copy</strong>
            <small>
              Work on a new Git branch in a separate folder, then commit, merge
              or open a pull request. Needs a Git project.
            </small>
          </span>
        </label>
        <div className="dialog-actions">
          <button type="button" className="button" onClick={close}>
            Cancel
          </button>
          <button className="button primary" disabled={busy}>
            Create session
          </button>
        </div>
      </form>
    </Dialog>
  );
}
