import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
  type FormEvent,
  type ReactNode,
} from "react";
import {
  AudioLines,
  FolderOpen,
  Plus,
  Settings as SettingsIcon,
  PanelLeft,
  PanelRight,
  Send,
  Square,
  X,
  MessageSquare,
  Check,
  ArrowUpRight,
  ShieldCheck,
  RefreshCw,
  Search,
  ChevronDown,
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
} from "./types";
import { useSessionEvents, useTheme } from "./hooks";
import { activity, latestVerify } from "./timeline";
import { Transcript } from "./Transcript";
import { DiffPane } from "./DiffPane";
import { ReviewBar } from "./ReviewBar";
import { RunForm, RunView, runDot } from "./Runs";
import { nextNeed, runTitle, stableOrder, type Need } from "./attention";
import { Foot, NeedsList, needWords, RequestPeek } from "./Needs";
import { useAttention } from "./useAttention";
import { COMMANDS, parseCommand, type Command } from "./commands";
import { isFresh, notificationFor } from "./notify";
import { imageProblem, readBase64, type PendingImage } from "./images";
import { atEdge, recall, shortcut } from "./composer";
import { ACCESS_LEVELS, accessName, accessText } from "./access";
import { ModelPicker } from "./ModelPicker";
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
const statusName = (status: string) =>
  ({
    idle: "Ready",
    running: "Working",
    waiting_permission: "Approval needed",
    cancelled: "Stopped",
    interrupted: "Interrupted",
    cleanup_failed: "Needs attention",
    error: "Error",
    cancelling: "Stopping",
    merged: "Merged",
    discarded: "Discarded",
  })[status] ?? status;
const message = (error: unknown) =>
  error instanceof Error ? error.message : String(error);
/** What a screen reader should say. A dialog hides everything outside it, so an open one
 * repeats it. */
const Spoken = createContext("");
const Speaker = () => (
  <p className="unseen" aria-live="polite">
    {useContext(Spoken)}
  </p>
);

/** A second press of the answer key within this time belongs to the answer before. */
const SECOND_PRESS_MS = 700,
  NOTE_MS = 9000;
const same = (a: unknown, b: unknown) =>
  JSON.stringify(a) === JSON.stringify(b);

