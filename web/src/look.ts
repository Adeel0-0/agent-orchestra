import { useSyncExternalStore } from "react";

/** The new look is a preview: off until the user turns it on in Settings. All of it is in
 * `look.css`, under `data-look="new"` on the page. */
export type Look = "old" | "new";
const LOOK_KEY = "orchestra-look";

export function storedLook(): Look {
  try {
    return localStorage.getItem(LOOK_KEY) === "new" ? "new" : "old";
  } catch {
    return "old";
  }
}

function saveLook(look: Look) {
  try {
    if (look === "new") localStorage.setItem(LOOK_KEY, look);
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
