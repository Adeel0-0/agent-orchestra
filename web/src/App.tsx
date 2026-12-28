import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type FormEvent,
} from "react";
import {
  AudioLines,
  FolderOpen,
  Plus,
  X,
  MessageSquare,
  Check,
  ArrowUpRight,
  ShieldCheck,
} from "lucide-react";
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
import { activity, latestVerify, splitDiff } from "./timeline";
import { Dialog, Speaker, Spoken } from "./Dialog";
import { WorkspaceHeader } from "./Header";
import { chooseLook, useNewLook } from "./look";
import { MessageBox } from "./MessageBox";
import { Rail } from "./Rail";
import { SessionList } from "./SessionList";
import { Transcript } from "./Transcript";
import { useRail } from "./useRail";
import { useRuns } from "./useRuns";
import { DiffPane } from "./DiffPane";
import { ReviewBar } from "./ReviewBar";
import { RunPage } from "./RunPage";
import { RunForm, RunView } from "./Runs";
import { runName } from "./runWords";
import { nextNeed, sessionKey, stableOrder, type Need } from "./attention";
import { Foot, needWords, RequestPeek } from "./Needs";
import { useAttention } from "./useAttention";
import { COMMANDS, parseCommand, type Command } from "./commands";
import { isFresh, notificationFor } from "./notify";
import { imageProblem, readBase64, type PendingImage } from "./images";
import { shortcut } from "./composer";
import { ACCESS_LEVELS, accessName, accessText } from "./access";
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