function Dialog({
  title,
  children,
  close,
  label,
  error,
  wide,
}: {
  title: string;
  children: ReactNode;
  close: () => void;
  label?: string;
  error?: string;
  wide?: boolean;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    const element = dialog.current!;
    element.showModal();
    return () => element.close();
  }, []);
  return (
    <dialog
      ref={dialog}
      className={wide ? "dialog wide" : "dialog"}
      onCancel={(event) => {
        event.preventDefault();
        close();
      }}
    >
      <div className="dialog-heading">
        <h2>{title}</h2>
        <button
          className="icon-button"
          aria-label={label ?? `Close ${title.toLowerCase()}`}
          onClick={close}
        >
          <X size={18} />
        </button>
      </div>
      {error && (
        <p className="global-error" role="alert">
          {error}
        </p>
      )}
      {children}
      <Speaker />
    </dialog>
  );
}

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
    [showNav, setShowNav] = useState(innerWidth >= 760),
    [filter, setFilter] = useState("");
  const composer = useRef<HTMLTextAreaElement>(null),
    projectSearch = useRef<HTMLInputElement>(null),
    agentSelect = useRef<HTMLSelectElement>(null),
    submittedSeq = useRef(0);
  const { theme, setTheme } = useTheme();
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

  useEffect(() => {
    const narrow = matchMedia("(max-width: 1149px)");
    const small = matchMedia("(max-width: 759px)");
    const collapseDiff = () => {
      if (narrow.matches) setShowDiff(false);
    };
    const collapseNav = () => {
      if (small.matches) setShowNav(false);
    };
    narrow.addEventListener("change", collapseDiff);
    small.addEventListener("change", collapseNav);
    return () => {
      narrow.removeEventListener("change", collapseDiff);
      small.removeEventListener("change", collapseNav);
    };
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
  const [runs, setRuns] = useState<Run[]>([]),
    [runView, setRunView] = useState<string | null>(null);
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
  function pickSession(id: string) {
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
    setHome(null);
    setRestore(null);
    setPeek(null);
    putDraftAway();
    setProjectId(id);
  }
  /** Opens a session of any project, and leaves the keyboard in the message box. */
  function goTo(project: string, id: string) {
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
  const refreshRuns = useCallback(async () => {
    if (!projectId) {
      setRuns([]);
      return;
    }
    try {
      const list = await api.request<Run[]>(`/api/projects/${projectId}/runs`);
      if (projectScope.current.key === projectId)
        setRuns((shown) => (same(shown, list) ? shown : list));
    } catch {
      // The run list is secondary; sessions still work without it.
    }
  }, [api, projectId]);
  useEffect(() => {
    setRuns([]);
    void refreshRuns();
  }, [refreshRuns]);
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
      setRunView(run.id);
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
      setShowNav(innerWidth >= 760);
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
    open: { session: sessionId, run: runView },
    onNew: (need) => {
      if (need.sessionId === sessionId) return; // the open session tells its own
      setSpoken(
        `${needWords(need)}.${need.kind === "approval" && !dialog && !runView ? " Press F8 to open the request." : ""}`,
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
  function visit(need: Need) {
    lastNeed.current = need.key;
    if (innerWidth < 760) setShowNav(false);
    if (need.runId) {
      closePeek();
      setRunView(need.runId);
    } else if (need.sessionId === sessionId) {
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
      const lines = document.querySelector<HTMLElement>(".diff-view");
      const place: Place | null =
        home ??
        (projectId && session
          ? {
              projectId,
              sessionId: session.id,
              title: session.title,
              top: document.querySelector(".transcript")?.scrollTop ?? 0,
              file: lines?.dataset.file ?? "",
              diffTop: lines?.scrollTop ?? 0,
              focus: document.activeElement,
            }
          : null);
      goTo(need.projectId, need.sessionId!);
      setHome(place);
    }
  }
  function goBack() {
    if (!home) return;
    goTo(home.projectId, home.sessionId);
    setRestore(home);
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
      if (dialog || runView || event.isComposing) return;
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
        event.key.toLowerCase() === "p"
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
      if (event.altKey && event.key === "ArrowLeft" && home) {
        event.preventDefault();
        goBack();
        return;
      }
      if (event.key === "Escape" && peek) {
        event.preventDefault();
        closePeek();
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
  return (
    <Spoken.Provider value={spoken}>
      <div className="workspace" data-nav={showNav} data-diff={diffOpen}>
        <aside
          className="sidebar"
          aria-label="Projects and sessions"
          onPointerEnter={() => setPointerInRail(true)}
          onPointerLeave={() => setPointerInRail(false)}
          onFocus={(event) => {
            if (event.target.matches(":focus-visible")) setFocusInRail(true);
          }}
          onBlur={(event) => {
            if (!event.currentTarget.contains(event.relatedTarget))
              setFocusInRail(false);
          }}
        >
          <div className="brand">
            <span className="brand-mark">
              <AudioLines size={21} />
            </span>
            <strong>Orchestra</strong>
            <span className="local-label">Local</span>
          </div>
          <button
            className="button open-folder"
            onClick={() => void openFolder()}
            disabled={modalBusy}
          >
            <FolderOpen size={16} />
            Open folder<kbd aria-hidden="true">{shortcut("O")}</kbd>
          </button>
          <NeedsList
            needs={attention}
            held={railInUse}
            projectName={projectName}
            open={visit}
          />
          <div className="rail-title">
            <h2>Projects</h2>
            <button
              className="icon-button"
              aria-label="Find project"
              title={`Find project (${shortcut("K")})`}
              onClick={() => setDialog("projects")}
            >
              <Search size={14} />
            </button>
          </div>
          <nav className="project-list">
            {projects.length === 0 ? (
              <p className="rail-empty">Your projects stay on this machine.</p>
            ) : (
              projects.map((item) => (
                <div className="project-group" key={item.id}>
                  <button
                    className={`project-item ${item.id === projectId ? "selected" : ""}`}
                    onClick={() => {
                      openProject(item.id);
                      setShowNav(innerWidth >= 760);
                    }}
                    title={item.path}
                  >
                    <FolderOpen size={15} />
                    <span>{item.name}</span>
                    <ChevronDown size={13} />
                  </button>
                  {item.id === projectId && (
                    <div className="session-list">
                      {sessions.length > 0 && (
                        <input
                          className="session-search"
                          aria-label="Search sessions"
                          placeholder="Search sessions"
                          value={searchText}
                          onChange={(event) =>
                            setSearchText(event.target.value)
                          }
                        />
                      )}
                      {searchHits &&
                        (searchHits.length === 0 ? (
                          <p className="rail-empty">
                            {searchPartial
                              ? "No match in the sessions searched so far. Try more specific words."
                              : "No sessions match."}
                          </p>
                        ) : (
                          searchHits.map((hit) => (
                            <button
                              key={hit.session_id}
                              className={`session-item search-hit ${hit.session_id === sessionId ? "selected" : ""}`}
                              onClick={() => {
                                pickSession(hit.session_id);
                                setSearchText("");
                                setShowNav(innerWidth >= 760);
                              }}
                            >
                              <span>{hit.title}</span>
                              {hit.where !== "title" && (
                                <small>
                                  {hit.where === "prompt" ? "You: " : "Agent: "}
                                  {hit.snippet}
                                </small>
                              )}
                            </button>
                          ))
                        ))}
                      {!searchHits &&
                        listed.map((item) => (
                          <button
                            key={item.id}
                            className={`session-item ${item.id === sessionId ? "selected" : ""}`}
                            onClick={() => {
                              pickSession(item.id);
                              setShowNav(innerWidth >= 760);
                            }}
                            title={`${item.title} — ${agentName(item.player)}`}
                          >
                            <span className={`status-dot ${item.status}`} />
                            <span>{item.title}</span>
                          </button>
                        ))}
                      <button
                        className="new-session-inline"
                        onClick={newSession}
                      >
                        <Plus size={14} />
                        New session
                      </button>
                      {runs.length > 0 && <p className="run-heading">Runs</p>}
                      {runs.map((run) => (
                        <button
                          key={run.id}
                          className={`session-item ${run.id === runView ? "selected" : ""}`}
                          onClick={() => setRunView(run.id)}
                          title={run.state.prompt}
                        >
                          <span
                            className={`status-dot ${runDot(run.status)}`}
                          />
                          <span>{runTitle(run)}</span>
                        </button>
                      ))}
                      <button
                        className="new-session-inline"
                        onClick={() => {
                          setError("");
                          setDialog("run");
                        }}
                      >
                        <Plus size={14} />
                        New run
                      </button>
                    </div>
                  )}
                </div>
              ))
            )}
          </nav>
          <div className="rail-bottom">
            <div className="agent-summary">
              <span
                className={`status-dot ${available ? "ready" : "unknown"}`}
              />
              {healthLoading
                ? "Checking agents…"
                : `${available} agent${available === 1 ? "" : "s"} ready`}
              <button
                className="icon-button"
                aria-label="Refresh agents"
                onClick={() => void refreshHealth()}
              >
                <RefreshCw size={13} />
              </button>
            </div>
            <button
              className="settings-link"
              aria-label="Settings"
              onClick={() => setDialog("settings")}
            >
              <SettingsIcon size={16} />
              Settings<span>{shortcut(",")}</span>
            </button>
          </div>
        </aside>
        <main className="conversation">
          <header className="workspace-header">
            <button
              className="icon-button"
              aria-label="Toggle projects"
              onClick={() => setShowNav((value) => !value)}
            >
              <PanelLeft size={17} />
            </button>
            <div className="header-context">
              <span>{project?.name ?? "Your workspace"}</span>
              <ChevronDown size={12} />
              <strong>{session?.title ?? "New conversation"}</strong>
            </div>
            <div className="header-right">
              {session && (
                <span className={`session-state ${currentStatus}`}>
                  <span className={`status-dot ${currentStatus}`} />
                  {statusName(currentStatus)}
                </span>
              )}
              <button
                className="icon-button"
                aria-label="New session"
                title={`New session (${shortcut("N")})`}
                onClick={newSession}
              >
                <Plus size={18} />
              </button>
              {project && (
                <button
                  className={`icon-button ${showDiff ? "pressed" : ""}`}
                  aria-label="Toggle changes"
                  onClick={() => setShowDiff((value) => !value)}
                >
                  <PanelRight size={17} />
                </button>
              )}
            </div>
          </header>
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
                <form
                  className="composer"
                  onSubmit={submit}
                  onDragOver={(event) => {
                    if (event.dataTransfer.types.includes("Files"))
                      event.preventDefault();
                  }}
                  onDrop={(event) => {
                    if (!event.dataTransfer.files.length) return;
                    event.preventDefault();
                    void addImages([...event.dataTransfer.files]);
                  }}
                >
                  {pendingImages.length > 0 && (
                    <div
                      className="pending-images"
                      aria-label="Attached images"
                    >
                      {pendingImages.map((img, index) => (
                        <div key={img.url} className="pending-image">
                          <img
                            src={img.url}
                            alt={`Attached image ${index + 1}`}
                          />
                          <button
                            type="button"
                            className="icon-button"
                            aria-label={`Remove image ${index + 1}`}
                            onClick={() => removeImage(index)}
                          >
                            <X size={13} />
                          </button>
                        </div>
                      ))}
                    </div>
                  )}
                  <textarea
                    onPaste={(event) => {
                      const files = [...event.clipboardData.files].filter((f) =>
                        f.type.startsWith("image/"),
                      );
                      if (!files.length) return;
                      event.preventDefault();
                      void addImages(files);
                    }}
                    ref={composer}
                    aria-label="Message"
                    placeholder={
                      busy
                        ? "Write the next message. It waits for this turn…"
                        : `Ask ${agentName(agent)} to work on ${project.name}…`
                    }
                    value={prompt}
                    onChange={(event) => writePrompt(event.target.value)}
                    onKeyDown={(event) => {
                      if (
                        (event.key === "ArrowUp" ||
                          event.key === "ArrowDown") &&
                        !(event.shiftKey || event.ctrlKey || event.altKey) &&
                        !(event.metaKey || event.nativeEvent.isComposing) &&
                        (!prompt || recalled !== null)
                      ) {
                        const step = event.key === "ArrowUp" ? -1 : 1;
                        const caret = event.currentTarget.selectionStart;
                        if (!atEdge(prompt, caret, step)) return;
                        const earlier = recall(sentPrompts, recalled, step);
                        if (earlier) {
                          event.preventDefault();
                          setPrompt(earlier.text);
                          setRecalled(earlier.index);
                        }
                      }
                      if (
                        event.key === "Enter" &&
                        !event.shiftKey &&
                        !event.nativeEvent.isComposing
                      ) {
                        event.preventDefault();
                        void submit();
                      }
                    }}
                    rows={3}
                  />
                  <div className="composer-controls">
                    <label className="agent-picker">
                      <span className={`mini-avatar ${agent}`} />
                      <select
                        aria-label="Agent"
                        ref={agentSelect}
                        value={agent}
                        disabled={busy}
                        onChange={(event) => {
                          setAgent(event.target.value);
                          setModel("");
                        }}
                      >
                        {AGENTS.map((item) => (
                          <option key={item.id} value={item.id}>
                            {item.name}
                          </option>
                        ))}
                      </select>
                    </label>
                    <ModelPicker
                      value={model}
                      onChange={setModel}
                      models={modelsOf(agent)}
                      disabled={busy}
                    />
                    <span
                      className={`permission-label ${access}`}
                      title={accessText(agent, access)}
                    >
                      <ShieldCheck size={12} />
                      {accessName(access)}
                    </span>
                    {busy && (
                      <button
                        type="button"
                        className="stop-button"
                        aria-label="Stop turn"
                        onClick={() => void stop()}
                      >
                        <Square size={13} fill="currentColor" />
                        Stop
                      </button>
                    )}
                    {(!busy || prompt.trim()) && (
                      <button
                        className="send-button"
                        aria-label={busy ? "Queue message" : "Send message"}
                        title={busy ? "Send when this turn is done" : "Send"}
                        disabled={!prompt.trim() || submitting}
                      >
                        <Send size={17} />
                      </button>
                    )}
                  </div>
                </form>
                <div className="composer-footnote">
                  <span>
                    {changedBackend
                      ? "This starts a new session. It won’t see this conversation."
                      : connection === "reconnecting"
                        ? "Reconnecting. Your agent continues working."
                        : hint ||
                          "Enter to send · Shift+Enter for a new line · /help for commands"}
                  </span>
                  <span>Local workspace</span>
                </div>
              </div>
            </>
          )}
          {project && !loading && !startError && (
            <>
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
                home={home?.title ?? null}
                back={goBack}
              />
            </>
          )}
        </main>
        <DiffPane
          restore={restore?.sessionId === sessionId ? restore : null}
          diff={diff}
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
        {runView && (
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
