import { useId, useRef, useState } from "react";
import { filterModels } from "./composer";
import type { Model } from "./types";

/** A model field with its own list. Any model id can be typed, also one that isn't
 * listed; only what is typed filters the list, so opening it shows every model. */
export function ModelPicker({
  value,
  onChange,
  models,
  disabled,
  label = "Model",
  placeholder = "Default model",
}: {
  value: string;
  onChange: (value: string) => void;
  models: readonly Model[];
  disabled: boolean;
  /** Its accessible name, where a page has more than one. */
  label?: string;
  placeholder?: string;
}) {
  const [open, setOpen] = useState(false),
    [typed, setTyped] = useState(false),
    [active, setActive] = useState(-1);
  const listId = useId(),
    list = useRef<HTMLUListElement>(null);
  const shown = filterModels(models, typed ? value : "");
  const visible = open && !disabled && shown.length > 0;

  function show() {
    setOpen(true);
    setTyped(false);
    setActive(-1);
  }
  function choose(id: string) {
    onChange(id);
    setOpen(false);
  }
  function move(step: number) {
    const next = (active + step + shown.length) % shown.length;
    setActive(next);
    list.current?.children[next]?.scrollIntoView({ block: "nearest" });
  }

  return (
    <div className="model-picker">
      <input
        role="combobox"
        aria-label={label}
        aria-expanded={visible}
        aria-controls={listId}
        aria-autocomplete="list"
        aria-activedescendant={
          visible && active >= 0 ? `${listId}-${active}` : undefined
        }
        autoComplete="off"
        spellCheck={false}
        placeholder={placeholder}
        title={value || "The agent's default model"}
        value={value}
        disabled={disabled}
        onFocus={show}
        onClick={() => !open && show()}
        onBlur={() => setOpen(false)}
        onChange={(event) => {
          onChange(event.target.value);
          setOpen(true);
          setTyped(true);
          setActive(-1);
        }}
        onKeyDown={(event) => {
          if (event.key === "Enter") {
            // Choosing a model must not send the message.
            event.preventDefault();
            if (visible && active >= 0) choose(shown[active].id);
            else setOpen(false);
          } else if (event.key === "Escape" && visible) {
            // Closes the list only; Escape would also stop the turn.
            event.stopPropagation();
            setOpen(false);
          } else if (event.key === "ArrowDown" || event.key === "ArrowUp") {
            event.preventDefault();
            if (!visible) show();
            else if (event.key === "ArrowDown") move(1);
            else move(active < 0 ? 0 : -1);
          }
        }}
      />
      {visible && (
        <ul id={listId} role="listbox" aria-label="Models" ref={list}>
          {shown.map((model, index) => (
            <li
              key={model.id}
              id={`${listId}-${index}`}
              role="option"
              aria-selected={model.id === value}
              className={index === active ? "active" : undefined}
              // Keeps the focus in the field, so the click arrives before the blur.
              onMouseDown={(event) => event.preventDefault()}
              onClick={() => choose(model.id)}
            >
              <strong>{model.name ?? model.id}</strong>
              {model.name && <small>{model.id}</small>}
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}
