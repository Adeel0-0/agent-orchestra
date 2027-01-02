import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type FormEvent,
} from "react";
import { flushSync } from "react-dom";
import { FolderOpen, Plus, X, MessageSquare } from "lucide-react";
import { AGENTS, agentName } from "./agents";
import { ConfirmError, type Api } from "./api";
import type {
  Project,
  Session,
  Health,
  Settings,
  DiffResult,
  ReviewState,
  Run,
  RunMember,
} from "./types";
import { useSessionEvents, useTheme } from "./hooks";
import { activity, latestVerify, splitDiff, type Entry } from "./timeline";
import { Dialog, Speaker, Spoken } from "./Dialog";
import {
  DeleteDialog,
  FolderDialog,
  ProjectsDialog,
  RecoverDialog,
  SessionDialog,
} from "./Dialogs";
import { afterSending, NOTHING, over, type Draft } from "./drafts";
import { ErrorLine } from "./ErrorLine";
import { Finder, type Action } from "./Finder";
import { RailToggle, WorkspaceHeader } from "./Header";
import { useNewLook } from "./look";
import { MessageBox } from "./MessageBox";
import { NewSession, NewSessionTitle } from "./NewSession";
import {
  cleared,
  freshTask,
  onPage,
  runBody,
  taskProblem,
  written,
  type Kind,
  type Task,
} from "./newTask";
import { AccessMenu, AgentMenu, ModelMenu } from "./Pickers";
import { Rail } from "./Rail";
import { SessionList } from "./SessionList";
import { SettingsDialog } from "./SettingsDialog";
import { Transcript } from "./Transcript";
import { nextSession, noRemoval } from "./tidy";
import { useFocusBack } from "./useFocusBack";
import { useRail } from "./useRail";
import { useRuns } from "./useRuns";
import { grant as grantWith } from "./grant";
import { asWished, granted, wishFor, type Wish, type Wishes } from "./wishes";
import { Welcome } from "./Welcome";
import { DiffPane } from "./DiffPane";
import { ReviewBar } from "./ReviewBar";
import { RunPage } from "./RunPage";
import { RunForm, RunView } from "./Runs";
import { runName } from "./runWords";
import { nextNeed, sessionKey, stableOrder, type Need } from "./attention";
import { Foot, needWords, RequestPeek } from "./Needs";
import { useAttention } from "./useAttention";
import {
  commandHelp,
  parseCommand,
  unknownCommand,
  type Command,
} from "./commands";
import { isFresh, notificationFor } from "./notify";
import { readImages, sentImages, type PendingImage } from "./images";
import { shortcut } from "./composer";
import { QueueList } from "./QueueList";
import {
  enqueue,
  lastTurnFailed,
  nextQueued,
  sendWhenFree,
  takeQueued,
  type QueuedMessage,
  type Queues,
} from "./queue";
import type { ReviewQuestion, SearchHit } from "./types";

const NOTIFY_KEY = "orchestra-notify";
function storedNotify(): boolean {
  try {
    return localStorage.getItem(NOTIFY_KEY) === "on";
  } catch {
    return false;
  }
}

const message = (error: unknown) =>
  error instanceof Error ? error.message : String(error);
/** A second press of the answer key within this time belongs to the answer before. */
const SECOND_PRESS_MS = 700,
  NOTE_MS = 9000;
const same = (a: unknown, b: unknown) =>
  JSON.stringify(a) === JSON.stringify(b);

const dropImages = (images: PendingImage[]) =>
  images.forEach((image) => URL.revokeObjectURL(image.url));

/** Where the user was before a jump to another session. */
type Place = {
  projectId: string;
  sessionId: string | null;
  /** The page of a new session was open over it. */
  page: boolean;
  title: string;
  top: number;
  file: string;
  diffTop: number;
  focus: Element | null;
  /** The page of a run that lay over it. */
  run: string | null;
};

