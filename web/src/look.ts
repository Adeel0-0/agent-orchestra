import { useSyncExternalStore } from "react";
import { keep, kept } from "./kept";

/** The new look is the usual one. The old one is still there for a while: Settings goes back to
 * it. All of the new one is in the `look*.css` files, under `data-look="new"` on the page. */
export type Look = "old" | "new";
const LOOK_KEY = "orchestra-look";
export const OLD_LOOK_ABOUT =
  "How Orchestra looked before. Changes at once, and nothing you wrote or opened is lost.";

export function storedLook(): Look {
  return kept(LOOK_KEY) === "old" ? "old" : "new";
}

let shown: Look = "old";
const watchers = new Set<() => void>();

/** Marks the page: once before the first paint, and again when the setting changes. The mark
 * comes before React draws, so that what it measures is already in the new look. */
export function showLook(look: Look) {
  const { dataset } = document.documentElement;
  if (look === "new") dataset.look = look;
  else delete dataset.look;
  shown = look;
  watchers.forEach((tell) => tell());
}

/** The setting: keeps it and shows it at once. */
export function chooseLook(look: Look) {
  keep(LOOK_KEY, look === "old" ? look : null);
  showLook(look);
}

const watch = (tell: () => void) => {
  watchers.add(tell);
  return () => watchers.delete(tell);
};
/** Whether the few parts whose structure differs are drawn the new way. */
export const useNewLook = (): boolean =>
  useSyncExternalStore(watch, () => shown === "new");
