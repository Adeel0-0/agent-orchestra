import {
  createContext,
  useContext,
  useEffect,
  useRef,
  type ReactNode,
} from "react";
import { X } from "lucide-react";

/** What a screen reader should say. A dialog hides everything outside it, so an open one
 * repeats it. */
export const Spoken = createContext("");
export const Speaker = () => (
  <p className="unseen" aria-live="polite">
    {useContext(Spoken)}
  </p>
);

export function Dialog({
  title,
  children,
  close,
  label,
  error,
  wide,
}: {
  title: string;
  children: ReactNode;
  close: () => void;
  label?: string;
  error?: string;
  wide?: boolean;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    const element = dialog.current!;
    element.showModal();
    return () => element.close();
  }, []);
  return (
    <dialog
      ref={dialog}
      className={wide ? "dialog wide" : "dialog"}
      aria-label={title}
      onCancel={(event) => {
        event.preventDefault();
        close();
      }}
    >
      <div className="dialog-heading">
        <h2>{title}</h2>
        <button
          className="icon-button"
          aria-label={label ?? `Close ${title.toLowerCase()}`}
          onClick={close}
        >
          <X size={18} />
        </button>
      </div>
      {error && (
        <p className="global-error" role="alert">
          {error}
        </p>
      )}
      {children}
      <Speaker />
    </dialog>
  );
}
