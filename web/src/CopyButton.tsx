import { useEffect, useRef, useState } from "react";
import { shortcut } from "./composer";

/** How long the button says what it did. */
const SAID_MS = 2000;

/** Copies a text. Where the clipboard is refused, it selects `shown`, so that the user can copy
 * it with the keyboard. */
export function CopyButton({
  label,
  text,
  shown,
}: {
  /** What it copies, for a screen reader: "Copy code". */
  label: string;
  text: () => string;
  shown: () => Element | null | undefined;
}) {
  const [done, setDone] = useState<"copied" | "selected" | null>(null),
    timer = useRef<ReturnType<typeof setTimeout>>(undefined);
  useEffect(() => () => clearTimeout(timer.current), []);
  async function copy() {
    let how: "copied" | "selected" = "copied";
    try {
      await navigator.clipboard.writeText(text());
    } catch {
      const element = shown();
      if (!element) return;
      getSelection()?.selectAllChildren(element);
      how = "selected";
    }
    setDone(how);
    clearTimeout(timer.current);
    timer.current = setTimeout(() => setDone(null), SAID_MS);
  }
  const said =
    done === "copied" ? "Copied" : done ? `Press ${shortcut("C")}` : "";
  return (
    <>
      <button
        type="button"
        className="quiet-button"
        aria-label={label}
        onClick={() => void copy()}
      >
        {said || "Copy"}
      </button>
      <span className="unseen" role="status">
        {said}
      </span>
    </>
  );
}
