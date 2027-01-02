import {
  useId,
  useLayoutEffect,
  useRef,
  useState,
  type KeyboardEvent,
  type ReactNode,
  type RefObject,
} from "react";
import { flushSync } from "react-dom";
import { Check } from "lucide-react";

const ITEMS =
  '[role="menuitemradio"]:not(:disabled), [role="menuitem"], .menu-note button';
const GAP = 6,
  EDGE = 8;

/** Puts the menu beside its button, where there is more room, and inside the window. */
function place(menu: HTMLElement, button: HTMLElement) {
  const at = button.getBoundingClientRect(),
    above = at.top - GAP - EDGE,
    below = innerHeight - at.bottom - GAP - EDGE,
    up = below < Math.min(menu.scrollHeight, 320) && above > below;
  menu.style.maxHeight = `${Math.max(up ? above : below, 120)}px`;
  const size = menu.getBoundingClientRect();
  menu.style.left = `${Math.max(EDGE, Math.min(at.left - GAP, innerWidth - size.width - EDGE))}px`;
  menu.style.top = `${up ? at.top - GAP - size.height : at.bottom + GAP}px`;
}

/** The next entry in a direction: up and down go to another row, left and right stay in it. */
function next(items: HTMLElement[], from: number, key: string) {
  const row = (item: HTMLElement) =>
      Math.round(item.getBoundingClientRect().top),
    step = key === "ArrowDown" || key === "ArrowRight" ? 1 : -1,
    across = key === "ArrowLeft" || key === "ArrowRight";
  if (from < 0) return items[step > 0 ? 0 : items.length - 1];
  if (across) {
    const other = items[from + step];
    return other && row(other) === row(items[from]) ? other : items[from];
  }
  for (let at = from + step; items[at]; at += step)
    if (row(items[at]) !== row(items[from])) {
      // Into a row with several: to the chosen one, else to its first.
      const line = items.filter((item) => row(item) === row(items[at]));
      return line.find((item) => item.ariaChecked === "true") ?? line[0];
    }
  return items[step > 0 ? 0 : items.length - 1];
}

/** Where the keyboard goes in a menu that opens: its field, else what is chosen. */
const firstOf = (menu: HTMLElement) =>
  menu.querySelector<HTMLElement>("input") ??
  menu.querySelector<HTMLElement>('[aria-checked="true"]') ??
  menu.querySelector<HTMLElement>(ITEMS) ??
  menu;

