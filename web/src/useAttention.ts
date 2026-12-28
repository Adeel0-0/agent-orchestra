import { useEffect, useMemo, useRef, useState } from "react";
import type { Api } from "./api";
import {
  isActive,
  needs,
  watch,
  type Need,
  type ProjectState,
  type Watch,
} from "./attention";
import type { Project, Run, Session } from "./types";

/** How often to look at all projects: often while an agent works, else now and then. */
const BUSY_MS = 3000,
  QUIET_MS = 20000,
  /** One answer that never comes must not end the watch. */
  LOOK_MS = 15000;

const same = (a: unknown, b: unknown) =>
  JSON.stringify(a) === JSON.stringify(b);

/** Watches the sessions and runs of every project. The server has no single list or stream
 * for them, so this asks project by project; one that can't be read keeps its last state. */
export function useAttention({
  api,
  projects,
  current,
  refreshCurrent,
  open,
  onNew,
}: {
  api: Api;
  projects: readonly Project[];
  /** The open project, which the page keeps up to date itself. */
  current: ProjectState | null;
  refreshCurrent: () => Promise<unknown>;
  open: { session: string | null; run: string | null };
  onNew: (need: Need) => void;
}): { needs: Need[]; lists: ProjectState[] } {
  const [others, setOthers] = useState<Record<string, ProjectState>>({}),
    [seen, setSeen] = useState<Watch | null>(null);
  const ids = projects.map((project) => project.id).join("\n");
  const lists = useMemo(
    () =>
      projects
        .map((project) =>
          project.id === current?.projectId ? current : others[project.id],
        )
        .filter((state) => state !== undefined),
    // The parts of `current` change only with their content.
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [projects, others, current?.projectId, current?.sessions, current?.runs],
  );
  const latest = useRef({ lists, current, refreshCurrent });
  latest.current = { lists, current, refreshCurrent };
  const plan = useRef(() => {});

  useEffect(() => {
    let stopped = false,
      timer = 0,
      looking = false;
    async function look() {
      if (looking) return;
      looking = true;
      clearTimeout(timer);
      await Promise.all(
        ids
          .split("\n")
          .filter(Boolean)
          .map(async (projectId) => {
            if (projectId === latest.current.current?.projectId) {
              await latest.current.refreshCurrent();
              return;
            }
            try {
              const [sessions, runs] = await Promise.all([
                api.request<Session[]>(
                  `/api/projects/${projectId}/sessions`,
                  "GET",
                  undefined,
                  AbortSignal.timeout(LOOK_MS),
                ),
                api.request<Run[]>(
                  `/api/projects/${projectId}/runs`,
                  "GET",
                  undefined,
                  AbortSignal.timeout(LOOK_MS),
                ),
              ]);
              const next = { projectId, sessions, runs };
              if (!stopped)
                setOthers((all) =>
                  same(all[projectId], next)
                    ? all
                    : { ...all, [projectId]: next },
                );
            } catch {
              // The last known state stays; the next look tries again.
            }
          }),
      );
      looking = false;
      plan.current();
    }
    plan.current = () => {
      clearTimeout(timer);
      // A look that is under way plans the next one itself.
      if (!stopped && !looking)
        timer = window.setTimeout(
          look,
          isActive(latest.current.lists) ? BUSY_MS : QUIET_MS,
        );
    };
    const soon = () => {
      if (!document.hidden) void look();
    };
    void look();
    window.addEventListener("focus", soon);
    document.addEventListener("visibilitychange", soon);
    return () => {
      stopped = true;
      clearTimeout(timer);
      window.removeEventListener("focus", soon);
      document.removeEventListener("visibilitychange", soon);
    };
  }, [api, ids]);

  // Work that starts just after a quiet look must not wait for the end of the long pause.
  const active = isActive(lists);
  useEffect(() => plan.current(), [active]);

  // Kept for when the user opens another project: this one is then one of the others.
  useEffect(() => {
    if (!current) return;
    setOthers((all) =>
      same(all[current.projectId], current)
        ? all
        : { ...all, [current.projectId]: current },
    );
  }, [current]);

  useEffect(() => {
    if (lists.length)
      setSeen((before) =>
        watch(before, lists, { session: open.session, run: open.run }),
      );
  }, [lists, open.session, open.run]);

  const found = useMemo(() => (seen ? needs(lists, seen) : []), [lists, seen]);
  // Say each thing once. What was there at the start is in the list, but isn't an event.
  const told = useRef<Set<string> | null>(null),
    tell = useRef(onNew);
  tell.current = onNew;
  useEffect(() => {
    if (!seen) return;
    const name = (need: Need) => `${need.key} ${need.kind} ${need.since}`;
    // A project that is being loaded has no list for a moment, so nothing is forgotten.
    const before = told.current;
    told.current = new Set([...(before ?? []), ...found.map(name)]);
    if (before)
      for (const need of found) if (!before.has(name(need))) tell.current(need);
  }, [found, seen]);
  return { needs: found, lists };
}
