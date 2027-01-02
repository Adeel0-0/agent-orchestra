import { useEffect, useRef, useState } from "react";
import { newTitle } from "./tidy";

/** The title of a session while it is changed: Enter and leaving the field save it, Escape
 * keeps the old one. */
export function RenameField({
  title,
  save,
  done,
}: {
  title: string;
  save: (title: string) => void;
  /** The field closes; `back` when the keyboard was in it until then. */
  done: (back: boolean) => void;
}) {
  const [text, setText] = useState(title),
    field = useRef<HTMLInputElement>(null),
    over = useRef(false);
  useEffect(() => {
    field.current?.focus();
    field.current?.select();
  }, []);
  function end(saves: boolean, back: boolean) {
    // Closing it takes the focus away, which would save a second time.
    if (over.current) return;
    over.current = true;
    const next = saves ? newTitle(text, title) : null;
    if (next) save(next);
    done(back);
  }
  return (
    <input
      ref={field}
      className="rename-field"
      aria-label="Session title"
      value={text}
      maxLength={400}
      onChange={(event) => setText(event.target.value)}
      onBlur={() => end(true, false)}
      onKeyDown={(event) => {
        if (event.nativeEvent.isComposing) return;
        if (event.key !== "Enter" && event.key !== "Escape") return;
        event.preventDefault();
        // Elsewhere Escape stops an agent.
        event.stopPropagation();
        end(event.key === "Enter", true);
      }}
    />
  );
}
