import type { Model } from "./types";

/** More models than this are not worth scrolling through; typing narrows them. */
const SHOWN_MODELS = 100;

/** The models whose name or id has every word of the query. */
export function filterModels(models: readonly Model[], query: string): Model[] {
  const words = query.toLowerCase().split(/\s+/).filter(Boolean);
  return models
    .filter((model) => {
      const text = `${model.name ?? ""} ${model.id}`.toLowerCase();
      return words.every((word) => text.includes(word));
    })
    .slice(0, SHOWN_MODELS);
}

/** One step through the prompts sent before (oldest first), from `index`; null is a new
 * message. Returns null when there is nowhere to go. */
export function recall(
  sent: readonly string[],
  index: number | null,
  step: -1 | 1,
): { index: number | null; text: string } | null {
  if (!sent.length || (index === null && step === 1)) return null;
  const next = Math.max(0, (index ?? sent.length) + step);
  return next >= sent.length
    ? { index: null, text: "" }
    : { index: next, text: sent[next] };
}

/** Whether an arrow key would leave the text: the caret is on its first or last line. */
export function atEdge(text: string, caret: number, step: -1 | 1): boolean {
  return !(step === -1 ? text.slice(0, caret) : text.slice(caret)).includes(
    "\n",
  );
}

const IS_MAC =
  typeof navigator !== "undefined" && /Mac/i.test(navigator.platform ?? "");

/** A shortcut as this system writes it: "Shift+P" is Ctrl+Shift+P, or ⌘⇧P on a Mac. */
export function shortcut(keys: string, mac = IS_MAC): string {
  return mac ? `⌘${keys.replace("Shift+", "⇧")}` : `Ctrl+${keys}`;
}