/** A button that says the choice, and a menu with what else there is. */
export function Menu({
  label,
  text,
  strong,
  title,
  disabled,
  button,
  opened,
  icon,
  children,
}: {
  /** What is chosen here, for the accessible name: "Model". */
  label: string;
  /** What is chosen now. */
  text: string;
  strong?: boolean;
  title?: string;
  disabled?: boolean;
  button?: RefObject<HTMLElement | null>;
  opened?: () => void;
  /** Instead of the text, for a menu of things to do. */
  icon?: ReactNode;
  children: (close: () => void) => ReactNode;
}) {
  const own = useRef<HTMLButtonElement>(null),
    menu = useRef<HTMLDivElement>(null),
    id = useId();
  // The menu has its content (`open`) before the browser shows it (`shown`).
  const [open, setOpen] = useState(false),
    [shown, setShown] = useState(false);
  const close = () => {
    menu.current?.hidePopover();
    own.current?.focus({ preventScroll: true });
  };
  /** The browser says that it has shown a menu a moment later, and what was typed until then
   * would be lost. So the content is there before, and the browser itself puts the focus on
   * what has `autofocus` while it shows the menu. */
  function prepare(box: HTMLElement) {
    opened?.();
    flushSync(() => setOpen(true));
    firstOf(box).setAttribute("autofocus", "");
  }
  useLayoutEffect(() => {
    const box = menu.current,
      at = own.current;
    if (!shown || !box || !at) return;
    place(box, at);
    for (const part of [box, ...box.querySelectorAll("[autofocus]")])
      part.removeAttribute("autofocus");
    const inside = box.contains(document.activeElement)
      ? (document.activeElement as HTMLElement)
      : firstOf(box);
    inside.focus({ preventScroll: true });
    inside.scrollIntoView({ block: "nearest" });
    // The list may grow when the agent has answered.
    const watch = new ResizeObserver(() => place(box, at));
    for (const part of box.children) watch.observe(part);
    return () => watch.disconnect();
  }, [shown]);
  function keys(event: KeyboardEvent<HTMLDivElement>) {
    if (event.nativeEvent.isComposing) return;
    if (event.key === "Escape") {
      // Closes the menu only: outside it Escape leaves a page or stops an agent.
      event.preventDefault();
      event.stopPropagation();
      close();
      return;
    }
    if (event.key === "Tab") {
      menu.current?.hidePopover();
      return;
    }
    const field = event.target instanceof HTMLInputElement,
      items = [...menu.current!.querySelectorAll<HTMLElement>(ITEMS)],
      from = items.indexOf(document.activeElement as HTMLElement);
    if (field && event.key === "Enter") {
      event.preventDefault();
      // Nothing was looked for: Enter doesn't choose what happens to be the first.
      if ((event.target as HTMLInputElement).value.trim()) items[0]?.click();
      return;
    }
    const moves = field
      ? ["ArrowDown", "ArrowUp"]
      : ["ArrowDown", "ArrowUp", "ArrowLeft", "ArrowRight", "Home", "End"];
    if (!moves.includes(event.key)) return;
    event.preventDefault();
    event.stopPropagation();
    const to =
      event.key === "Home"
        ? items[0]
        : event.key === "End"
          ? items.at(-1)
          : next(items, from, event.key);
    to?.focus();
  }
  return (
    <span className="menu-place">
      <button
        type="button"
        ref={(element) => {
          own.current = element;
          if (button) button.current = element;
        }}
        className={
          icon ? "menu-dots" : strong ? "menu-button strong" : "menu-button"
        }
        aria-label={`${label}: ${text}`}
        aria-haspopup="menu"
        aria-expanded={open}
        title={title}
        disabled={disabled}
        popoverTarget={id}
      >
        {icon ?? <span>{text}</span>}
      </button>
      <div
        id={id}
        ref={menu}
        className="menu"
        popover="auto"
        tabIndex={-1}
        onBeforeToggle={(event) => {
          if (event.newState === "open") prepare(event.currentTarget);
        }}
        onToggle={(event) => {
          const now = event.newState === "open";
          setOpen(now);
          setShown(now);
        }}
        onKeyDown={keys}
        onBlur={(event) => {
          // A key such as F8 went elsewhere. The button closes the menu by itself.
          const to = event.relatedTarget;
          if (to && to !== own.current && !event.currentTarget.contains(to))
            event.currentTarget.hidePopover();
        }}
      >
        {open && children(close)}
      </div>
    </span>
  );
}

/** The entries. A field or a note of the menu stands outside of it. */
export const MenuList = ({
  label,
  children,
}: {
  label: string;
  children: ReactNode;
}) => (
  <div role="menu" aria-label={label}>
    {children}
  </div>
);

/** One choice of a menu, with a line that says what it means. */
export function MenuChoice({
  name,
  about,
  end,
  chosen,
  choose,
}: {
  name: string;
  about?: ReactNode;
  end?: string;
  chosen: boolean;
  choose: () => void;
}) {
  return (
    <button
      type="button"
      className="menu-choice"
      role="menuitemradio"
      aria-checked={chosen}
      tabIndex={-1}
      onClick={choose}
    >
      <Check size={14} aria-hidden="true" />
      <span className="menu-name">{name}</span>
      {end && <span className="menu-end">{end}</span>}
      {about && <span className="menu-about">{about}</span>}
    </button>
  );
}
