import { accessName, accessText, asksWhenEditing } from "./access";
import { agentName } from "./agents";
import { commandHelp, unknownCommand, type Command } from "./commands";
import type { PendingImage } from "./images";
import type { PlayerSpec, Run, Session } from "./types";

export type Kind = "one" | "race" | "relay";
/** One agent of a run. */
export type Slot = { player: string; model: string; effort: string | null };
/** What is written on the page of a new session. It stays until it is sent: when the kind
 * changes, when the page is left, and when the look changes. */
export type Task = {
  kind: Kind;
  text: string;
  images: readonly PendingImage[];
  agent: string;
  model: string;
  effort: string | null;
  access: string;
  /** In a copy of its own instead of the project folder. */
  separate: boolean;
  entrants: readonly Slot[];
  writer: Slot;
  reviewer: Slot;
  rounds: number;
};

export const MIN_ENTRANTS = 2,
  MAX_ENTRANTS = 4,
  ROUNDS = [1, 2, 3, 4, 5];
const DEFAULT_ROUNDS = 3;

export const slot = (player: string): Slot => ({
  player,
  model: "",
  effort: null,
});

export const freshTask = (
  agent: string,
  model: string,
  access: string,
): Task => ({
  kind: "one",
  text: "",
  images: [],
  agent,
  model,
  effort: null,
  access,
  separate: false,
  entrants: [slot("codex"), slot("claude")],
  writer: slot("codex"),
  reviewer: slot("claude"),
  rounds: DEFAULT_ROUNDS,
});

export const written = (task: Task) =>
  Boolean(task.text.trim()) || task.images.length > 0;

/** After it was sent. What the user added in the meantime stays. */
export const cleared = (
  task: Task,
  text: string,
  images: readonly PendingImage[],
): Task => ({
  ...task,
  text: task.text === text ? "" : task.text,
  images: task.images.filter((image) => !images.includes(image)),
});

/** The server can also name a stand-in for an agent that hits its usage limit. It isn't
 * offered here: the server can't recognise such a limit yet (`classify_error`), so the
 * stand-in would never start. */
export const toSpec = ({ player, model, effort }: Slot): PlayerSpec => ({
  player,
  model: model.trim() || null,
  ...(effort ? { effort } : {}),
});

export const runBody = (task: Task): Record<string, unknown> =>
  task.kind === "race"
    ? {
        kind: "race",
        prompt: task.text,
        entrants: task.entrants.map(toSpec),
      }
    : {
        kind: "relay",
        prompt: task.text,
        implementer: toSpec(task.writer),
        reviewer: toSpec(task.reviewer),
        max_rounds: task.rounds,
      };

/** The agents that work on the task as it is set now. */
export const cast = (task: Task): readonly Slot[] =>
  task.kind === "one"
    ? [{ player: task.agent, model: task.model, effort: task.effort }]
    : task.kind === "race"
      ? task.entrants
      : [task.writer, task.reviewer];

/** What the server would refuse. */
export const taskProblem = (task: Task): string | null =>
  cast(task).some(
    ({ player, model }) => player === "openrouter" && !model.trim(),
  )
    ? "Choose an OpenRouter model."
    : null;

const withModel = ({ player, model }: Slot) =>
  model.trim() ? `${agentName(player)} (${model.trim()})` : agentName(player);
const joined = (names: readonly string[]) =>
  names.length < 2
    ? names.join("")
    : `${names.slice(0, -1).join(", ")} and ${names.at(-1)}`;
const lowerFirst = (text: string) => text[0].toLowerCase() + text.slice(1);
const RUN_NEEDS = "The project needs Git and at least one commit.";

