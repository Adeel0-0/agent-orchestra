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

/** The wishes with only those of a session that `keep` wants. */
function only(
  wishes: Wishes,
  sid: string,
  wish: Wish,
  keep: (name: keyof Now, value: unknown) => boolean,
): Wishes {
  const left = Object.fromEntries(
    Object.entries(wish).filter(([name, value]) =>
      keep(name as keyof Now, value),
    ),
  ) as Wish;
  const { [sid]: _, ...others } = wishes;
  return Object.keys(left).length ? { ...others, [sid]: left } : others;
}

/** Adds a choice, and leaves out what the session has already. Not while the server still
 * answers an earlier choice (`changing`): the session is about to be another one. */
export const wishFor = (
  wishes: Wishes,
  sid: string,
  session: Now,
  part: Wish,
  changing = false,
): Wishes =>
  only(
    wishes,
    sid,
    { ...wishes[sid], ...part },
    (name, value) => changing || (session[name] ?? null) !== value,
  );

/** After the server's answer: without what was sent, and without what the session has now.
 * What the user has chosen since stays. */
export const granted = (
  wishes: Wishes,
  sid: string,
  sent: Wish,
  session: Now | undefined,
): Wishes =>
  wishes[sid]
    ? only(
        wishes,
        sid,
        wishes[sid],
        (name, value) =>
          sent[name] !== value &&
          (!session || (session[name] ?? null) !== value),
      )
    : wishes;

/** The session as it will be. */
export const asWished = (session: Now, wish: Wish | undefined): Now => ({
  model: session.model,
  effort: session.effort,
  permission: session.permission,
  ...wish,
});
