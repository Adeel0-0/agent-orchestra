import { accessName } from "./access";
import { effortName } from "./offers";
import { describeTool, visible } from "./tools";
import type { StreamEvent, VerifyState } from "./types";
export type Entry = {
  key: string;
  kind:
    | "message"
    | "reasoning"
    | "tool"
    | "permission"
    | "notice"
    | "error"
    | "usage";
  role?: "user" | "assistant";
  text?: string;
  images?: { name: string; media_type: string }[];
  id?: string;
  name?: string;
  input?: unknown;
  output?: string;
  status?: string;
  answered?: boolean;
  /** Undefined when the turn ended before an answer. */
  allow?: boolean;
  /** The user refused this tool, so its end is not a failure. */
  denied?: boolean;
  tone?: "good" | "info" | "warning";
  url?: string;
  data?: StreamEvent;
  /** When a tool started and ended, in seconds. */
  from?: number;
  /** When the user sent a message, in seconds. */
  at?: number;
  until?: number;
};
export function mergeEvents(
  current: StreamEvent[],
  incoming: StreamEvent[],
): StreamEvent[] {
  const map = new Map(current.map((event) => [event.seq, event]));
  for (const event of incoming)
    if (Number.isInteger(event.seq) && !map.has(event.seq))
      map.set(event.seq, event);
  return [...map.values()].sort((a, b) => a.seq - b.seq);
}
/** Whether an event may have changed the session's state, its files or its branch, which the
 * page has to ask the server for. */
export const changesSession = (type: string) =>
  [
    "turn.completed",
    "session.changed",
    "file.changed",
    "verify.result",
  ].includes(type) || type.startsWith("review.");
/** What holds from here on, when the user has changed the session; null for only a title. */
function changeWords(event: StreamEvent): string | null {
  const parts: string[] = [];
  if ("model" in event)
    parts.push(
      event.model
        ? `model ${visible(String(event.model))}`
        : "the agent’s default model",
    );
  if ("effort" in event)
    parts.push(
      event.effort
        ? `thinking ${effortName(String(event.effort)).toLowerCase()}`
        : "default thinking",
    );
  if ("permission" in event)
    parts.push(`access ${accessName(String(event.permission))}`);
  return parts.length ? `From here on: ${parts.join(", ")}.` : null;
}

export function timeline(events: StreamEvent[]): Entry[] {
  const rows: Entry[] = [],
    tools = new Map<string, Entry>(),
    approvals = new Map<string, Entry>(),
    asked = new Map<Entry, Entry>();
  for (const e of events) {
    const key = String(e.seq),
      last = rows.at(-1);
    if (e.type === "message.user")
      rows.push({
        key,
        kind: "message",
        role: "user",
        at: moment(e),
        text: String(e.text ?? ""),
        images: Array.isArray(e.images)
          ? (e.images as { name: string; media_type: string }[])
          : undefined,
      });
    else if (e.type === "text.delta" || e.type === "reasoning.delta") {
      const kind = e.type === "text.delta" ? "message" : "reasoning";
      if (
        last?.kind === kind &&
        (kind === "reasoning" || last.role === "assistant")
      )
        last.text += String(e.text ?? "");
      else
        rows.push({ key, kind, role: "assistant", text: String(e.text ?? "") });
    } else if (e.type === "tool.started") {
      const row: Entry = {
        key,
        kind: "tool",
        id: String(e.id),
        name: String(e.name),
        input: e.input,
        output: "",
        status: "running",
        from: moment(e),
      };
      tools.set(String(e.id), row);
      rows.push(row);
    } else if (e.type === "tool.output") {
      const row = tools.get(String(e.id));
      if (row) row.output += String(e.chunk ?? "");
    } else if (e.type === "tool.finished") {
      const row = tools.get(String(e.id));
      if (row) {
        row.status = e.ok ? "done" : row.denied ? "denied" : "failed";
        row.until = moment(e);
      }
    } else if (e.type === "permission.requested") {
      const row: Entry = {
        key,
        kind: "permission",
        id: String(e.request_id),
        name: String(e.tool),
        input: e.input,
        text: String(e.reason ?? ""),
        answered: false,
      };
      approvals.set(String(e.request_id), row);
      // The request doesn't name its tool call: it is the last one like it still running.
      const { target } = describeTool(row.name!, row.input);
      const tool = [...tools.values()]
        .reverse()
        .find(
          (other) =>
            other.status === "running" &&
            describeTool(other.name!, other.input).target === target,
        );
      if (tool) asked.set(row, tool);
      rows.push(row);
    } else if (e.type === "permission.answered") {
      const row = approvals.get(String(e.request_id));
      if (row) {
        row.answered = true;
        row.allow = Boolean(e.allow);
        const tool = asked.get(row);
        if (!row.allow && tool) {
          tool.denied = true;
          // The answer is recorded after the agent has it, so a quick tool ended before.
          if (tool.status === "failed") tool.status = "denied";
        }
      }
    } else if (e.type === "turn.completed") {
      for (const row of tools.values())
        if (row.status === "running")
          row.status =
            String(e.stop_reason) === "end_turn"
              ? "done"
              : String(e.stop_reason);
      for (const row of approvals.values())
        if (!row.answered) {
          row.answered = true;
          row.text = "Request ended with this turn.";
        }
    } else if (e.type === "session.changed") {
      const text = changeWords(e);
      if (text) rows.push({ key, kind: "notice", text, tone: "info" });
    } else if (e.type === "error" || e.type === "notice")
      rows.push({
        key,
        kind: e.type,
        text: String(e.message ?? ""),
        tone:
          e.type === "error" || Array.isArray(e.git_settings)
            ? "warning"
            : "info",
      });
    else if (e.type === "usage") rows.push({ key, kind: "usage", data: e });
    else if (e.type.startsWith("review.") || e.type === "verify.started")
      rows.push({
        key,
        kind: "notice",
        text: String(e.message ?? ""),
        tone: e.type === "verify.started" ? "info" : "good",
        url: webAddress(e.url),
      });
    else if (e.type === "verify.result")
      rows.push({
        key,
        kind: e.ok === true ? "notice" : "error",
        text: String(e.message ?? ""),
        tone: e.ok === true ? "good" : "warning",
      });
  }
  return rows;
}
const moment = (event: StreamEvent) =>
  typeof event.timestamp === "number" ? event.timestamp : undefined;
