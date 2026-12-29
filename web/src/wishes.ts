import type { Session } from "./types";

/** What the user has chosen for an open session and the server doesn't have yet: a running turn
 * goes on as it began, so the choice waits for its end. */
export type Wish = {
  model?: string | null;
  effort?: string | null;
  permission?: string;
};
export type Wishes = Readonly<Record<string, Wish>>;

type Now = Pick<Session, "model" | "effort" | "permission">;

/** Adds a choice, and leaves out what the session has already. */
export function wishFor(
  wishes: Wishes,
  sid: string,
  session: Now,
  part: Wish,
): Wishes {
  const all = { ...wishes[sid], ...part },
    left = Object.fromEntries(
      Object.entries(all).filter(
        ([name, value]) => (session[name as keyof Now] ?? null) !== value,
      ),
    ) as Wish;
  const { [sid]: _, ...others } = wishes;
  return Object.keys(left).length ? { ...others, [sid]: left } : others;
}

/** Without what was sent. What the user has chosen since stays. */
export function granted(wishes: Wishes, sid: string, sent: Wish): Wishes {
  const { [sid]: now, ...others } = wishes;
  if (!now) return wishes;
  const left = Object.fromEntries(
    Object.entries(now).filter(
      ([name, value]) => sent[name as keyof Wish] !== value,
    ),
  ) as Wish;
  return Object.keys(left).length ? { ...others, [sid]: left } : others;
}

/** The session as it will be. */
export const asWished = (session: Now, wish: Wish | undefined): Now => ({
  model: session.model,
  effort: session.effort,
  permission: session.permission,
  ...wish,
});
