/** What the page remembers from one start of Orchestra to the next. Every start has another
 * port, and `localStorage` belongs to one port, but cookies belong to the address. For the same
 * reason every other program that serves pages on this computer can read and write them: only
 * harmless choices belong here, never a key or a name, and whoever reads one checks its value. */
const YEAR = 60 * 60 * 24 * 365;

export function kept(name: string): string | null {
  try {
    for (const pair of document.cookie.split("; ")) {
      const at = pair.indexOf("=");
      if (pair.slice(0, at) === name) return pair.slice(at + 1);
    }
  } catch {
    // Cookies are off: nothing is remembered.
  }
  return null;
}

/** Keeps a choice; null forgets it. */
export function keep(name: string, value: string | null) {
  try {
    document.cookie = `${name}=${value ?? ""}; path=/; samesite=strict; max-age=${value === null ? 0 : YEAR}`;
  } catch {
    // Not remembered; it still works for this window.
  }
}