/** Only addresses a browser may open; others would start something else. */
const webAddress = (url: unknown) =>
  typeof url === "string" && /^https?:\/\//i.test(url) ? url : undefined;

export type FileDiff = {
  path: string;
  lines: string[];
  added: number;
  removed: number;
};
export function splitDiff(diff: string): FileDiff[] {
  const files: FileDiff[] = [];
  let file: FileDiff | undefined;
  for (const line of diff.split("\n")) {
    if (line.startsWith("diff --git ")) {
      const path = line.match(/ b\/(.+)$/)?.[1] ?? line;
      // A file that changes its type comes twice, one after the other: it is one file.
      if (file?.path !== path) {
        file = { path, lines: [], added: 0, removed: 0 };
        files.push(file);
      }
    }
    if (file) {
      file.lines.push(line);
      if (line.startsWith("+") && !line.startsWith("+++")) file.added++;
      if (line.startsWith("-") && !line.startsWith("---")) file.removed++;
    }
  }
  return files;
}
export function activity(events: StreamEvent[], fallback: string): string {
  let state = fallback,
    failed = false;
  // The requests that this turn still needs an answer to. The next turn has its own.
  const open = new Set<string>();
  for (const e of events) {
    if (e.type === "message.user") {
      state = "running";
      failed = false;
      open.clear();
    }
    // The server calls such a turn failed too, even when it then ends normally.
    if (e.type === "error") failed = true;
    // The answer is recorded after the agent gets it, so a quick turn may have ended before.
    if (e.type === "permission.answered") {
      open.delete(String(e.request_id));
      if (state === "waiting_permission" && !open.size) state = "running";
    }
    if (e.type === "permission.requested") {
      open.add(String(e.request_id));
      state = "waiting_permission";
    }
    if (e.type === "turn.completed")
      state =
        e.stop_reason !== "end_turn"
          ? String(e.stop_reason)
          : failed
            ? "error"
            : "idle";
  }
  return state;
}

/** The newest verification in a session: running, passed or failed. */
export function latestVerify(events: StreamEvent[]): VerifyState | null {
  for (let i = events.length - 1; i >= 0; i--) {
    const e = events[i];
    if (e.type === "verify.started")
      return {
        running: true,
        ok: null,
        message: String(e.message ?? "Verifying"),
        output: "",
      };
    if (e.type === "verify.result")
      return {
        running: false,
        ok: e.ok === true,
        message: String(e.message ?? ""),
        output: String(e.output ?? ""),
      };
  }
  return null;
}
