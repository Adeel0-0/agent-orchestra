import { useEffect, useRef, useState } from "react";
import type { Api } from "./api";
import { keep, kept } from "./kept";
import type { StreamEvent, Theme } from "./types";
import { isFreshEvent, refresher } from "./settled";
import { changesSession, mergeEvents } from "./timeline";

const NO_EVENTS: StreamEvent[] = [];

/** The open session's events. `onSettled` asks for what they changed: once for all the old events
 * when a session opens, and soon after a change in a running one. Right after another session is chosen they are empty, never
 * the earlier session's: what the page sends depends on them. */
export function useSessionEvents(
  api: Api,
  session: string | null,
  onSettled: () => unknown,
) {
  const [view, setView] = useState<{
    session: string | null;
    events: StreamEvent[];
    connection: string;
  }>({ session: null, events: NO_EVENTS, connection: "connecting" });
  const cache = useRef(new Map<string, StreamEvent[]>()),
    callback = useRef(onSettled);
  callback.current = onSettled;
  useEffect(() => {
    if (!session) {
      setView({ session, events: NO_EVENTS, connection: "idle" });
      return;
    }
    const sid = session;
    const setEvents = (events: StreamEvent[]) =>
      setView((now) => ({ ...now, session: sid, events }));
    const setConnection = (connection: string) =>
      setView((now) => ({ ...now, session: sid, connection }));
    let stopped = false,
      socket: WebSocket | undefined,
      timer: ReturnType<typeof setTimeout> | undefined,
      attempt = 0,
      pending: StreamEvent[] = [];
    setEvents(cache.current.get(sid) ?? NO_EVENTS);
    function flush() {
      if (!pending.length) return;
      const next = mergeEvents(cache.current.get(sid) ?? [], pending);
      pending = [];
      cache.current.set(sid, next);
      if (!stopped) setEvents(next);
    }
    const refresh = refresher(() => {
      flush();
      return callback.current();
    });
    function open() {
      if (stopped) return;
      setConnection(attempt ? "reconnecting" : "connecting");
      const last = cache.current.get(sid)?.at(-1)?.seq ?? 0;
      socket = api.socket(sid, last);
      socket.onopen = () => {
        attempt = 0;
        if (!stopped) setConnection("connected");
      };
      socket.onmessage = (message) => {
        try {
          const event = JSON.parse(message.data) as StreamEvent;
          if (Number.isInteger(event.seq) && typeof event.type === "string") {
            pending.push(event);
            refresh.seen(
              changesSession(event.type),
              isFreshEvent(event, Date.now()),
            );
          }
        } catch {
          /* malformed data never becomes HTML */
        }
      };
      socket.onclose = () => {
        flush();
        if (!stopped) {
          setConnection("reconnecting");
          timer = setTimeout(open, Math.min(5000, 500 * 2 ** attempt++));
        }
      };
      socket.onerror = () => socket?.close();
    }
    open();
    const interval = setInterval(flush, 50);
    return () => {
      flush();
      stopped = true;
      refresh.stop();
      clearInterval(interval);
      clearTimeout(timer);
      socket?.close();
      if (cache.current.size > 20)
        cache.current.delete(cache.current.keys().next().value!);
    };
  }, [api, session]);
  return view.session === session
    ? { events: view.events, connection: view.connection }
    : { events: NO_EVENTS, connection: "connecting" };
}

const THEME_KEY = "orchestra-theme";
export function storedTheme(): Theme {
  const theme = kept(THEME_KEY);
  return theme === "light" || theme === "dark" ? theme : "system";
}
const darkSystem = () => matchMedia("(prefers-color-scheme: dark)");
/** Also called before the first paint, so that a dark window doesn't start with a white one. */
export function showTheme(theme: Theme) {
  document.documentElement.dataset.theme =
    theme === "system" ? (darkSystem().matches ? "dark" : "light") : theme;
}

export function useTheme() {
  const [theme, setTheme] = useState<Theme>(storedTheme);
  useEffect(() => {
    const query = darkSystem();
    const apply = () => showTheme(theme);
    apply();
    query.addEventListener("change", apply);
    keep(THEME_KEY, theme === "system" ? null : theme);
    return () => query.removeEventListener("change", apply);
  }, [theme]);
  return { theme, setTheme };
}
