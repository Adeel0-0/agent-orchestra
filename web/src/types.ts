export type Project = {
  id: string;
  path: string;
  name: string;
  last_opened: number;
};
export type Session = {
  id: string;
  project_id: string;
  player: string;
  model: string | null;
  /** How long it thinks; null when the agent decides. */
  effort: string | null;
  permission: string;
  title: string;
  status: string;
  backend_session_id: string | null;
  worktree: string | null;
  /** Seconds, by the server's clock. */
  created: number;
  updated: number;
  /** Out of the list, until it gets a message. */
  archived: boolean;
};
export type ReviewState = {
  isolated: boolean;
  status: string;
  verify_command: string | null;
  branch: string | null;
  target_branch: string | null;
  ahead: number | null;
  dirty: number | null;
  has_remote: boolean;
  gh_available: boolean;
  /** Why the session's copy can't be reviewed, if it can't. */
  problem?: string | null;
};
/** What the user has to agree to before a review action goes ahead. */
export type ReviewQuestion = { text: string; confirm: string };
export type SearchHit = {
  session_id: string;
  title: string;
  where: "title" | "prompt" | "reply";
  snippet: string;
};
export type PlayerSpec = {
  player: string;
  model: string | null;
  effort?: string;
  fallback?: PlayerSpec[];
};
export type RunMember = {
  session_id: string;
  role: "entrant" | "implementer" | "reviewer";
  slot: number;
  player: string;
  model: string | null;
  worktree: string;
  active: boolean;
};
export type RunRound = {
  round: number;
  implementer: string;
  reviewer: string;
  verdict: "approve" | "changes" | "none";
  review: string;
};
export type Run = {
  id: string;
  project_id: string;
  kind: "race" | "relay";
  status: string;
  created: number;
  updated: number;
  state: {
    prompt: string;
    max_rounds?: number;
    members: RunMember[];
    rounds: RunRound[];
    verify: Record<string, { ok: boolean; message: string }>;
    winner?: string;
    error?: string;
    notes: string[];
  };
};
export type VerifyState = {
  running: boolean;
  ok: boolean | null;
  message: string;
  output: string;
};
export type Model = { id: string; name?: string; context_length?: number };
export type Health = {
  id: string;
  name: string;
  ready: boolean;
  path: string | null;
  /** What the agent's program printed about itself; older servers may not send it. */
  version?: string | null;
  /** Null when the agent has no way to ask. */
  logged_in: boolean | null;
  fix: string | null;
  models: Model[];
  models_error: string | null;
};
export type Settings = {
  default_player: string;
  permission: string;
  openrouter_key_present: boolean;
};
export type DiffResult = {
  base_commit: string | null;
  diff: string;
  untracked: string[];
  truncated: boolean;
};
export type StreamEvent = { seq: number; type: string; [key: string]: unknown };
export type Theme = "system" | "light" | "dark";
