import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { ApiError, type Api } from "./api";
import { useSessionEvents } from "./hooks";
import {
  activity,
  latestVerify,
  splitDiff,
  timeline,
  type FileDiff,
} from "./timeline";
import { turns, type Turn } from "./turns";
import type { DiffResult, Run, VerifyState } from "./types";

/** How often to look at a run that goes on, and at one that couldn't be read. */
const LOOK_MS = 1500,
  RETRY_MS = 4000;
const GOES_ON = ["running", "keeping"];

const say = (error: unknown) =>
  error instanceof Error ? error.message : String(error);
const same = (a: unknown, b: unknown) =>
  JSON.stringify(a) === JSON.stringify(b);

/** One run, kept up to date while it goes on. `changed` hears of every new status. */
export function useRun(api: Api, runId: string, changed: () => void) {
  const [run, setRun] = useState<Run | null>(null),
    [lost, setLost] = useState(""),
    [error, setError] = useState(""),
    [working, setWorking] = useState(false),
    [tries, setTries] = useState(0);
  const tell = useRef(changed);
  tell.current = changed;
  const take = useCallback(
    (next: Run) => setRun((now) => (same(now, next) ? now : next)),
    [],
  );
  useEffect(() => {
    let stopped = false,
      timer = 0;
    const load = async () => {
      let wait: number | null = null;
      try {
        const next = await api.request<Run>(`/api/runs/${runId}`);
        if (stopped) return;
        take(next);
        setLost("");
        if (GOES_ON.includes(next.status)) wait = LOOK_MS;
      } catch (e) {
        if (stopped) return;
        setLost(say(e));
        // A run that isn't there won't come back; a server that is away may.
        if (!(e instanceof ApiError && e.status === 404)) wait = RETRY_MS;
      }
      if (wait !== null) timer = window.setTimeout(load, wait);
    };
    void load();
    return () => {
      stopped = true;
      clearTimeout(timer);
    };
  }, [api, runId, tries, take]);
  const status = run?.status;
  useEffect(() => {
    if (status) tell.current();
  }, [status]);
  /** Stops the run, or keeps one of its entrants. Says whether that went well. */
  async function act(path: "cancel" | "keep", body?: unknown) {
    setWorking(true);
    setError("");
    try {
      const next = await api.request<Run | { ok: boolean }>(
        `/api/runs/${runId}/${path}`,
        "POST",
        body,
      );
      take(
        "state" in next ? next : await api.request<Run>(`/api/runs/${runId}`),
      );
      return true;
    } catch (e) {
      setError(say(e));
      // The run may be another one by now: kept in another window, or merging although the
      // answer got lost.
      setTries((now) => now + 1);
      return false;
    } finally {
      setWorking(false);
    }
  }
  return {
    run,
    /** Why the last look failed; what is shown may be old then. */
    lost,
    again: () => setTries((now) => now + 1),
    error,
    forgetError: () => setError(""),
    working,
    act,
  };
}

/** One session of a run, as its events tell it. */
export type Member = {
  /** Its events are there. */
  known: boolean;
  turns: readonly Turn[];
  /** The agent works, or waits for an answer. */
  active: boolean;
  /** The project's own check, run by Orchestra. */
  check: VerifyState | null;
  /** What became of its copy, once that is decided. */
  closed: "merged" | "discarded" | null;
  offline: boolean;
};
const ACTIVE = ["running", "waiting_permission", "cancelling"];
const nothing = () => undefined;

export function useMember(api: Api, sid: string | null): Member {
  const { events, connection } = useSessionEvents(api, sid, nothing);
  const told = useMemo(() => {
    const end = events
      .filter((event) =>
        ["review.merged", "review.discarded"].includes(event.type),
      )
      .at(-1);
    return {
      known: events.length > 0,
      turns: turns(events, timeline(events)),
      active: ACTIVE.includes(activity(events, "idle")),
      check: latestVerify(events),
      closed: end
        ? end.type === "review.merged"
          ? ("merged" as const)
          : ("discarded" as const)
        : null,
    };
  }, [events]);
  const offline = connection === "reconnecting";
  return useMemo(() => ({ ...told, offline }), [told, offline]);
}

export type MemberDiff =
  | { state: "none" }
  | { state: "loading" }
  | { state: "failed"; error: string }
  | {
      state: "ready";
      files: readonly FileDiff[];
      untracked: readonly string[];
      truncated: boolean;
      /** The project had no commit to compare with. */
      noBase: boolean;
    };

/** The changes of one session. They are read when `when` is given, and again when it is
 * another one: while an agent works it is null, so nothing is asked for. */
export function useMemberDiff(
  api: Api,
  sid: string,
  when: string | null,
): [MemberDiff, () => void] {
  const [diff, setDiff] = useState<MemberDiff>({ state: "none" }),
    [tries, setTries] = useState(0);
  useEffect(() => {
    if (when === null) {
      setDiff({ state: "none" });
      return;
    }
    const abort = new AbortController();
    setDiff((now) => (now.state === "ready" ? now : { state: "loading" }));
    api
      .request<DiffResult>(
        `/api/sessions/${sid}/diff`,
        "GET",
        undefined,
        abort.signal,
      )
      .then((result) => {
        if (abort.signal.aborted) return;
        setDiff({
          state: "ready",
          files: splitDiff(result.diff),
          untracked: result.untracked,
          truncated: result.truncated,
          noBase: result.base_commit === null,
        });
      })
      .catch((e) => {
        if (!abort.signal.aborted) setDiff({ state: "failed", error: say(e) });
      });
    return () => abort.abort();
  }, [api, sid, when, tries]);
  return [diff, () => setTries((now) => now + 1)];
}
