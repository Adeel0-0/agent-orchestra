import { useEffect, useState } from "react";

/** Below this the old sidebar lies over the page. */
const SMALL = 760;

function useMedia(query: string): boolean {
  const [matches, setMatches] = useState(() => matchMedia(query).matches);
  useEffect(() => {
    const list = matchMedia(query),
      update = () => setMatches(list.matches);
    update();
    list.addEventListener("change", update);
    return () => list.removeEventListener("change", update);
  }, [query]);
  return matches;
}

/** Whether the sidebar is shown. In the new look it makes room for the changes in a middle
 * window, and is a drawer over the page then; its own setting stays as the user left it. */
export function useRail(isNew: boolean, diffOpen: boolean) {
  const [wide, setWide] = useState(isNew || innerWidth >= SMALL),
    [drawer, setDrawer] = useState(false);
  const narrow = useMedia("(max-width: 900px)"),
    middle = useMedia("(max-width: 1239px)");
  const tucked = isNew && (narrow || (middle && diffOpen));
  useEffect(() => {
    if (!tucked) setDrawer(false);
  }, [tucked]);
  useEffect(() => {
    if (isNew) return;
    const small = matchMedia(`(max-width: ${SMALL - 1}px)`);
    const collapse = () => {
      if (small.matches) setWide(false);
    };
    collapse();
    small.addEventListener("change", collapse);
    return () => small.removeEventListener("change", collapse);
  }, [isNew]);
  return {
    shown: tucked ? drawer : wide,
    /** It lies over the page, and closes when something in it was chosen. */
    over: tucked && drawer,
    toggle: () => (tucked ? setDrawer((now) => !now) : setWide((now) => !now)),
    /** After a choice in the sidebar. */
    chosen: () => {
      if (isNew) setDrawer(false);
      else setWide(innerWidth >= SMALL);
    },
    /** To see the page behind it. */
    close: () => {
      if (isNew) setDrawer(false);
      else if (innerWidth < SMALL) setWide(false);
    },
  };
}