export function App({ api }: { api: Api }) {
  const [projects, setProjects] = useState<Project[]>([]),
    [projectId, setProjectId] = useState<string | null>(null),
    [sessions, setSessions] = useState<Session[]>([]),
    [sessionId, setSessionId] = useState<string | null>(null);
  const [health, setHealth] = useState<Health[]>([]),
    [healthLoading, setHealthLoading] = useState(true),
    [loading, setLoading] = useState(true),
    [startError, setStartError] = useState(""),
    [startTry, setStartTry] = useState(0),
    // Whose sessions are in `sessions`: none while a project is being opened.
    [loadedFor, setLoadedFor] = useState<string | null>(null),
    [nativePicker, setNativePicker] = useState(false),
    [error, setError] = useState("");
  const [settings, setSettings] = useState<Settings>({
    default_player: "codex",
    permission: "edit",
    openrouter_key_present: false,
  });
  const [agent, setAgent] = useState("codex"),
    [model, setModel] = useState(""),
    [effort, setEffort] = useState<string | null>(null),
    // For a new session; an open one has its own, and `wishes` what is to change in it.
    [nextAccess, setNextAccess] = useState<string | null>(null),
    [wishes, setWishes] = useState<Wishes>({}),
    [prompt, setPrompt] = useState(""),
    [starting, setStarting] = useState(false),
    [submitting, setSubmitting] = useState(false);
  const [dialog, setDialog] = useState<
      "folder" | "settings" | "projects" | "recover" | "delete" | null
    >(null),
    [doomed, setDoomed] = useState<Session | null>(null),
    [folder, setFolder] = useState(""),
    [modalBusy, setModalBusy] = useState(false);
  // The next session, while it is only a task. In the new look it is a page over the
  // conversation, which stays as it is behind it; in the old look it is a dialog.
  const [task, setTask] = useState<Task>(() => freshTask("codex", "", "edit")),
    [taskOpen, setTaskOpen] = useState(false),
    [taskHint, setTaskHint] = useState("");
  const taskBox = useRef<HTMLTextAreaElement>(null),
    taskAgent = useRef<HTMLElement>(null),
    beforeTask = useRef<Element | null>(null);
  const [diff, setDiff] = useState<DiffResult | null>(null),
    [diffError, setDiffError] = useState(""),
    [review, setReview] = useState<ReviewState | null>(null),
    [showDiff, setShowDiff] = useState(innerWidth >= 1150),
    [filter, setFilter] = useState("");
  const composer = useRef<HTMLTextAreaElement>(null),
    agentSelect = useRef<HTMLElement>(null),
    submittedSeq = useRef(0);
  const { theme, setTheme } = useTheme(),
    isNew = useNewLook();
  // A run is a page in the new look, in the place of the conversation; else a dialog. The page
  // of a new session lies over it, and leaving that one comes back to the run.
  const [runView, setRunView] = useState<string | null>(null),
    paged = isNew && taskOpen,
    onRun = isNew && runView !== null && !paged,
    away = paged || onRun,
    afterPage = useRef<Element | null>(null);
  // Each selection has its own request generation, including A -> B -> A.
  // A slow response from an earlier selection must never replace this view.
  const projectScope = useRef({ key: projectId, request: 0 });
  const viewKey = JSON.stringify([projectId, sessionId]);
  const viewScope = useRef({ key: viewKey, request: 0 });
  if (projectScope.current.key !== projectId)
    projectScope.current = { key: projectId, request: 0 };
  if (viewScope.current.key !== viewKey)
    viewScope.current = { key: viewKey, request: 0 };
  const project = projects.find((item) => item.id === projectId),
    session = sessions.find((item) => item.id === sessionId);
  const modelsOf = (id: string) =>
    health.find((item) => item.id === id)?.models ?? [];
  // Before a project is open there is nothing to compare.
  const diffOpen = showDiff && Boolean(project);
  useFocusBack(dialog !== null || (taskOpen && !isNew));
  const rail = useRail(isNew, diffOpen && !away);
  const files = useMemo(() => splitDiff(diff?.diff ?? ""), [diff?.diff]);

  useEffect(() => {
    const narrow = matchMedia("(max-width: 1149px)");
    const collapseDiff = () => {
      if (narrow.matches) setShowDiff(false);
    };
    narrow.addEventListener("change", collapseDiff);
    return () => narrow.removeEventListener("change", collapseDiff);
  }, []);

  const refreshHealth = useCallback(async () => {
    setHealthLoading(true);
    try {
      setHealth(await api.request<Health[]>("/api/players"));
    } catch (e) {
      setError(message(e));
    } finally {
      setHealthLoading(false);
    }
  }, [api]);
  useEffect(() => {
    let live = true;
    Promise.all([
      api.request<Project[]>("/api/projects"),
      api.request<Settings>("/api/settings"),
      api.request<{ native_folder_picker: boolean }>("/api/capabilities"),
    ])
      .then(([list, preferences, capabilities]) => {
        if (!live) return;
        setProjects(list);
        setSettings(preferences);
        setAgent(preferences.default_player);
        setNativePicker(capabilities.native_folder_picker);
        if (list.length) setProjectId(list[0].id);
      })
      .catch((e) => live && setStartError(message(e)))
      .finally(() => live && setLoading(false));
    void refreshHealth();
    return () => {
      live = false;
    };
  }, [api, refreshHealth, startTry]);
  useEffect(() => {
    setSessionId(null);
    setSessions([]);
    setLoadedFor(null);
    setDiff(null);
    if (!projectId) return;
    const abort = new AbortController();
    const scope = projectScope.current;
    const request = ++scope.request;
    api
      .request<Session[]>(
        `/api/projects/${projectId}/sessions`,
        "GET",
        undefined,
        abort.signal,
      )
      .then((list) => {
        if (
          abort.signal.aborted ||
          projectScope.current !== scope ||
          scope.request !== request
        )
          return;
        setSessions(list);
        setLoadedFor(projectId);
        const goal =
          list.find((item) => item.id === wanted.current) ??
          list.find((item) => !item.archived);
        wanted.current = null;
        if (goal) {
          setSessionId(goal.id);
          takeDraft(goal.id);
        } else if (isNew) openTask(); // nothing to read here yet
      })
      .catch((e) => {
        if (!abort.signal.aborted) setError(message(e));
      });
    return () => abort.abort();
  }, [api, projectId]);
  useEffect(() => {
    if (session) {
      setAgent(session.player);
      setModel(session.model ?? "");
      setEffort(session.effort);
      setNextAccess(null);
    }
    setStarting(false);
  }, [sessionId]);
  // The open session was changed, here or in another window. In the old look the next message
  // would start a new session with the model from before.
  useEffect(() => {
    if (!session || agent !== session.player) return;
    setModel(session.model ?? "");
    setEffort(session.effort);
  }, [session?.model, session?.effort]);
  const [runs, refreshRuns] = useRuns(api, projectId);
  const [pendingImages, setPendingImages] = useState<PendingImage[]>([]);
  async function addImages(files: File[]) {
    const { added, problem } = await readImages(files, pendingImages.length);
    setError(problem);
    if (added.length) setPendingImages((list) => [...list, ...added]);
  }
  function removeImage(index: number) {
    setPendingImages((list) => {
      URL.revokeObjectURL(list[index].url);
      return list.filter((_, i) => i !== index);
    });
  }
  // What is written and not sent stays with its session: in another one it could go to the
  // wrong agent. `under` is the draft that an earlier message was put over, to be changed.
  const drafts = useRef(new Map<string, Draft>()),
    [under, setUnder] = useState<Draft | undefined>();
  const unsent = useRef<Draft>(NOTHING);
  unsent.current = { text: prompt, images: pendingImages, under };
  function putDraftAway() {
    const { text, images, under } = unsent.current;
    if (sessionId && (text || images.length || under))
      drafts.current.set(sessionId, unsent.current);
    fillBox(NOTHING);
  }
  function fillBox(draft: Draft) {
    setPrompt(draft.text);
    setPendingImages(draft.images);
    setUnder(draft.under);
    setRecalled(null);
  }
  function takeDraft(id: string) {
    const draft = drafts.current.get(id);
    if (!draft) return;
    drafts.current.delete(id);
    setPrompt((now) => now || draft.text);
    setPendingImages((now) => (now.length ? now : draft.images));
    setUnder(draft.under);
  }
  const [queues, setQueues] = useState<Queues>({}),
    [heldSessions, setHeldSessions] = useState<ReadonlySet<string>>(new Set()),
    [sendingQueued, setSendingQueued] = useState(false),
    [recalled, setRecalled] = useState<number | null>(null);
  const queueId = useRef(0),
    sendingNow = useRef(false),
    heldNow = useRef<ReadonlySet<string>>(new Set());
  const [peek, setPeek] = useState<Need | null>(null),
    [home, setHome] = useState<Place | null>(null),
    [restore, setRestore] = useState<Place | null>(null),
    [answered, setAnswered] = useState<ReadonlyMap<string, number>>(new Map()),
    [note, setNote] = useState(""),
    [spoken, setSpoken] = useState(""),
    [pointerInRail, setPointerInRail] = useState(false),
    [focusInRail, setFocusInRail] = useState(false);
  const wanted = useRef<string | null>(null),
    lastNeed = useRef<string | null>(null),
    cameFrom = useRef<Element | null>(null),
    answerKey = useRef<{ key: string; at: number } | null>(null),
    closedAt = useRef(0),
    order = useRef<string[]>([]);
  const [hint, setHint] = useState(""),
    [notify, setNotify] = useState(storedNotify),
    [searchText, setSearchText] = useState(""),
    [searchHits, setSearchHits] = useState<SearchHit[] | null>(null),
    [searchPartial, setSearchPartial] = useState(false);
  useEffect(() => {
    setHint("");
    setRecalled(null);
  }, [sessionId]);
  /** Opens a race or relay. After it, the focus is where it was, or in the message box. */
  function openRun(id: string) {
    setTaskOpen(false);
    afterPage.current = composer.current;
    setRunView(id);
  }
  function pickSession(id: string) {
    setRunView(null);
    setTaskOpen(false);
    setHome(null);
    setRestore(null);
    setPeek(null);
    if (id === sessionId) return;
    putDraftAway();
    setSessionId(id);
    takeDraft(id);
  }
  /** Opens a project; with `page` the page of a new session stays, and is about this one. */
  function openProject(id: string, page = false) {
    setTaskOpen(page);
    if (id === projectId) return;
    setRunView(null);
    setHome(null);
    setRestore(null);
    setPeek(null);
    putDraftAway();
    setProjectId(id);
  }
  /** Opens a session of any project, and leaves the keyboard in the message box. */
  function goTo(project: string, id: string) {
    afterPage.current = composer.current;
    // The message box can take the focus only when the page is gone.
    if (paged) flushSync(() => setTaskOpen(false));
    if (project === projectId) pickSession(id);
    else {
      wanted.current = id;
      openProject(project);
    }
    composer.current?.focus();
  }
  // Session search: titles, prompts and replies, after a short pause in typing.
  useEffect(() => {
    const q = searchText.trim();
    if (!projectId || q.length < 2) {
      setSearchHits(null);
      return;
    }
    let stale = false;
    // Aborting tells the server to stop searching for a query typed over.
    const abort = new AbortController();
    const timer = setTimeout(() => {
      api
        .request<{ hits: SearchHit[]; partial: boolean }>(
          `/api/projects/${projectId}/search?q=${encodeURIComponent(q)}`,
          "GET",
          undefined,
          abort.signal,
        )
        .then((res) => {
          if (stale) return;
          setSearchHits(res.hits);
          setSearchPartial(res.partial);
        })
        .catch((e) => {
          if (!stale && !abort.signal.aborted) setError(message(e));
        });
    }, 250);
    return () => {
      stale = true;
      abort.abort();
      clearTimeout(timer);
    };
  }, [api, projectId, searchText]);
  async function toggleNotify(on: boolean) {
    if (on) {
      if (typeof Notification === "undefined") {
        setError("This browser cannot show desktop notifications.");
        return;
      }
      const permission =
        Notification.permission === "granted"
          ? "granted"
          : await Notification.requestPermission();
      if (permission !== "granted") {
        setError("The browser did not allow notifications for Orchestra.");
        return;
      }
    }
    try {
      if (on) localStorage.setItem(NOTIFY_KEY, "on");
      else localStorage.removeItem(NOTIFY_KEY);
    } catch {
      // Not remembered across reloads; still works for this tab.
    }
    setNotify(on);
  }
  async function startRun(body: Record<string, unknown>) {
    if (!projectId) return;
    setModalBusy(true);
    setError("");
    try {
      const run = await api.request<Run>(
        `/api/projects/${projectId}/runs`,
        "POST",
        body,
      );
      setTask((now) => cleared(now, String(body.prompt), []));
      openRun(run.id);
      await refreshRuns();
      await refreshSessions();
    } catch (e) {
      setError(message(e));
    } finally {
      setModalBusy(false);
    }
  }
  const refreshSessions = useCallback(
    async (quiet = false) => {
      if (projectId) {
        const scope = projectScope.current;
        if (scope.key !== projectId) return;
        const request = ++scope.request;
        try {
          const list = await api.request<Session[]>(
            `/api/projects/${projectId}/sessions`,
          );
          if (projectScope.current === scope && scope.request === request)
            setSessions((shown) => (same(shown, list) ? shown : list));
        } catch (e) {
          if (
            !quiet &&
            projectScope.current === scope &&
            scope.request === request
          )
            setError(message(e));
        }
      }
    },
    [api, projectId],
  );
  const refreshDiff = useCallback(async () => {
    if (sessionId) {
      const scope = viewScope.current;
      if (scope.key !== JSON.stringify([projectId, sessionId])) return;
      const request = ++scope.request;
      try {
        const result = await api.request<DiffResult>(
          `/api/sessions/${sessionId}/diff`,
        );
        if (viewScope.current === scope && scope.request === request) {
          setDiff(result);
          setDiffError("");
        }
      } catch (e) {
        // Said in the Changes panel, beside what it is about.
        if (viewScope.current === scope && scope.request === request)
          setDiffError(message(e));
      }
    }
  }, [api, projectId, sessionId]);
  useEffect(() => {
    setDiff(null);
    setDiffError("");
    void refreshDiff();
  }, [refreshDiff]);
  const refreshReview = useCallback(async () => {
    if (!sessionId) return;
    const scope = viewScope.current;
    if (scope.key !== JSON.stringify([projectId, sessionId])) return;
    try {
      const result = await api.request<ReviewState>(
        `/api/sessions/${sessionId}/review`,
      );
      if (viewScope.current === scope) setReview(result);
    } catch {
      if (viewScope.current === scope) setReview(null);
    }
  }, [api, projectId, sessionId]);
  useEffect(() => {
    setReview(null);
    void refreshReview();
  }, [refreshReview]);
  // Not while another project opens: its first list, which chooses the session, is on its way,
  // and a newer request for the same list would take its place.
  const settled = () =>
    loadedFor === projectId
      ? Promise.all([refreshSessions(), refreshDiff(), refreshReview()])
      : undefined;
  const { events, connection } = useSessionEvents(api, sessionId, settled);
  const verify = latestVerify(events);
  // Desktop notifications for the open session while the tab is in the background.
  // Events already in the transcript when a session opens are never announced.
  const announced = useRef<{
    sid: string | null;
    seq: number;
    openedAt: number;
  }>({ sid: null, seq: 0, openedAt: 0 });
  useEffect(() => {
    const last = events.at(-1)?.seq ?? 0;
    const seen = announced.current;
    if (seen.sid !== sessionId) {
      // Server timestamps are seconds; allow a little clock skew.
      announced.current = {
        sid: sessionId,
        seq: last,
        openedAt: Date.now() / 1000 - 2,
      };
      return;
    }
    const canShow =
      notify &&
      document.hidden &&
      typeof Notification !== "undefined" &&
      Notification.permission === "granted";
    if (canShow)
      for (const e of events) {
        if (!isFresh(e, seen.seq, seen.openedAt)) continue;
        const notice = notificationFor(e, session?.title ?? "Orchestra");
        if (notice)
          new Notification(notice.title, {
            body: notice.body,
            tag: `${sessionId}-${e.seq}`,
          });
      }
    announced.current = { ...seen, seq: Math.max(seen.seq, last) };
  }, [events, sessionId, notify, session?.title]);
  async function act(
    action: string,
    extra: Record<string, unknown> = {},
  ): Promise<boolean | ReviewQuestion> {
    if (!sessionId) return false;
    setError("");
    try {
      await api.request(`/api/sessions/${sessionId}/review`, "POST", {
        action,
        ...extra,
      });
      return true;
    } catch (e) {
      if (e instanceof ConfirmError)
        return { text: e.message, confirm: e.confirm };
      setError(message(e));
      return false;
    } finally {
      void refreshReview();
      void refreshDiff();
      void refreshSessions().catch(() => undefined);
    }
  }
  useEffect(() => {
    const last = events.at(-1);
    // A change goes to the server just before its message, and isn't the start of the turn.
    if (last?.type === "session.changed") return;
    if ((last?.seq ?? 0) > submittedSeq.current) setStarting(false);
  }, [events]);
  const currentStatus = activity(events, session?.status ?? "idle"),
    busy =
      starting ||
      ["running", "waiting_permission", "cancelling"].includes(currentStatus);
  // A message without an open session starts one with the saved default.
  const closed =
      session?.status === "merged" || session?.status === "discarded",
    needsRecovery = ["interrupted", "cleanup_failed"].includes(
      session?.status ?? "",
    ),
    changedBackend = Boolean(
      session &&
        (agent !== session.player ||
          (!isNew && model.trim() !== (session.model ?? ""))),
    ),
    // In the new look a choice changes the open session, and only another agent needs a new one.
    ours = isNew && session && !changedBackend && !closed ? session : null,
    wish = sessionId ? wishes[sessionId] : undefined,
    asked = ours && asWished(ours, wish),
    chosen = asked
      ? { model: asked.model ?? "", effort: asked.effort }
      : { model, effort },
    access =
      asked?.permission ??
      nextAccess ??
      session?.permission ??
      settings.permission;
  function choose(part: Wish) {
    if (ours) {
      setWishes((now) =>
        wishFor(now, ours.id, ours, part, granting.current.has(ours.id)),
      );
      return;
    }
    if (part.model !== undefined) setModel(part.model ?? "");
    if (part.effort !== undefined) setEffort(part.effort);
    if (part.permission !== undefined) setNextAccess(part.permission);
  }
  // Told to the server when no turn runs, else before the next message: a turn goes on as it
  // began. One request at a time for each session.
  const wishesNow = useRef(wishes),
    sessionsNow = useRef(sessions),
    granting = useRef(new Map<string, Promise<void>>());
  wishesNow.current = wishes;
  sessionsNow.current = sessions;
  const grant = (sid: string) =>
    grantWith(
      granting.current,
      {
        wish: (id) => wishesNow.current[id],
        send: (id, wish) =>
          api.request<Session>(`/api/sessions/${id}`, "PATCH", wish),
        settled(id, sent, next) {
          // A list that was asked for before the change would bring the old session back.
          if (next) ++projectScope.current.request;
          // What waits was written for the choice that was refused.
          else hold(id, true);
          const now = next ?? sessionsNow.current.find((one) => one.id === id);
          flushSync(() => {
            if (next)
              setSessions((list) =>
                list.map((item) => (item.id === id ? next : item)),
              );
            setWishes((all) => granted(all, id, sent, now));
          });
        },
      },
      sid,
    );
  // The old look has no place that shows a choice that waits.
  useEffect(() => {
    if (!isNew) setWishes({});
  }, [isNew]);
  useEffect(() => {
    if (!wish || busy || !sessionId) return;
    grant(sessionId).catch((e) => setError(message(e)));
  }, [wish, busy, sessionId]);

  async function addProject(path: string) {
    if (!path.trim()) return;
    setModalBusy(true);
    try {
      const added = await api.request<Project>("/api/projects", "POST", {
        path: path.trim(),
      });
      setProjects(await api.request<Project[]>("/api/projects"));
      openProject(added.id, paged);
      setDialog(null);
      setFolder("");
      rail.chosen();
    } catch (e) {
      setError(message(e));
    } finally {
      setModalBusy(false);
    }
  }
  async function openFolder() {
    setError("");
    if (nativePicker) {
      setModalBusy(true);
      try {
        const result = await api.request<{ path: string | null }>(
          "/api/folders/pick",
          "POST",
          {},
        );
        if (result.path) await addProject(result.path);
      } catch (e) {
        setError(message(e));
      } finally {
        setModalBusy(false);
      }
    } else setDialog("folder");
  }
  /** Starts a new session: the page, or in the old look its dialog. What was written there and
   * not sent is still there. */
  function openTask(kind?: Kind) {
    if (!projectId) {
      void openFolder();
      return;
    }
    if (!paged) beforeTask.current = document.activeElement;
    setPeek(null);
    setError("");
    setTaskHint("");
    setTask((now) =>
      paged || (isNew && written(now))
        ? { ...now, kind: kind ?? now.kind }
        : {
            ...now,
            kind: kind ?? "one",
            agent: agent || settings.default_player,
            model: chosen.model,
            effort: agent ? chosen.effort : null,
            access: settings.permission,
            separate: false,
          },
    );
    setTaskOpen(true);
    taskBox.current?.focus(); // when it was open already
  }
  /** Back to what is behind the page, and to the place the user came from. */
  function leaveTask() {
    flushSync(() => setTaskOpen(false));
    const before = beforeTask.current;
    if (
      before instanceof HTMLElement &&
      before !== document.body &&
      before.checkVisibility({ checkVisibilityCSS: true })
    )
      before.focus({ preventScroll: true });
    else composer.current?.focus();
  }
  // An empty page doesn't become a dialog when the look changes under it.
  useEffect(() => {
    if (!isNew) setTaskOpen((open) => open && written(task));
  }, [isNew]);
  /** Start: the session and its first message, or the run. */
  async function startTask() {
    setTaskHint("");
    setError("");
    const command = onPage(parseCommand(task.text), task);
    if (command) {
      setError(command.error ?? "");
      setTaskHint(command.hint ?? "");
      setTask((now) => ({ ...now, ...command.change }));
      return;
    }
    const problem = taskProblem(task);
    if (problem) {
      setError(problem);
      return;
    }
    if (task.kind !== "one") {
      await startRun(runBody(task));
      return;
    }
    const { text, images } = task;
    await deliver(text, [...images], { ...task, leave: true }, () => {
      setTaskOpen(false);
      setTask((now) => cleared(now, text, images));
    });
  }
  /** The old look's way: a session without a message. */
  async function createEmpty() {
    setModalBusy(true);
    try {
      await createSession(task);
      setTaskOpen(false);
      // Written in the new look: it goes on in the message box.
      if (written(task) && !prompt && !pendingImages.length) {
        setPrompt(task.text);
        setPendingImages([...task.images]);
        setTask((now) => cleared(now, task.text, task.images));
      }
      composer.current?.focus();
    } catch (e) {
      setError(message(e));
    } finally {
      setModalBusy(false);
    }
  }
  async function addTaskImages(files: File[]) {
    const { added, problem } = await readImages(files, task.images.length);
    setError(problem);
    if (added.length)
      setTask((now) => ({ ...now, images: [...now.images, ...added] }));
  }
  function removeTaskImage(index: number) {
    URL.revokeObjectURL(task.images[index].url);
    setTask((now) => ({
      ...now,
      images: now.images.filter((_, at) => at !== index),
    }));
  }
  async function createSession({
    agent: player,
    model: wantedModel,
    effort: wantedEffort,
    access: permission,
    separate,
    leave,
  }: Pick<Task, "agent" | "model" | "effort" | "access" | "separate"> & {
    /** What is written in the session that is open now stays there. */
    leave?: boolean;
  }): Promise<Session> {
    if (!projectId) throw new Error("Open a project first.");
    if (player === "openrouter" && !wantedModel.trim())
      throw new Error("Choose an OpenRouter model.");
    const scope = viewScope.current;
    const created = await api.request<Session>(
      `/api/projects/${projectId}/sessions`,
      "POST",
      {
        player,
        model: wantedModel.trim() || null,
        permission,
        ...(wantedEffort ? { effort: wantedEffort } : {}),
        ...(separate ? { isolated: true } : {}),
      },
    );
    if (viewScope.current !== scope)
      throw new Error(
        "Selection changed. The empty session was saved in its original project; select it there to continue.",
      );
    // Invalidate a list request started before this session was created.
    ++projectScope.current.request;
    if (leave) putDraftAway();
    setSessions((list) => [created, ...list]);
    setSessionId(created.id);
    setRunView(null);
    setAgent(created.player);
    setModel(created.model ?? "");
    return created;
  }
  function runCommand(command: Command) {
    setError("");
    setHint("");
    switch (command.kind) {
      case "new":
        openTask();
        break;
      case "stop":
        if (busy) void stop();
        else setHint("Nothing is running.");
        break;
      case "verify":
        if (session) void act("verify");
        else setError("Open a session first.");
        break;
      case "model":
        if (busy && !isNew)
          setHint("Wait for this turn before you change the model.");
        else if (command.arg && isNew) {
          choose({ model: command.arg, effort: null });
          setHint(`Model set to ${command.arg}.`);
        } else if (command.arg) {
          setModel(command.arg);
          setHint(
            `Model set to ${command.arg}; your next message starts a new session with it.`,
          );
        } else setHint("Usage: /model <model id>");
        break;
      case "help":
        setHint(commandHelp());
        break;
      case "unknown":
        setError(unknownCommand(command.arg));
        break;
    }
  }
  async function submit(event?: FormEvent) {
    event?.preventDefault();
    const command = parseCommand(prompt);
    if (command.kind !== "none") {
      // Commands act on the workspace and are never sent to the agent. An unknown
      // one keeps the text, so a prompt like "/tmp is full" is not lost.
      if (command.kind !== "unknown") setPrompt("");
      runCommand(command);
      return;
    }
    if (!prompt.trim() || submitting) return;
    const text = prompt,
      images = pendingImages;
    if (busy) {
      if (!sessionId) return;
      setQueues((all) =>
        enqueue(all, sessionId, { id: ++queueId.current, text, images }),
      );
      fillBox(afterSending(unsent.current, { text, images }));
      return;
    }
    const isFresh = !session || changedBackend || closed;
    await deliver(
      text,
      images,
      isFresh
        ? {
            agent,
            ...chosen,
            access,
            separate: Boolean(session?.worktree),
          }
        : null,
      () => {
        // The box is free for the next message at once. What was added since stays. A draft
        // that lay under an earlier message stays with its own session.
        const { under, ...now } = unsent.current;
        if (under && isFresh && sessionId) drafts.current.set(sessionId, under);
        fillBox(afterSending(isFresh ? now : unsent.current, { text, images }));
      },
    );
  }
  /** The user's last message, as it was sent. Null, and said, when its images can't be read. */
  async function sentBefore(row: Entry): Promise<Draft | null> {
    const scope = viewScope.current;
    try {
      const images = await sentImages(api, sessionId!, row.images ?? []);
      if (viewScope.current === scope) return { text: row.text ?? "", images };
      dropImages(images);
    } catch {
      if (viewScope.current === scope)
        setError("The images of that message can’t be read any more.");
    }
    return null;
  }
  async function sendAgain(row: Entry) {
    if (sending) return;
    setError("");
    setSubmitting(true);
    const before = await sentBefore(row);
    if (!before) {
      setSubmitting(false);
      return;
    }
    if (await deliver(before.text, before.images, null, () => {}))
      setHint("Sent again as a new message. What the agent did before stays.");
  }
  async function editAgain(row: Entry) {
    setError("");
    // When it is in the box already, what was changed in it stays.
    const before = unsent.current.under ? null : await sentBefore(row);
    if (before && unsent.current.under) dropImages(before.images);
    else if (before) {
      fillBox(over(unsent.current, before));
      setSpoken(
        "Your last message is in the message box. It will be sent as a new one.",
      );
    }
    composer.current?.focus();
  }
  function leaveEdit() {
    dropImages(pendingImages);
    fillBox(under ?? NOTHING);
    composer.current?.focus();
  }
  /** Sends a message, to a new session when `fresh` says how it should be. What can't be sent
   * is not lost: it goes into the message box, or waits in its own session. Says whether the
   * server has it. */
  async function deliver(
    text: string,
    images: PendingImage[],
    fresh: Parameters<typeof createSession>[0] | null,
    taken: () => void,
  ): Promise<boolean> {
    setError("");
    setHint("");
    setSubmitting(true);
    const scope = projectScope.current;
    try {
      const active = fresh ? await createSession(fresh) : session!;
      if (projectScope.current !== scope) return false;
      taken();
      hold(active.id, false);
      const view = JSON.stringify([active.project_id, active.id]);
      try {
        await send(active.id, text, images);
      } catch (e) {
        if (viewScope.current.key === view) {
          setPrompt((now) => (now ? `${text}\n\n${now}` : text));
          setPendingImages((now) => [...images, ...now]);
        } else {
          // Another session is open: the message waits in its own.
          const sid = active.id;
          hold(sid, true);
          setQueues((all) =>
            enqueue(all, sid, { id: ++queueId.current, text, images }),
          );
        }
        throw e;
      }
      composer.current?.focus();
      return true;
    } catch (e) {
      setError(message(e));
      setStarting(false);
      return false;
    } finally {
      setSubmitting(false);
    }
  }
  function writePrompt(text: string) {
    setPrompt(text);
    setRecalled(null);
  }
  /** Starts a turn. The images are let go only when the server has them. */
  async function send(sid: string, text: string, images: PendingImage[]) {
    submittedSeq.current = sid === sessionId ? (events.at(-1)?.seq ?? 0) : 0;
    setStarting(true);
    // Not an ApiError: the queue tries those again, and the message would go out without the
    // change that was refused, for example with more access than the user chose.
    await grant(sid).catch((e) => {
      throw new Error(message(e));
    });
    if (heldNow.current.has(sid))
      throw new Error("Stopped before the message was sent.");
    await api.request(`/api/sessions/${sid}/messages`, "POST", {
      prompt: text,
      ...(images.length
        ? {
            images: images.map(({ media_type, data }) => ({
              media_type,
              data,
            })),
          }
        : {}),
    });
    dropImages(images);
    await refreshSessions();
  }
  /** Keeps a session's queue until the user sends it, or lets it go on. */
  function hold(sid: string, on: boolean) {
    const next = new Set(heldNow.current);
    if (on) next.add(sid);
    else next.delete(sid);
    heldNow.current = next;
    setHeldSessions(next);
  }
  /** Sends a waiting message. When that fails, the queue waits for the user. */
  async function sendQueued(sid: string, next: QueuedMessage) {
    if (sendingNow.current) return;
    sendingNow.current = true;
    setSendingQueued(true);
    hold(sid, false);
    const stopped = () => heldNow.current.has(sid);
    try {
      const sent = await sendWhenFree(
        () => send(sid, next.text, next.images),
        stopped,
      );
      if (sent) {
        setQueues((all) => takeQueued(all, sid, next.id));
        // Stop was pressed while the message was on its way.
        if (stopped()) await api.request(`/api/sessions/${sid}/cancel`, "POST");
      } else setStarting(false);
    } catch (e) {
      hold(sid, true);
      setStarting(false);
      setError(message(e));
    } finally {
      sendingNow.current = false;
      setSendingQueued(false);
    }
  }
  const queue = (sessionId && queues[sessionId]) || [],
    connected = connection === "connected" && events.length > 0,
    held =
      Boolean(sessionId && heldSessions.has(sessionId)) ||
      lastTurnFailed(events);
  const sending = busy || submitting || sendingQueued;
  const next = nextQueued(queue, {
    status: currentStatus,
    busy: sending,
    connected,
    held,
  });
  useEffect(() => {
    if (next && sessionId) void sendQueued(sessionId, next);
  }, [next, sessionId]);
  const sentPrompts = useMemo(
    () =>
      events
        .filter((event) => event.type === "message.user")
        .map((event) => String(event.text ?? "")),
    [events],
  );
  async function stop() {
    if (!sessionId) return;
    // Before the request: the turn may end by itself in the meantime.
    hold(sessionId, true);
    try {
      await api.request(`/api/sessions/${sessionId}/cancel`, "POST");
      setStarting(false);
      void settled();
    } catch (e) {
      setError(message(e));
    }
  }
  async function recover() {
    if (!sessionId) return;
    setDialog(null);
    try {
      await api.request(`/api/sessions/${sessionId}/cancel`, "POST", {
        confirm_stopped: true,
      });
      void settled();
    } catch (e) {
      setError(message(e));
    }
  }
  /** Opens what comes after a session that leaves the list, when it was the open one. */
  function leaveSession(id: string) {
    if (id !== sessionId) return;
    const next = nextSession(listed, id);
    if (next) pickSession(next.id);
    else {
      putDraftAway();
      setSessionId(null);
      if (isNew) openTask();
    }
  }
  /** A project is out of the list; when it was the open one, the next one opens. */
  function leaveProject(item: Project) {
    const left = projects.filter((other) => other.id !== item.id);
    setProjects(left);
    if (item.id !== projectId) return;
    if (left.length) openProject(left[0].id);
    else {
      putDraftAway();
      setTaskOpen(false);
      setRunView(null);
      setProjectId(null);
    }
  }
  // While the server answers, the user may have gone elsewhere or written something: what
  // follows an answer looks at how things are then, not at how they were.
  const leaveNow = useRef(leaveSession),
    projectGone = useRef(leaveProject);
  leaveNow.current = leaveSession;
  projectGone.current = leaveProject;
  /** A list that was asked for before a change would undo it. Another project's list may be on
   * its way by now, and that one is needed. */
  function dropOldLists(scope: typeof projectScope.current) {
    if (projectScope.current === scope) ++scope.request;
  }
  /** What had the focus is gone with its row. */
  const keepFocus = () =>
    requestAnimationFrame(() => {
      if (document.activeElement === document.body) composer.current?.focus();
    });
  async function changeSession(item: Session, change: Partial<Session>) {
    const scope = projectScope.current;
    setError("");
    try {
      const changed = await api.request<Session>(
        `/api/sessions/${item.id}`,
        "PATCH",
        change,
      );
      dropOldLists(scope);
      setSessions((list) =>
        list.map((other) => (other.id === item.id ? changed : other)),
      );
      return true;
    } catch (e) {
      setError(message(e));
      return false;
    }
  }
  async function archive(item: Session, archived: boolean) {
    if (!(await changeSession(item, { archived }))) return;
    setSpoken(`${item.title}: ${archived ? "archived" : "back in the list"}.`);
    if (archived) {
      leaveNow.current(item.id);
      keepFocus();
    }
  }
  async function deleteSession(item: Session) {
    const scope = projectScope.current;
    setError("");
    setModalBusy(true);
    try {
      await api.request(`/api/sessions/${item.id}`, "DELETE");
      dropOldLists(scope);
      setDialog(null);
      leaveNow.current(item.id);
      // After it was left, which keeps what was written there.
      const draft = drafts.current.get(item.id);
      dropImages([...(draft?.images ?? []), ...(draft?.under?.images ?? [])]);
      drafts.current.delete(item.id);
      queues[item.id]?.forEach((one) => dropImages(one.images));
      setQueues(({ [item.id]: _, ...others }) => others);
      setSessions((list) => list.filter((other) => other.id !== item.id));
      setSpoken(`${item.title}: deleted.`);
      keepFocus();
    } catch (e) {
      setError(message(e));
    } finally {
      setModalBusy(false);
    }
  }
  async function removeProject(item: Project) {
    setError("");
    try {
      await api.request(`/api/projects/${item.id}`, "DELETE");
    } catch (e) {
      setError(message(e));
      return;
    }
    projectGone.current(item);
    setSpoken(`${item.name}: removed from the list.`);
    keepFocus();
  }
  const projectName = (id: string) =>
    projects.find((item) => item.id === id)?.name ?? "";
  const current = useMemo(
    () =>
      projectId && loadedFor === projectId
        ? { projectId, sessions, runs }
        : null,
    [projectId, loadedFor, sessions, runs],
  );
  const { needs, lists } = useAttention({
    api,
    projects,
    current,
    refreshCurrent: () => Promise.all([refreshSessions(true), refreshRuns()]),
    // Behind a page nobody sees the open session.
    open: { session: away ? null : sessionId, run: paged ? null : runView },
    onNew: (need) => {
      const own = need.sessionId === sessionId;
      if (own && !away) return; // the open session tells its own
      setSpoken(
        `${needWords(need)}.${need.kind === "approval" && !dialog && (!runView || isNew) ? " Press F8 to open the request." : ""}`,
      );
      if (
        !own &&
        notify &&
        document.hidden &&
        typeof Notification !== "undefined" &&
        Notification.permission === "granted"
      )
        // Only the title: what an agent wants to do doesn't belong on a lock screen.
        new Notification(needWords(need), { tag: `${need.key}-${need.since}` });
    },
  });
  const attention = needs.filter(
    // An answer takes a moment to reach the list; until then it isn't asked again.
    (need) => need.kind !== "approval" || answered.get(need.key) !== need.since,
  );
  const openedRun = runs.find((run) => run.id === runView),
    openedTitle = openedRun ? runName(openedRun).title : "Run";
  function visit(need: Need) {
    lastNeed.current = need.key;
    rail.close();
    if (need.runId) {
      closePeek();
      openRun(need.runId);
    } else if (need.sessionId === sessionId && !away) {
      closePeek();
      document
        .querySelector<HTMLElement>(
          ".transcript .approval:not(.answered), .recovery-banner button",
        )
        ?.focus();
    } else if (need.kind === "approval") {
      if (!peek) cameFrom.current = document.activeElement;
      setPeek(need);
    } else {
      const lines = document.querySelector<HTMLElement>(".changes .diff-view");
      const place: Place | null =
        home ??
        (projectId && (session || away)
          ? {
              projectId,
              sessionId: session?.id ?? null,
              page: paged,
              title: onRun
                ? openedTitle
                : paged || !session
                  ? "New session"
                  : session.title,
              top: document.querySelector(".transcript")?.scrollTop ?? 0,
              file: lines?.dataset.file ?? "",
              diffTop: lines?.scrollTop ?? 0,
              focus: document.activeElement,
              run: isNew ? runView : null,
            }
          : null);
      goTo(need.projectId, need.sessionId!);
      setHome(place);
    }
  }
  /** The request of an entrant, also when the list doesn't have it yet. */
  const requestOf = (run: Run, { session_id: sid, player }: RunMember) =>
    visit(
      attention.find((need) => need.key === sessionKey(sid)) ?? {
        key: sessionKey(sid),
        kind: "approval",
        projectId: run.project_id,
        sessionId: sid,
        player,
        title:
          sessions.find((item) => item.id === sid)?.title ?? runName(run).title,
        since: 0,
      },
    );
  function goBack() {
    if (!home) return;
    if (home.sessionId) goTo(home.projectId, home.sessionId);
    else openProject(home.projectId);
    setRestore(home);
    if (home.run) openRun(home.run);
    if (home.page) setTaskOpen(true);
    if (home.focus instanceof HTMLElement && home.focus.isConnected)
      home.focus.focus({ preventScroll: true });
  }
  /** Closes the request on screen. A late answer names its own, and leaves another alone. */
  const peekNow = useRef<Need | null>(null);
  peekNow.current = peek;
  function closePeek(key = peekNow.current?.key) {
    if (!peekNow.current || peekNow.current.key !== key) return;
    setPeek(null);
    if (cameFrom.current instanceof HTMLElement && cameFrom.current.isConnected)
      cameFrom.current.focus({ preventScroll: true });
    // The button that opened it is gone when its request is answered.
    else document.querySelector<HTMLElement>(".run-page")?.focus();
  }
  /** Every request waits for its own F8: after an answer the user is back where they were. */
  function afterAnswer(
    key: string,
    title: string,
    allow: boolean,
    record: string,
    byKey: boolean,
  ) {
    answerKey.current = byKey
      ? { key: allow ? "a" : "d", at: Date.now() }
      : null;
    const since = attention.find((need) => need.key === key)?.since;
    if (since !== undefined) setAnswered((all) => new Map(all).set(key, since));
    setNote(`${allow ? "Allowed" : "Denied"} ${record} · ${title}`);
  }
  useEffect(() => {
    if (!note) return;
    const timer = setTimeout(() => setNote(""), NOTE_MS);
    return () => clearTimeout(timer);
  }, [note]);
  const railInUse = pointerInRail || focusInRail;
  const ids = sessions.map((item) => item.id);
  order.current = railInUse ? stableOrder(order.current, ids) : ids;
  const listed = order.current
    .map((id) => sessions.find((item) => item.id === id))
    .filter((item) => item !== undefined);
  useEffect(() => {
    function shortcut(event: KeyboardEvent) {
      const last = answerKey.current;
      if (
        last?.key === event.key.toLowerCase() &&
        Date.now() - last.at < SECOND_PRESS_MS &&
        !(event.ctrlKey || event.metaKey || event.altKey)
      ) {
        event.preventDefault();
        return;
      }
      answerKey.current = null;
      // Escape and Enter belong to the input method while it composes text.
      if (event.isComposing) return;
      const over = dialog || (!isNew && (runView || taskOpen));
      // The line at the foot shows beside these two, so its key works there too.
      if (
        event.key === "F8" &&
        isNew &&
        (dialog === "projects" || dialog === "settings")
      )
        closeDialog();
      else if (
        dialog === "projects" &&
        isNew &&
        (event.ctrlKey || event.metaKey) &&
        event.key.toLowerCase() === "k"
      ) {
        // The key that opened the search closes it; the browser's own would open there.
        event.preventDefault();
        closeDialog();
        return;
      } else if (over) {
        if (event.key === "Escape") closedAt.current = Date.now();
        return;
      }
      if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "n") {
        event.preventDefault();
        openTask();
      }
      if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "k") {
        event.preventDefault();
        setDialog("projects");
      }
      if ((event.ctrlKey || event.metaKey) && event.key === ",") {
        event.preventDefault();
        setDialog("settings");
      }
      if (
        (event.ctrlKey || event.metaKey) &&
        event.shiftKey &&
        event.key.toLowerCase() === "p" &&
        !onRun
      ) {
        event.preventDefault();
        (paged ? taskAgent : agentSelect).current?.focus();
      }
      if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "o") {
        event.preventDefault();
        void openFolder();
      }
      if (event.key === "F8") {
        event.preventDefault();
        const next = nextNeed(attention, peek?.key ?? lastNeed.current);
        if (next) visit(next);
        return;
      }
      if (event.altKey && event.key === "ArrowLeft" && (onRun || home)) {
        event.preventDefault();
        if (onRun) setRunView(null);
        else goBack();
        return;
      }
      // The menu itself takes this key, unless nothing in it has the focus.
      const menu = document.querySelector<HTMLElement>(".menu:popover-open");
      if (event.key === "Escape" && menu) {
        event.preventDefault();
        closedAt.current = Date.now();
        menu.hidePopover();
        return;
      }
      if (event.key === "Escape" && rail.over) {
        event.preventDefault();
        closedAt.current = Date.now();
        rail.close();
        return;
      }
      if (event.key === "Escape" && peek) {
        event.preventDefault();
        closedAt.current = Date.now();
        closePeek();
        return;
      }
      if (event.key === "Escape" && away) {
        event.preventDefault();
        closedAt.current = Date.now();
        if (paged) leaveTask();
        else setRunView(null);
        return;
      }
      if (event.key === "Escape" && busy) {
        event.preventDefault();
        // Escape has just closed what was on top. A second press in a hurry must not stop the
        // agent behind it. The old look has always done that.
        if (
          isNew &&
          (event.repeat || Date.now() - closedAt.current < SECOND_PRESS_MS)
        )
          return;
        void stop();
      }
    }
    window.addEventListener("keydown", shortcut);
    return () => window.removeEventListener("keydown", shortcut);
  });
  const available = health.filter((item) => item.ready).length;
  /** At once, so that the browser has given the focus back before anything else asks for it. */
  const closeDialog = () => flushSync(() => setDialog(null));
  const keys: [string, string][] = rail.over
    ? [["Esc", "Close"]]
    : dialog === "projects"
      ? [
          ["Enter", "Open"],
          ["Esc", "Close"],
        ]
      : dialog === "settings"
        ? [["Esc", "Close"]]
        : peek
          ? [["Esc", "Later"]]
          : paged
            ? [
                ["Esc", "Back"],
                ["Shift Enter", "New line"],
              ]
            : onRun
              ? [["Esc", "Back"]]
              : busy
                ? [
                    ["Enter", "Queue"],
                    ["Esc", "Stop"],
                  ]
                : [
                    ["Enter", "Send"],
                    ["/help", "Commands"],
                  ];
  /** What the page can do, for the search. */
  const isDark = document.documentElement.dataset.theme === "dark";
  const openFolderAction: Action = {
      name: "Open folder",
      keys: shortcut("O"),
      run: () => void openFolder(),
    },
    pageActions: Action[] = [
      { name: "New session", keys: shortcut("N"), run: () => openTask("one") },
      { name: "Start a race", run: () => openTask("race") },
      { name: "Start a relay", run: () => openTask("relay") },
      openFolderAction,
      ...(away
        ? []
        : [
            {
              name: showDiff ? "Hide changes" : "Show changes",
              run: () => setShowDiff((value) => !value),
            },
          ]),
      {
        name: rail.shown
          ? "Hide the list of sessions"
          : "Show the list of sessions",
        run: rail.toggle,
      },
    ];
  const actions: Action[] = [
    ...(project ? pageActions : [openFolderAction]),
    {
      name: isDark ? "Use the light theme" : "Use the dark theme",
      run: () => setTheme(isDark ? "light" : "dark"),
    },
    { name: "Settings", keys: shortcut(","), run: () => setDialog("settings") },
  ];
  async function saveDefault(change: Partial<Settings>) {
    try {
      setSettings(await api.request<Settings>("/api/settings", "PUT", change));
    } catch (e) {
      setError(message(e));
    }
  }
  // These say it themselves, and what was read there isn't said again behind them.
  const saysError =
      dialog === "folder" || dialog === "settings" || dialog === "delete",
    pageError = isNew && saysError ? "" : error;
  const leaveDialog = () => {
    setDialog(null);
    if (isNew && saysError) setError("");
  };
  const firstRun = isNew && !loading && !startError && !project;
  // The events end with the last turn; what came of the session after it, the list knows.
  const shownStatus =
    isNew &&
    session &&
    ["merged", "discarded", "interrupted", "cleanup_failed"].includes(
      session.status,
    )
      ? session.status
      : currentStatus;
  // Said under the message box; the usual line is in the foot in the new look.
  const later = busy
    ? "This turn goes on as it began. A change holds from the next one."
    : undefined;
  const tip = changedBackend
    ? "This starts a new session. It won’t see this conversation."
    : connection === "reconnecting"
      ? "Reconnecting. Your agent continues working."
      : hint;
  /** What is chosen in the drawer opens over the page, not behind the drawer. */
  const leaveDrawer = () => {
    if (rail.over) rail.close();
  };
  const fromRail = (open: () => void) => () => {
    leaveDrawer();
    open();
  };
  return (
    <Spoken.Provider value={spoken}>
      <div
        className="workspace"
        data-page={
          firstRun ? "first" : paged ? "new" : onRun ? "run" : undefined
        }
        data-nav={rail.shown && !firstRun}
        data-over={rail.over || undefined}
        data-diff={diffOpen}
      >
        {isNew && !firstRun && <RailToggle toggle={rail.toggle} />}
        <Rail
          projects={projects}
          projectId={projectId}
          opening={modalBusy}
          needs={attention}
          inUse={railInUse}
          agents={available}
          known={health.length}
          checking={healthLoading}
          onNewSession={paged}
          projectName={projectName}
          agentName={agentName}
          onPointer={setPointerInRail}
          onFocus={setFocusInRail}
          openFolder={() => void openFolder()}
          openProject={(id) => {
            openProject(id);
            rail.chosen();
          }}
          openNeed={visit}
          newSession={fromRail(() => openTask())}
          findProject={fromRail(() => setDialog("projects"))}
          refreshAgents={() => void refreshHealth()}
          openSettings={fromRail(() => setDialog("settings"))}
          noRemoval={(id) => {
            const state = lists.find((list) => list.projectId === id);
            return state ? noRemoval(state.sessions, state.runs) : "";
          }}
          removeProject={(item) => void removeProject(item)}
        >
          <SessionList
            sessions={listed}
            sessionId={onRun ? null : sessionId}
            status={shownStatus}
            shown={!paged}
            runs={runs}
            runView={paged ? null : runView}
            needs={attention}
            agentName={agentName}
            search={searchText}
            hits={searchHits}
            partial={searchPartial}
            onSearch={setSearchText}
            openSession={(id) => {
              pickSession(id);
              rail.chosen();
            }}
            openHit={(id) => {
              pickSession(id);
              setSearchText("");
              rail.chosen();
            }}
            openRun={(id) => {
              leaveDrawer();
              openRun(id);
            }}
            newSession={fromRail(() => openTask())}
            newRun={fromRail(() => openTask("race"))}
            actions={{
              rename: (item, title) => void changeSession(item, { title }),
              archive: (item, archived) => void archive(item, archived),
              remove: (item) => {
                setError("");
                setDoomed(item);
                setDialog("delete");
              },
            }}
          />
        </Rail>
        {rail.over && <div className="rail-veil" onClick={rail.close} />}
        {/* Behind the open drawer nothing takes the focus. */}
        <main className="conversation" inert={rail.over}>
          <WorkspaceHeader
            project={project?.name ?? null}
            title={session?.title ?? null}
            session={
              session
                ? {
                    status: shownStatus,
                    agent: agentName(session.player),
                    began: sentPrompts.length > 0,
                  }
                : null
            }
            files={files}
            untracked={diff?.untracked.length ?? 0}
            showDiff={showDiff}
            toggleRail={rail.toggle}
            toggleDiff={() => setShowDiff((value) => !value)}
            newSession={() => openTask()}
            page={
              paged && project ? (
                <NewSessionTitle
                  projects={projects}
                  project={project}
                  open={(id) => openProject(id, true)}
                />
              ) : null
            }
            openSettings={firstRun ? () => setDialog("settings") : null}
          />
          {!paged && (
            <ErrorLine text={pageError} dismiss={() => setError("")} />
          )}
          {loading ? (
            <div className="loading-screen" role="status">
              Opening your workspace…
            </div>
          ) : startError ? (
            <section className="no-session" role="alert">
              <h2>Couldn&apos;t load your workspace</h2>
              <p>{startError}</p>
              <button
                className="button"
                onClick={() => {
                  setStartError("");
                  setLoading(true);
                  setStartTry((count) => count + 1);
                }}
              >
                Try again
              </button>
            </section>
          ) : !project ? (
            <Welcome
              health={health}
              checking={healthLoading}
              check={() => void refreshHealth()}
              openFolder={() => void openFolder()}
              opening={modalBusy}
              native={nativePicker}
            />
          ) : (
            <>
              <div className="project-location" title={project.path}>
                <FolderOpen size={12} />
                {project.path}
                <span>
                  {session
                    ? agentName(session.player)
                    : "Choose an agent below"}
                </span>
              </div>
              {sessionId ? (
                <Transcript
                  key={sessionId}
                  player={session?.player ?? ""}
                  agent={session ? agentName(session.player) : "The agent"}
                  author={
                    session
                      ? [agentName(session.player), session.model]
                          .filter(Boolean)
                          .join(" · ")
                      : "Agent"
                  }
                  events={events}
                  api={api}
                  sid={sessionId}
                  active={busy && currentStatus !== "waiting_permission"}
                  restore={
                    restore?.sessionId === sessionId ? restore.top : null
                  }
                  onAnswered={(allow, record, byKey) => {
                    afterAnswer(
                      `s:${sessionId}`,
                      session?.title ?? "",
                      allow,
                      record,
                      byKey,
                    );
                    composer.current?.focus({ preventScroll: true });
                  }}
                  onError={setError}
                  again={
                    session &&
                    !closed &&
                    !changedBackend &&
                    !sending &&
                    !needsRecovery
                      ? {
                          send: (row) => void sendAgain(row),
                          edit: (row) => void editAgain(row),
                        }
                      : null
                  }
                />
              ) : (
                <div className="no-session">
                  <MessageSquare size={30} />
                  <h2>Start a conversation</h2>
                  <p>
                    Ask a question below, or create a session with your
                    preferred agent.
                  </p>
                  <button className="button" onClick={() => openTask()}>
                    <Plus size={15} />
                    New session
                  </button>
                </div>
              )}
              {paged && (
                <NewSession
                  api={api}
                  task={task}
                  change={(part) => setTask((now) => ({ ...now, ...part }))}
                  project={project}
                  sessions={sessions}
                  runs={runs}
                  health={health}
                  check={() => void refreshHealth()}
                  hint={taskHint}
                  error={pageError}
                  dismiss={() => setError("")}
                  starting={submitting || modalBusy}
                  box={taskBox}
                  agentBox={taskAgent}
                  addImages={(files) => void addTaskImages(files)}
                  removeImage={removeTaskImage}
                  start={() => void startTask()}
                />
              )}
              {needsRecovery && (
                <div className="recovery-banner">
                  {/* The question that is open has the mark, and only one thing can. */}
                  {isNew && dialog === "recover" ? (
                    <b>This session needs recovery.</b>
                  ) : (
                    <strong className="may-mark">
                      This session needs recovery.
                    </strong>
                  )}
                  <span>
                    Inspect and stop leftover processes before continuing.
                  </span>
                  <button
                    className="button"
                    onClick={() => setDialog("recover")}
                  >
                    Confirm processes stopped
                  </button>
                </div>
              )}
              <div className="composer-area">
                {queue.length > 0 && (
                  <QueueList
                    queue={queue}
                    state={
                      sending || next
                        ? "waiting"
                        : connected
                          ? "held"
                          : "disconnected"
                    }
                    onRemove={(id) => {
                      dropImages(queue.find((m) => m.id === id)?.images ?? []);
                      setQueues((all) => takeQueued(all, sessionId!, id));
                    }}
                    onSend={() => void sendQueued(sessionId!, queue[0])}
                  />
                )}
                {under && (
                  <div className="edit-note">
                    <span>
                      Sends a new message. The one before it, and what the agent
                      did, stay.
                      {(under.text.trim() || under.images.length > 0) &&
                        " Your draft comes back afterwards."}
                    </span>
                    <button
                      type="button"
                      className="quiet-button"
                      onClick={leaveEdit}
                    >
                      Don’t change it
                    </button>
                  </div>
                )}
                <MessageBox
                  box={composer}
                  agentSelect={agentSelect}
                  pickers={
                    <>
                      <AgentMenu
                        value={agent}
                        health={health}
                        button={agentSelect}
                        disabled={busy}
                        note={
                          session
                            ? "Another agent starts a new session. It won’t see this conversation."
                            : undefined
                        }
                        change={(id) => {
                          setAgent(id);
                          const back = id === session?.player;
                          setModel(back ? (session.model ?? "") : "");
                          setEffort(back ? session.effort : null);
                        }}
                      />
                      <ModelMenu
                        api={api}
                        player={agent}
                        value={chosen}
                        note={later}
                        change={(choice) =>
                          choose({
                            model: choice.model || null,
                            effort: choice.effort,
                          })
                        }
                      />
                      <AccessMenu
                        player={agent}
                        value={access}
                        note={later}
                        change={(permission) => choose({ permission })}
                      />
                    </>
                  }
                  text={prompt}
                  placeholder={
                    busy
                      ? "Write the next message. It waits for this turn…"
                      : `Ask ${agentName(agent)} to work on ${project.name}…`
                  }
                  images={pendingImages}
                  sent={sentPrompts}
                  recalled={recalled}
                  agents={AGENTS}
                  agent={agent}
                  model={model}
                  models={modelsOf(agent)}
                  access={access}
                  separate={Boolean(session?.worktree)}
                  busy={busy}
                  submitting={submitting}
                  onWrite={writePrompt}
                  onRecall={(text, index) => {
                    setPrompt(text);
                    setRecalled(index);
                  }}
                  onSubmit={(event) => void submit(event)}
                  onStop={() => void stop()}
                  onAgent={(id) => {
                    setAgent(id);
                    setModel("");
                    setEffort(null);
                  }}
                  onModel={setModel}
                  onAddImages={(added) => void addImages(added)}
                  onRemoveImage={removeImage}
                />
                <div className={`composer-footnote ${tip ? "" : "usual"}`}>
                  <span>
                    {tip ||
                      "Enter to send · Shift+Enter for a new line · /help for commands"}
                  </span>
                  <span>Local workspace</span>
                </div>
              </div>
            </>
          )}
          {project && !loading && !startError && (
            <>
              {onRun && runView !== null && (
                <RunPage
                  key={runView}
                  runId={runView}
                  title={openedTitle}
                  covered={rail.over || peek !== null || dialog !== null}
                  returnTo={afterPage}
                  changed={() => {
                    void refreshRuns();
                    void refreshSessions();
                  }}
                  context={{
                    api,
                    agentName,
                    openSession: (run, member, review) => {
                      if (review) setShowDiff(true);
                      goTo(run.project_id, member.session_id);
                      void refreshSessions();
                    },
                    answer: requestOf,
                  }}
                />
              )}
              {peek && (
                <RequestPeek
                  key={peek.key}
                  api={api}
                  need={peek}
                  player={peek.player ?? ""}
                  agent={agentName(peek.player ?? "")}
                  project={projectName(peek.projectId)}
                  close={() => closePeek()}
                  onError={setError}
                  openSession={() => goTo(peek.projectId, peek.sessionId!)}
                  onAnswered={(allow, record, byKey) => {
                    afterAnswer(peek.key, peek.title, allow, record, byKey);
                    closePeek(peek.key);
                  }}
                />
              )}
              <Foot
                needs={attention.filter((need) => need.key !== peek?.key)}
                note={note}
                open={visit}
                home={(onRun ? session : home)?.title ?? null}
                back={onRun ? () => setRunView(null) : goBack}
                keys={keys}
              />
            </>
          )}
        </main>
        <DiffPane
          restore={restore?.sessionId === sessionId ? restore : null}
          diff={diff}
          files={files}
          session={sessionId}
          error={diffError}
          status={session?.status ?? null}
          isolated={Boolean(session?.worktree)}
          refresh={() => {
            void refreshDiff();
            void refreshReview();
          }}
          close={() => setShowDiff(false)}
          behind={rail.over}
        >
          <ReviewBar
            key={sessionId}
            review={review}
            verify={verify}
            busy={busy}
            act={act}
          />
        </DiffPane>
        {dialog === "folder" && (
          <FolderDialog
            path={folder}
            write={setFolder}
            error={error}
            busy={modalBusy}
            open={() => void addProject(folder)}
            close={leaveDialog}
          />
        )}
        {dialog === "delete" && doomed && (
          <DeleteDialog
            title={doomed.title}
            agent={agentName(doomed.player)}
            error={error}
            busy={modalBusy}
            yes={() => void deleteSession(doomed)}
            close={leaveDialog}
          />
        )}
        {dialog === "recover" && (
          <RecoverDialog
            yes={() => void recover()}
            close={() => setDialog(null)}
          />
        )}
        {taskOpen &&
          !isNew &&
          !dialog &&
          (task.kind === "one" ? (
            <SessionDialog
              task={task}
              change={(part) => setTask((now) => ({ ...now, ...part }))}
              project={project?.name ?? ""}
              models={modelsOf(task.agent)}
              error={error}
              busy={modalBusy}
              create={() => void createEmpty()}
              close={() => setTaskOpen(false)}
            />
          ) : (
            <Dialog
              title="New run"
              error={error}
              wide
              close={() => setTaskOpen(false)}
            >
              <RunForm
                agents={AGENTS}
                models={modelsOf("openrouter")}
                written={task.text}
                busy={modalBusy}
                submit={startRun}
                cancel={() => setTaskOpen(false)}
              />
            </Dialog>
          ))}
        {runView && !isNew && !taskOpen && (
          <Dialog
            title={
              runs.find((r) => r.id === runView)?.kind === "relay"
                ? "Relay"
                : "Race"
            }
            label="Close run"
            wide
            close={() => setRunView(null)}
          >
            <RunView
              api={api}
              runId={runView}
              agentName={agentName}
              openSession={(sid, project) => {
                setRunView(null);
                goTo(project, sid);
                void refreshSessions();
              }}
              changed={() => {
                void refreshRuns();
                void refreshSessions();
              }}
            />
          </Dialog>
        )}
        {dialog === "settings" && (
          <SettingsDialog
            error={error}
            close={leaveDialog}
            theme={theme}
            setTheme={setTheme}
            notify={notify}
            setNotify={(on) => void toggleNotify(on)}
            settings={settings}
            save={(change) => void saveDefault(change)}
            health={health}
            checking={healthLoading}
            check={() => void refreshHealth()}
          />
        )}
        {dialog === "projects" &&
          (isNew ? (
            <Finder
              states={lists}
              needs={attention}
              projects={projects}
              actions={actions}
              open={(key, home) => {
                const id = key.slice(2);
                if (key[0] === "r") {
                  openProject(home); // as for a session: its list shows where it is
                  openRun(id);
                } else goTo(home, id);
              }}
              openProject={(id) => openProject(id)}
              close={closeDialog}
            />
          ) : (
            <ProjectsDialog
              projects={projects}
              filter={filter}
              write={setFilter}
              open={(id) => {
                openProject(id);
                setDialog(null);
                setFilter("");
              }}
              close={() => setDialog(null)}
            />
          ))}
        <Speaker />
      </div>
    </Spoken.Provider>
  );
}