/** What pressing Start will do. */
export function taskWords(
  task: Task,
  project: { name: string; path: string },
): string {
  if (task.kind === "race") {
    const asking = [
      ...new Set(
        task.entrants
          .filter(({ player }) => asksWhenEditing(player))
          .map(({ player }) => agentName(player)),
      ),
    ];
    return [
      `${joined(task.entrants.map(withModel))} do the same task, each in its own copy of ${project.name} on a new branch. You keep one, and only that one is merged.`,
      // The server gives it to every run (`app/runs.rs`).
      `They have “${accessName("edit")}” access, whatever your default is.`,
      asking.length ? `${joined(asking)} can stop to ask you.` : "",
      RUN_NEEDS,
    ]
      .filter(Boolean)
      .join(" ");
  }
  if (task.kind === "relay")
    return [
      `${withModel(task.writer)} writes in its own copy of ${project.name} on a new branch.`,
      `${withModel(task.reviewer)} reads and reviews, and changes nothing.`,
      task.rounds === 1
        ? "There is one round."
        : `They repeat until the reviewer approves, ${task.rounds} rounds at most.`,
      `${agentName(task.writer.player)} has “${accessName("edit")}” access, whatever your default is${
        asksWhenEditing(task.writer.player) ? ", and can stop to ask you" : ""
      }.`,
      "You decide what to merge.",
      RUN_NEEDS,
    ].join(" ");
  return `${agentName(task.agent)} ${lowerFirst(accessText(task.agent, task.access))} ${
    task.separate
      ? "It works in a separate folder on a new Git branch, and you decide what to commit and merge. This needs a Git project."
      : `It works directly in ${project.path}.`
  }`;
}

/** A run is started with words only. */
export const imagesLeftOut = (task: Task): string | null =>
  task.kind === "one" || !task.images.length
    ? null
    : `A ${task.kind} gets the words only. Your ${
        task.images.length === 1
          ? "image stays"
          : `${task.images.length} images stay`
      } here for one agent.`;

/** What the server would refuse as things are now (`checkOverlap`, `StartRun`), said before
 * it does. It can be over in a moment, so Start stays on. */
export function taskWarnings(
  task: Task,
  sessions: readonly Session[],
  runs: readonly Run[],
): string[] {
  const left = imagesLeftOut(task);
  if (task.kind !== "one") {
    const running = runs.find((run) =>
      ["running", "keeping"].includes(run.status),
    );
    return [
      running
        ? `A ${running.kind} is still running in this project, and only one run can be. Wait until it ends, or stop it.`
        : "",
      left ?? "",
    ].filter(Boolean);
  }
  const inFolder = task.separate ? [] : sessions.filter((s) => !s.worktree),
    named = (...states: string[]) =>
      inFolder.find((s) => states.includes(s.status))?.title;
  const busy = named("running", "waiting_permission", "cancelling"),
    blocked = named("interrupted", "cleanup_failed");
  return [
    busy !== undefined
      ? `“${busy}” is still at work in the project folder, and only one session can be. Wait for it, or choose a separate copy.`
      : "",
    blocked !== undefined
      ? `“${blocked}” has to be recovered before another agent can work in the project folder. Open it, or choose a separate copy.`
      : "",
    task.images.length && task.agent === "antigravity"
      ? "Antigravity can’t look at images. Codex and Claude Code can."
      : "",
  ].filter(Boolean);
}

/** A command written here acts on this page, and never on the session behind it. Null when
 * the text is a task. */
export function onPage(
  command: Command,
  task: Task,
): { change: Partial<Task>; hint?: string; error?: string } | null {
  const done = { change: { text: "" } };
  switch (command.kind) {
    case "none":
      return null;
    case "unknown":
      return { change: {}, error: unknownCommand(command.arg) };
    case "help":
      return { ...done, hint: commandHelp() };
    case "new":
      return { ...done, hint: "This is the page for a new session." };
    case "stop":
    case "verify":
      return {
        ...done,
        hint: `/${command.kind} works in an open session. This one hasn’t started yet.`,
      };
    case "model":
      if (task.kind !== "one")
        return { ...done, hint: "Choose each agent’s model beside its name." };
      return command.arg
        ? {
            change: { text: "", model: command.arg },
            hint: `Model set to ${command.arg}.`,
          }
        : { ...done, hint: "Usage: /model <model id>" };
  }
}
