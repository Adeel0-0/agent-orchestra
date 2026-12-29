import { visible } from "./tools";

/** What an agent says it can work with (`GET /api/players/{id}/options`). */
export type OfferedModel = {
  id: string;
  name: string;
  about: string;
  /** The one the agent takes when none is named. */
  default: boolean;
  /** An older or rarer one, which stands apart. */
  more: boolean;
  efforts: readonly string[];
  default_effort: string | null;
  /** The agent lists it only together with a level. */
  needs_effort: boolean;
};
export type Offer = { models: readonly OfferedModel[]; error: string | null };

const text = (value: unknown) => (typeof value === "string" ? value : "");

/** The agent's program wrote this, so nothing about its form is taken for granted. */
export function readOffer(answer: unknown): Offer {
  const { models, error } = (answer ?? {}) as Record<string, unknown>,
    seen = new Set<string>();
  const read = (Array.isArray(models) ? models : []).flatMap(
    (item: Record<string, unknown> | null) => {
      const id = text(item?.id);
      if (!item || !id || seen.has(id)) return [];
      seen.add(id);
      const efforts = Array.isArray(item.efforts) ? item.efforts : [];
      return [
        {
          id,
          name: visible(text(item.name)) || visible(id),
          about: visible(text(item.about)),
          default: item.default === true,
          more: item.more === true,
          efforts: efforts.filter((level) => typeof level === "string"),
          default_effort: text(item.default_effort) || null,
          needs_effort: item.needs_effort === true,
        },
      ];
    },
  );
  return { models: read, error: text(error) ? visible(text(error)) : null };
}

/** `model` is empty when the agent decides. */
export const modelOf = (offer: Offer | null, model: string) =>
  offer?.models.find((item) => (model ? item.id === model : item.default));

/** Whether the menu needs its own entry for "the agent decides": some agents don't list one,
 * and then nobody could go back to it. OpenRouter always needs a model. */
export const lacksDefault = (offer: Offer | null, player: string) =>
  offer !== null && player !== "openrouter" && !modelOf(offer, "");

export const effortsOf = (offer: Offer | null, model: string) =>
  modelOf(offer, model)?.efforts ?? [];

/** The levels to choose from; `null` leaves it to the agent. */
export function levelsOf(
  offer: Offer | null,
  model: string,
): readonly (string | null)[] {
  const efforts = effortsOf(offer, model);
  if (!efforts.length || modelOf(offer, model)?.needs_effort) return efforts;
  return [null, ...efforts];
}

/** The level for a model that was just chosen: the one from before, if it has that. */
export function effortFor(
  offer: Offer | null,
  model: string,
  effort: string | null,
): string | null {
  const levels = levelsOf(offer, model);
  if (levels.includes(effort)) return effort;
  if (!levels.length || levels.includes(null)) return null;
  return levels.includes("medium") ? "medium" : levels[0];
}

const EFFORTS: Record<string, string> = {
  minimal: "Minimal",
  low: "Low",
  medium: "Medium",
  high: "High",
  xhigh: "Extra high",
  max: "Max",
  ultra: "Ultra",
};
export const effortName = (level: string) =>
  Object.hasOwn(EFFORTS, level) ? EFFORTS[level] : visible(level);

/** The choice in a few words, for the button. */
export function modelLabel(
  offer: Offer | null,
  model: string,
  effort: string | null,
): string {
  const found = modelOf(offer, model),
    // Claude Code: "Default (recommended)", and "Opus 5.6 · For complex work" about it.
    really = /^default\b/i.test(found?.name ?? "")
      ? /^(.{1,40}?) · /.exec(found!.about)?.[1]
      : undefined;
  const name =
    really ?? found?.name ?? (model ? visible(model) : "Default model");
  return effort ? `${name}, ${effortName(effort).toLowerCase()}` : name;
}

/** Every word of the query has to be somewhere in the name, the id or the description. */
export function findModels(
  offer: Offer | null,
  query: string,
): readonly OfferedModel[] {
  const words = query.toLowerCase().split(/\s+/).filter(Boolean);
  return (offer?.models ?? []).filter((model) => {
    const all = `${model.name} ${model.id} ${model.about}`.toLowerCase();
    return words.every((word) => all.includes(word));
  });
}
