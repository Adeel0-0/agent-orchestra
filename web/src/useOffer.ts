import { useCallback, useSyncExternalStore } from "react";
import type { Api } from "./api";
import { readOffer, type Offer } from "./offers";

/** What each agent offers. The server asks the agent's program, which takes a few seconds, and
 * keeps the answer for a while; the page keeps it as long as it is open. */
type Known = { offer: Offer | null; loading: boolean };
const NOTHING: Known = { offer: null, loading: false };
const known = new Map<string, Known>(),
  watchers = new Set<() => void>();
const put = (player: string, state: Known) => {
  known.set(player, state);
  watchers.forEach((tell) => tell());
};
const watch = (tell: () => void) => {
  watchers.add(tell);
  return () => {
    watchers.delete(tell);
  };
};

async function load(api: Api, player: string, fresh: boolean) {
  const now = known.get(player);
  if (now?.loading || (now?.offer && !now.offer.error && !fresh)) return;
  put(player, { offer: now?.offer ?? null, loading: true });
  let offer: Offer;
  try {
    offer = readOffer(
      await api.request<unknown>(
        `/api/players/${encodeURIComponent(player)}/options${fresh ? "?fresh=1" : ""}`,
      ),
    );
  } catch (e) {
    offer = {
      models: now?.offer?.models ?? [],
      error: e instanceof Error ? e.message : String(e),
    };
  }
  put(player, { offer, loading: false });
}

export function useOffer(api: Api, player: string) {
  const state = useSyncExternalStore(watch, () => known.get(player) ?? NOTHING);
  const ask = useCallback(
    (fresh = false) => void load(api, player, fresh),
    [api, player],
  );
  return { ...state, ask };
}
