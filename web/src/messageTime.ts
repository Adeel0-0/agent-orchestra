/** The page is in English, so its days are too; whether a day has 24 hours or two times 12 is
 * the user's own habit, when their language is English. */
const LOCALE =
  typeof navigator !== "undefined" && /^en\b/.test(navigator.language ?? "")
    ? navigator.language
    : "en-GB";

const startOfDay = (date: Date, days = 0) =>
  new Date(date.getFullYear(), date.getMonth(), date.getDate() + days);

/** "14:32" today, with the day before it when it was another one. In seconds since 1970. */
export function shortTime(at: number, now: number, locale = LOCALE): string {
  const then = new Date(at * 1000),
    today = new Date(now * 1000),
    time = then.toLocaleTimeString(locale, {
      hour: "2-digit",
      minute: "2-digit",
    });
  if (then >= startOfDay(today)) return time;
  if (then >= startOfDay(today, -1)) return `Yesterday ${time}`;
  const day = then.toLocaleDateString(locale, {
    day: "numeric",
    month: "short",
    ...(then.getFullYear() === today.getFullYear() ? {} : { year: "numeric" }),
  });
  return `${day} ${time}`;
}

export const fullTime = (at: number, locale = LOCALE): string =>
  new Date(at * 1000).toLocaleString(locale, {
    dateStyle: "full",
    timeStyle: "short",
  });
