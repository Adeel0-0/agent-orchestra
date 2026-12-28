import { useSyncExternalStore } from "react";

/** The new look is the usual one. The old one is still there for a while: Settings goes back to
 * it. All of the new one is in the `look*.css` files, under `data-look="new"` on the page. */
export type Look = "old" | "new";
const LOOK_KEY = "orchestra-look";
/** The next start has another port, and what a browser keeps belongs to one port. */
export const OLD_LOOK_ABOUT =
  "How Orchestra looked before. It lasts until Orchestra is started again, and nothing you wrote or opened is lost.";

export function storedLook(): Look {
  try {
    return localStorage.getItem(LOOK_KEY) === "old" ? "old" : "new";
  } catch {
    return "new";
  }
}

function saveLook(look: Look) {
  try {
    if (look === "old") localStorage.setItem(LOOK_KEY, look);
    else localStorage.removeItem(LOOK_KEY);
  } catch {
    // Not remembered across reloads; still works for this window.
  }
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
  saveLook(look);
  showLook(look);
}

const watch = (tell: () => void) => {
  watchers.add(tell);
  return () => watchers.delete(tell);
};
/** Whether the few parts whose structure differs are drawn the new way. */
export const useNewLook = (): boolean =>
  useSyncExternalStore(watch, () => shown === "new");
