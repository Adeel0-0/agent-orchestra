import { useId, useMemo, useRef, useState } from "react";
import type { Need, ProjectState } from "./attention";
import { Dialog } from "./Dialog";
import {
  found,
  matching,
  pieces,
  shortList,
  type Entry,
  type Group,
} from "./find";
import { startsHere } from "./startsHere";
import type { Project } from "./types";

/** Something the page can do, with the keys that do the same. */
export type Action = { name: string; keys?: string; run: () => void };

const GROUPS: Group[] = ["Sessions", "Actions", "Projects"];

/** One field for the sessions and runs of all projects, for projects, and for what the page
 * can do. The list is made when the words change and then stands still: what happens
 * meanwhile changes the words in a row, never the rows. */
export function Finder({
  states,
  needs,
  projects,
  actions,
  open,
  openProject,
  close,
}: {
  states: readonly ProjectState[];
  needs: readonly Need[];
  projects: readonly Project[];
  actions: readonly Action[];
  /** Opens a session or run, by its key (`attention.ts`). */
  open: (key: string, projectId: string) => void;
  openProject: (id: string) => void;
  close: () => void;
}) {
  const [query, setQuery] = useState(""),
    [active, setActive] = useState<string | null | undefined>(undefined),
    [drawn, setDrawn] = useState(0);
  const listId = useId(),
    list = useRef<HTMLDivElement>(null);
  const projectName = (id: string) =>
    projects.find((item) => item.id === id)?.name ?? "";
  const sessions = found(states, needs, projectName, Date.now() / 1000);
  const rest: Entry[] = [
    ...actions.map(({ name, keys }) => ({
      key: `a:${name}`,
      group: "Actions" as const,
      title: name,
      about: "",
      state: keys?.replaceAll("+", " ") ?? "",
      fault: false,
    })),
    ...projects.map((item) => ({
      key: `p:${item.id}`,
      group: "Projects" as const,
      title: item.name,
      about: item.path,
      state: "",
      fault: false,
    })),
  ];
  const now = new Map(
    [...sessions, ...rest].map((entry) => [entry.key, entry]),
  );
  // What was found for these words, and what each row said last, if its session is gone.
  const { shown, more } = useMemo(
    () => {
      const first = shortList(matching(sessions, query), query);
      return {
        shown: [...first.shown, ...matching(rest, query)],
        more: first.more,
      };
    },
    // Not on every answer of the server: that would move the rows.
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [query, drawn],
  );
  const keys = shown.map((entry) => entry.key);
  // The first one, until the user chose another. One that left takes the choice with it.
  const at = active === undefined ? 0 : keys.indexOf(active ?? "");
  const known = useRef<{ query: string; drawn: number; keys: Set<string> }>(
    null!,
  );
  if (known.current?.query !== query || known.current.drawn !== drawn)
    known.current = {
      query,
      drawn,
      keys: new Set(sessions.map((entry) => entry.key)),
    };
  const fresh = matching(sessions, query).filter(
    (entry) => !known.current.keys.has(entry.key),
  ).length;

  function choose(entry: Entry | undefined) {
    if (!entry) return;
    const id = entry.key.slice(2);
    close();
    if (entry.group === "Projects") openProject(id);
    else if (entry.group === "Actions")
      actions.find(({ name }) => name === id)?.run();
    else {
      const home = states.find(({ sessions, runs }) =>
        (entry.key[0] === "s" ? sessions : runs).some((item) => item.id === id),
      );
      if (home) open(entry.key, home.projectId);
    }
  }
  function move(step: number) {
    if (!keys.length) return;
    const next =
      at < 0
        ? step > 0
          ? 0
          : keys.length - 1
        : (at + step + keys.length) % keys.length;
    setActive(keys[next]);
    list.current
      ?.querySelector(`[data-at="${next}"]`)
      ?.scrollIntoView({ block: "nearest" });
  }
  function look(words: string) {
    setQuery(words);
    setActive(undefined);
    if (list.current) list.current.scrollTop = 0;
  }

  return (
    <Dialog title="Search" close={close}>
      <input
        className="finder-field"
        role="combobox"
        aria-label="Search sessions, projects and actions"
        aria-expanded="true"
        aria-controls={listId}
        aria-autocomplete="list"
        aria-activedescendant={at < 0 ? undefined : `${listId}-${at}`}
        placeholder="Search sessions, projects and actions"
        autoComplete="off"
        spellCheck={false}
        ref={startsHere}
        value={query}
        onChange={(event) => look(event.target.value)}
        onKeyDown={(event) => {
          if (event.nativeEvent.isComposing) return;
          if (event.key === "ArrowDown" || event.key === "ArrowUp") {
            event.preventDefault();
            move(event.key === "ArrowDown" ? 1 : -1);
          } else if (event.key === "Enter") {
            event.preventDefault();
            choose(shown[at]);
          }
        }}
      />
      {/* Not a stop of the Tab key: the arrows in the field scroll it. */}
      <div
        id={listId}
        ref={list}
        className="finder-list"
        role="listbox"
        aria-label="Results"
        tabIndex={-1}
      >
        {GROUPS.map((group) => {
          const rows = shown
            .map((entry, index) => ({ entry, index }))
            .filter(({ entry }) => entry.group === group);
          if (!rows.length) return null;
          return (
            <div
              role="group"
              aria-labelledby={`${listId}-${group}`}
              key={group}
            >
              <h3 id={`${listId}-${group}`} role="presentation">
                {group}
              </h3>
              {rows.map(({ entry, index }) => {
                const { title, about, state, fault } =
                  now.get(entry.key) ?? entry;
                return (
                  <div
                    key={entry.key}
                    id={`${listId}-${index}`}
                    data-at={index}
                    className="finder-row"
                    role="option"
                    aria-selected={index === at}
                    // Keeps the focus in the field.
                    onMouseDown={(event) => event.preventDefault()}
                    // Only when the pointer itself moves, not when the list does.
                    onPointerMove={(event) => {
                      if (index !== at && (event.movementX || event.movementY))
                        setActive(entry.key);
                    }}
                    onClick={() => choose(entry)}
                  >
                    <span className="finder-title">
                      <b>
                        {pieces(title, query).map((piece, part) =>
                          piece.hit ? (
                            <mark key={part}>{piece.text}</mark>
                          ) : (
                            piece.text
                          ),
                        )}
                      </b>{" "}
                      {about && <small>{about}</small>}
                    </span>
                    <span className={`finder-state ${fault ? "fault" : ""}`}>
                      {state}
                    </span>
                  </div>
                );
              })}
              {group === "Sessions" && more > 0 && (
                <p className="finder-more">
                  {more} more. {query.trim() ? "Add a word" : "Type"} to find
                  them.
                </p>
              )}
            </div>
          );
        })}
        {!shown.length && (
          <p className="finder-none">
            Nothing is called “{query.trim()}”. To look inside the conversations
            of a project, use “Search inside sessions” in the list on the left.
          </p>
        )}
      </div>
      {fresh > 0 && (
        <p className="finder-fresh">
          {fresh} more found meanwhile.{" "}
          <button
            type="button"
            className="link-button"
            onClick={() => setDrawn((count) => count + 1)}
          >
            Show
          </button>
        </p>
      )}
      <p className="unseen" role="status">
        {shown.length === 1 ? "1 result" : `${shown.length} results`}
      </p>
    </Dialog>
  );
}