const AGENTS = [
  { id: "codex", name: "Codex" },
  { id: "claude", name: "Claude Code" },
  { id: "antigravity", name: "Antigravity" },
  { id: "openrouter", name: "OpenRouter" },
];
const agentName = (id: string) =>
  AGENTS.find((agent) => agent.id === id)?.name ?? id;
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
  sessionId: string;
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
    [prompt, setPrompt] = useState(""),
    [starting, setStarting] = useState(false),
    [submitting, setSubmitting] = useState(false);
  const [dialog, setDialog] = useState<
      "folder" | "session" | "settings" | "projects" | "run" | "recover" | null
    >(null),
    [folder, setFolder] = useState(""),
    [sessionAgent, setSessionAgent] = useState("codex"),
    [sessionModel, setSessionModel] = useState(""),
    [permission, setPermission] = useState("edit"),
    [isolated, setIsolated] = useState(false),
    [modalBusy, setModalBusy] = useState(false);
  const [diff, setDiff] = useState<DiffResult | null>(null),
    [diffError, setDiffError] = useState(""),
    [review, setReview] = useState<ReviewState | null>(null),
    [showDiff, setShowDiff] = useState(innerWidth >= 1150),
    [filter, setFilter] = useState("");
  const composer = useRef<HTMLTextAreaElement>(null),
    projectSearch = useRef<HTMLInputElement>(null),
    agentSelect = useRef<HTMLSelectElement>(null),
    submittedSeq = useRef(0);
  const { theme, setTheme } = useTheme(),
    isNew = useNewLook();
  // A run is a page in the new look, in the place of the conversation; else a dialog.
  const [runView, setRunView] = useState<string | null>(null),
    onPage = isNew && runView !== null,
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
  const allModels = modelsOf("openrouter");
  // Before a project is open there is nothing to compare.
  const diffOpen = showDiff && Boolean(project);
  const rail = useRail(isNew, diffOpen && !onPage);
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
        setSessionAgent(preferences.default_player);
        setPermission(preferences.permission);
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
        const goal = list.find((item) => item.id === wanted.current) ?? list[0];
        wanted.current = null;
        if (goal) {
          setSessionId(goal.id);
          takeDraft(goal.id);
        }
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
    }
    setStarting(false);
  }, [sessionId]);
  const [runs, refreshRuns] = useRuns(api, projectId);
  const [pendingImages, setPendingImages] = useState<PendingImage[]>([]);
  async function addImages(files: File[]) {
    setError("");
    let count = pendingImages.length;
    const added: PendingImage[] = [];
    for (const file of files) {
      const problem = imageProblem(file, count);
      if (problem) {
        setError(problem);
        continue;
      }
      try {
        added.push({
          media_type: file.type,
          data: await readBase64(file),
          url: URL.createObjectURL(file),
        });
        count++;
      } catch {
        setError("That image could not be read.");
      }
    }
    if (added.length) setPendingImages((list) => [...list, ...added]);
  }
  function removeImage(index: number) {
    setPendingImages((list) => {
      URL.revokeObjectURL(list[index].url);
      return list.filter((_, i) => i !== index);
    });
  }
  // What is written and not sent stays with its session: in another one it could go to the
  // wrong agent.
  const drafts = useRef(
    new Map<string, { text: string; images: PendingImage[] }>(),
  );
  function putDraftAway() {
    if (sessionId && (prompt || pendingImages.length))
      drafts.current.set(sessionId, { text: prompt, images: pendingImages });
    setPrompt("");
    setPendingImages([]);
    setRecalled(null);
  }
  function takeDraft(id: string) {
    const draft = drafts.current.get(id);
    if (!draft) return;
    drafts.current.delete(id);
    setPrompt((now) => now || draft.text);
    setPendingImages((now) => (now.length ? now : draft.images));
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
    afterPage.current = composer.current;
    setRunView(id);
  }
  function pickSession(id: string) {
    setRunView(null);
    setHome(null);
    setRestore(null);
    setPeek(null);
    if (id === sessionId) return;
    putDraftAway();
    setSessionId(id);
    takeDraft(id);
  }
  function openProject(id: string) {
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
      setDialog(null);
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
  const settled = () => {
    void refreshSessions().catch((e) => setError(message(e)));
    void refreshDiff();
    void refreshReview();
  };
  const { events, connection } = useSessionEvents(api, sessionId, settled);
  const lastType = events.at(-1)?.type ?? "";
  useEffect(() => {
    // Review and verify events change branch, diff and badge state.
    if (lastType.startsWith("review.") || lastType === "verify.result") {
      void refreshReview();
      void refreshDiff();
      void refreshSessions().catch(() => undefined);
    }
  }, [lastType, events.length, refreshReview, refreshDiff, refreshSessions]);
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
    if ((events.at(-1)?.seq ?? 0) > submittedSeq.current) setStarting(false);
  }, [events]);
  const currentStatus = activity(events, session?.status ?? "idle"),
    busy =
      starting ||
      ["running", "waiting_permission", "cancelling"].includes(currentStatus);
  // A message without an open session starts one with the saved default.
  const access = session?.permission ?? settings.permission;
  const changedBackend = Boolean(
    session &&
      (agent !== session.player || model.trim() !== (session.model ?? "")),
  );

  async function addProject(path: string) {
    if (!path.trim()) return;
    setModalBusy(true);
    try {
      const added = await api.request<Project>("/api/projects", "POST", {
        path: path.trim(),
      });
      setProjects(await api.request<Project[]>("/api/projects"));
      openProject(added.id);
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
  function newSession() {
    if (!projectId) {
      void openFolder();
      return;
    }
    setSessionAgent(agent || settings.default_player);
    setSessionModel(model);
    setPermission(settings.permission);
    setIsolated(false);
    setDialog("session");
  }
  async function createSession(
    chosenAgent: string,
    chosenModel: string,
    chosenPermission: string,
    chosenIsolated = false,
  ): Promise<Session> {
    if (!projectId) throw new Error("Open a project first.");
    if (chosenAgent === "openrouter" && !chosenModel.trim())
      throw new Error("Choose an OpenRouter model.");
    const scope = viewScope.current;
    const created = await api.request<Session>(
      `/api/projects/${projectId}/sessions`,
      "POST",
      {
        player: chosenAgent,
        model: chosenModel.trim() || null,
        permission: chosenPermission,
        ...(chosenIsolated ? { isolated: true } : {}),
      },
    );
    if (viewScope.current !== scope)
      throw new Error(
        "Selection changed. The empty session was saved in its original project; select it there to continue.",
      );
    // Invalidate a list request started before this session was created.
    ++projectScope.current.request;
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
        newSession();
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
        if (busy) setHint("Wait for this turn before you change the model.");
        else if (command.arg) {
          setModel(command.arg);
          setHint(
            `Model set to ${command.arg}; your next message starts a new session with it.`,
          );
        } else setHint("Usage: /model <model id>");
        break;
      case "help":
        setHint(COMMANDS.map((c) => `${c.name}: ${c.help}`).join(" · "));
        break;
      case "unknown":
        setError(
          `Unknown command ${command.arg}. Type /help for the list, or start the message with a space to send it to the agent as it is.`,
        );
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
      setPendingImages([]);
      writePrompt("");
      return;
    }
    setError("");
    setHint("");
    setSubmitting(true);
    let active = session;
    const scope = projectScope.current;
    try {
      const closed =
        active?.status === "merged" || active?.status === "discarded";
      if (!active || changedBackend || closed)
        active = await createSession(
          agent,
          model,
          session?.permission ?? settings.permission,
          Boolean(active?.worktree),
        );
      if (projectScope.current !== scope) return;
      // The box is free for the next message at once. What was added since stays.
      setPrompt((now) => (now === text ? "" : now));
      setRecalled(null);
      setPendingImages((now) => now.filter((image) => !images.includes(image)));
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
    } catch (e) {
      setError(message(e));
      setStarting(false);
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
      settled();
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
      settled();
    } catch (e) {
      setError(message(e));
    }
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
  const attention = useAttention({
    api,
    projects,
    current,
    refreshCurrent: () => Promise.all([refreshSessions(true), refreshRuns()]),
    // Behind the page of a run nobody sees the session.
    open: { session: onPage ? null : sessionId, run: runView },
    onNew: (need) => {
      // The open session tells its own.
      if (need.sessionId === sessionId && !onPage) return;
      setSpoken(
        `${needWords(need)}.${need.kind === "approval" && !dialog && (!runView || onPage) ? " Press F8 to open the request." : ""}`,
      );
      if (
        notify &&
        document.hidden &&
        typeof Notification !== "undefined" &&
        Notification.permission === "granted"
      )
        // Only the title: what an agent wants to do doesn't belong on a lock screen.
        new Notification(needWords(need), { tag: `${need.key}-${need.since}` });
    },
    // An answer takes a moment to reach the list; until then it isn't asked again.
  }).filter(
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
    } else if (need.sessionId === sessionId && !onPage) {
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
        (projectId && session
          ? {
              projectId,
              sessionId: session.id,
              title: onPage ? openedTitle : session.title,
              top: document.querySelector(".transcript")?.scrollTop ?? 0,
              file: lines?.dataset.file ?? "",
              diffTop: lines?.scrollTop ?? 0,
              focus: document.activeElement,
              run: onPage ? runView : null,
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
    goTo(home.projectId, home.sessionId);
    setRestore(home);
    if (home.run) openRun(home.run);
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
      if (dialog || (runView && !onPage) || event.isComposing) return;
      if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "n") {
        event.preventDefault();
        newSession();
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
        !onPage
      ) {
        event.preventDefault();
        agentSelect.current?.focus();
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
      if (event.altKey && event.key === "ArrowLeft" && (onPage || home)) {
        event.preventDefault();
        if (onPage) setRunView(null);
        else goBack();
        return;
      }
      if (event.key === "Escape" && rail.over) {
        event.preventDefault();
        rail.close();
        return;
      }
      if (event.key === "Escape" && peek) {
        event.preventDefault();
        closePeek();
        return;
      }
      if (event.key === "Escape" && onPage) {
        event.preventDefault();
        setRunView(null);
        return;
      }
      if (event.key === "Escape" && busy) {
        event.preventDefault();
        void stop();
      }
    }
    window.addEventListener("keydown", shortcut);
    return () => window.removeEventListener("keydown", shortcut);
  });
  const available = health.filter((item) => item.ready).length;
  function newRun() {
    setError("");
    setDialog("run");
  }
  const keys: [string, string][] = rail.over
    ? [["Esc", "Close"]]
    : peek
      ? [["Esc", "Later"]]
      : onPage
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
        data-nav={rail.shown}
        data-over={rail.over || undefined}
        data-diff={diffOpen}
        data-page={onPage ? "run" : undefined}
      >
        <Rail
          projects={projects}
          projectId={projectId}
          opening={modalBusy}
          needs={attention}
          inUse={railInUse}
          agents={available}
          checking={healthLoading}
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
          newSession={fromRail(newSession)}
          newRun={fromRail(newRun)}
          findProject={fromRail(() => setDialog("projects"))}
          refreshAgents={() => void refreshHealth()}
          openSettings={fromRail(() => setDialog("settings"))}
        >
          <SessionList
            sessions={listed}
            sessionId={onPage ? null : sessionId}
            status={shownStatus}
            runs={runs}
            runView={runView}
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
            newSession={fromRail(newSession)}
            newRun={fromRail(newRun)}
          />
        </Rail>
        {rail.over && <div className="rail-veil" onClick={rail.close} />}
        <main className="conversation">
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
            newSession={newSession}
          />
          {error && (
            <div className="global-error" role="alert">
              <span>{error}</span>
              <button
                className="icon-button"
                aria-label="Dismiss error"
                onClick={() => setError("")}
              >
                <X size={14} />
              </button>
            </div>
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
            <section className="welcome">
              <div className="welcome-content">
                <div className="welcome-symbol">
                  <AudioLines size={36} />
                </div>
                <h1>Open a project to start</h1>
                <p>
                  A place for your code, your agents,
                  <br />
                  and the next thing you want to build.
                </p>
                <button
                  className="button primary"
                  onClick={() => void openFolder()}
                  disabled={modalBusy}
                >
                  <FolderOpen size={17} />
                  Open folder
                </button>
                <div className="agent-health">
                  <div className="section-heading">
                    <h2>Your agents</h2>
                    <span>
                      {healthLoading
                        ? "Checking availability…"
                        : "On this machine"}
                    </span>
                  </div>
                  {health.map((item) => (
                    <div className="health-row" key={item.id}>
                      <span className={`agent-avatar ${item.id}`}>
                        {agentName(item.id)[0]}
                      </span>
                      <div>
                        <strong>{agentName(item.id)}</strong>
                        <span>
                          {item.ready
                            ? "Ready to work"
                            : item.path
                              ? "Sign in or configure access"
                              : "Not set up"}
                        </span>
                        {!item.ready && item.fix && <code>{item.fix}</code>}
                      </div>
                      {item.ready ? (
                        <Check size={16} />
                      ) : (
                        <ArrowUpRight size={15} />
                      )}
                    </div>
                  ))}
                </div>
                <p className="welcome-footer">
                  <ShieldCheck size={13} />
                  Your projects and conversations stay on your machine.
                </p>
              </div>
            </section>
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
                />
              ) : (
                <div className="no-session">
                  <MessageSquare size={30} />
                  <h2>Start a conversation</h2>
                  <p>
                    Ask a question below, or create a session with your
                    preferred agent.
                  </p>
                  <button className="button" onClick={newSession}>
                    <Plus size={15} />
                    New session
                  </button>
                </div>
              )}
              {["interrupted", "cleanup_failed"].includes(
                session?.status ?? "",
              ) && (
                <div className="recovery-banner">
                  <strong>This session needs recovery.</strong>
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
                <MessageBox
                  box={composer}
                  agentSelect={agentSelect}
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
              {onPage && (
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
                home={(onPage ? session : home)?.title ?? null}
                back={onPage ? () => setRunView(null) : goBack}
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
          <Dialog
            title="Open a project"
            error={error}
            close={() => setDialog(null)}
          >
            <p className="dialog-copy">
              Enter the full path to a folder on this machine. Your files stay
              in place.
            </p>
            <form
              onSubmit={(event) => {
                event.preventDefault();
                void addProject(folder);
              }}
            >
              <label className="field">
                Folder path
                <input
                  autoFocus
                  value={folder}
                  onChange={(event) => setFolder(event.target.value)}
                  placeholder="D:\\projects\\my-project"
                  required
                />
              </label>
              <div className="dialog-actions">
                <button
                  type="button"
                  className="button"
                  onClick={() => setDialog(null)}
                >
                  Cancel
                </button>
                <button
                  className="button primary"
                  disabled={modalBusy || !folder.trim()}
                >
                  Open project
                </button>
              </div>
            </form>
          </Dialog>
        )}
        {dialog === "recover" && (
          <Dialog
            title="Are the leftover processes stopped?"
            label="Close question"
            close={() => setDialog(null)}
          >
            <p className="dialog-copy">
              Confirm that you inspected and stopped any leftover agent or
              command processes. This confirmation does not stop them for you.
            </p>
            <div className="dialog-actions">
              <button className="button" onClick={() => setDialog(null)}>
                Cancel
              </button>
              <button className="button primary" onClick={() => void recover()}>
                They are stopped
              </button>
            </div>
          </Dialog>
        )}
        {dialog === "session" && (
          <Dialog
            title="New session"
            error={error}
            close={() => setDialog(null)}
          >
            <p className="dialog-copy">
              A fresh conversation in <strong>{project?.name}</strong>.
            </p>
            <form
              onSubmit={async (event) => {
                event.preventDefault();
                setModalBusy(true);
                try {
                  await createSession(
                    sessionAgent,
                    sessionModel,
                    permission,
                    isolated,
                  );
                  setDialog(null);
                  composer.current?.focus();
                } catch (e) {
                  setError(message(e));
                } finally {
                  setModalBusy(false);
                }
              }}
            >
              <label className="field">
                Agent
                <select
                  aria-label="Session agent"
                  value={sessionAgent}
                  onChange={(event) => {
                    setSessionAgent(event.target.value);
                    setSessionModel("");
                  }}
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
                  value={sessionModel}
                  onChange={(event) => setSessionModel(event.target.value)}
                  placeholder={
                    sessionAgent === "openrouter"
                      ? "Choose a model"
                      : "Use agent default"
                  }
                />
                <datalist id="session-models">
                  {modelsOf(sessionAgent).map((item) => (
                    <option key={item.id} value={item.id} />
                  ))}
                </datalist>
              </label>
              <label className="field">
                Permissions
                <select
                  aria-label="Session permissions"
                  value={permission}
                  onChange={(event) => setPermission(event.target.value)}
                >
                  {ACCESS_LEVELS.map((level) => (
                    <option key={level} value={level}>
                      {accessName(level)}
                    </option>
                  ))}
                </select>
              </label>
              <p className="field-help">
                {agentName(sessionAgent)}:{" "}
                {accessText(sessionAgent, permission)}
              </p>
              <label className="check-field">
                <input
                  type="checkbox"
                  checked={isolated}
                  onChange={(event) => setIsolated(event.target.checked)}
                />
                <span>
                  <strong>Isolated copy</strong>
                  <small>
                    Work on a new Git branch in a separate folder, then commit,
                    merge or open a pull request. Needs a Git project.
                  </small>
                </span>
              </label>
              <div className="dialog-actions">
                <button
                  type="button"
                  className="button"
                  onClick={() => setDialog(null)}
                >
                  Cancel
                </button>
                <button className="button primary" disabled={modalBusy}>
                  Create session
                </button>
              </div>
            </form>
          </Dialog>
        )}
        {dialog === "run" && (
          <Dialog
            title="New run"
            error={error}
            wide
            close={() => setDialog(null)}
          >
            <RunForm
              agents={AGENTS}
              models={allModels}
              busy={modalBusy}
              submit={startRun}
              cancel={() => setDialog(null)}
            />
          </Dialog>
        )}
        {runView && !onPage && (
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
          <Dialog
            title="Settings"
            error={error}
            label="Close settings"
            close={() => setDialog(null)}
          >
            <label className="field">
              Appearance
              <select
                aria-label="Appearance"
                value={theme}
                onChange={(event) =>
                  setTheme(event.target.value as typeof theme)
                }
              >
                <option value="system">Follow system</option>
                <option value="light">Light</option>
                <option value="dark">Dark</option>
              </select>
            </label>
            <label className="check-field">
              <input
                type="checkbox"
                checked={isNew}
                onChange={(event) =>
                  chooseLook(event.target.checked ? "new" : "old")
                }
              />
              <span>
                <strong>New look (preview)</strong>
                <small>
                  Changes at once, and nothing you wrote or opened is lost. New
                  session, runs and settings still have the old layout.
                </small>
              </span>
            </label>
            <label className="check-field">
              <input
                type="checkbox"
                checked={notify}
                onChange={(event) => void toggleNotify(event.target.checked)}
              />
              <span>
                <strong>Desktop notifications</strong>
                <small>
                  When Orchestra is in the background, tell me when the open
                  session needs an approval, finishes a turn or finishes
                  verifying.
                </small>
              </span>
            </label>
            <label className="field">
              Default agent
              <select
                value={settings.default_player}
                onChange={async (event) => {
                  try {
                    setSettings(
                      await api.request<Settings>("/api/settings", "PUT", {
                        default_player: event.target.value,
                      }),
                    );
                  } catch (e) {
                    setError(message(e));
                  }
                }}
              >
                {AGENTS.map((item) => (
                  <option key={item.id} value={item.id}>
                    {item.name}
                  </option>
                ))}
              </select>
            </label>
            <label className="field">
              Default permissions
              <select
                value={settings.permission}
                onChange={async (event) => {
                  try {
                    setSettings(
                      await api.request<Settings>("/api/settings", "PUT", {
                        permission: event.target.value,
                      }),
                    );
                  } catch (e) {
                    setError(message(e));
                  }
                }}
              >
                {ACCESS_LEVELS.map((level) => (
                  <option key={level} value={level}>
                    {accessName(level)}
                  </option>
                ))}
              </select>
            </label>
            <p className="field-help">
              {agentName(settings.default_player)}:{" "}
              {accessText(settings.default_player, settings.permission)} Other
              agents differ; each new session says how.
            </p>
            <div className="settings-section">
              <h3>OpenRouter access</h3>
              <p>
                {settings.openrouter_key_present
                  ? "A key is saved in your OS credential manager."
                  : "No key is configured. Enter it privately in a terminal:"}
              </p>
              {!settings.openrouter_key_present && (
                <code>orchestra openrouter-key</code>
              )}
              <p className="field-help">
                API credits are separate from agent subscriptions. Keys are
                never entered in this window.
              </p>
            </div>
            <div className="settings-shortcuts">
              <span>
                Open folder<kbd>{shortcut("O")}</kbd>
              </span>
              <span>
                New session<kbd>{shortcut("N")}</kbd>
              </span>
              <span>
                What needs you<kbd>F8</kbd>
              </span>
              <span>
                Switch project<kbd>{shortcut("K")}</kbd>
              </span>
              <span>
                Choose agent<kbd>{shortcut("Shift+P")}</kbd>
              </span>
              <span>
                Stop turn<kbd>Esc</kbd>
              </span>
            </div>
          </Dialog>
        )}
        {dialog === "projects" && (
          <Dialog title="Switch project" close={() => setDialog(null)}>
            <label className="field">
              Find a project
              <input
                ref={projectSearch}
                autoFocus
                value={filter}
                onChange={(event) => setFilter(event.target.value)}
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
                  <button
                    key={item.id}
                    onClick={() => {
                      openProject(item.id);
                      setDialog(null);
                      setFilter("");
                    }}
                  >
                    <FolderOpen size={17} />
                    <span>
                      <strong>{item.name}</strong>
                      <small>{item.path}</small>
                    </span>
                  </button>
                ))}
            </div>
          </Dialog>
        )}
        <Speaker />
      </div>
    </Spoken.Provider>
  );
}
