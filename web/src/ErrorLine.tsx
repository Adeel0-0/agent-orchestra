import { X } from "lucide-react";

/** What went wrong, at the top of the page it happened on. */
export function ErrorLine({
  text,
  dismiss,
}: {
  text: string;
  dismiss: () => void;
}) {
  if (!text) return null;
  return (
    <div className="global-error" role="alert">
      <span>{text}</span>
      <button
        type="button"
        className="icon-button"
        aria-label="Dismiss error"
        onClick={dismiss}
      >
        <X size={14} />
      </button>
    </div>
  );
}
