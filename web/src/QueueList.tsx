import { Image as ImageIcon, X } from "lucide-react";
import { useNewLook } from "./look";
import type { QueuedMessage } from "./queue";

/** The messages waiting for the running turn, above the message box. */
export function QueueList({
  queue,
  state,
  onRemove,
  onSend,
}: {
  queue: readonly QueuedMessage[];
  /** On hold, only the user sends them; otherwise they are sent by themselves. */
  state: "waiting" | "held" | "disconnected";
  onRemove: (id: number) => void;
  onSend: () => void;
}) {
  const isNew = useNewLook(),
    heading = (
      <div className="queue-heading">
        <span>
          {state === "waiting"
            ? "Next, when this turn is done"
            : state === "held"
              ? "On hold"
              : "Waiting for the connection"}
        </span>
        {state === "held" && (
          <button type="button" className="button" onClick={onSend}>
            Send now
          </button>
        )}
      </div>
    ),
    list = (
      <ol>
        {queue.map((message) => (
          <li key={message.id}>
            <span>{message.text}</span>
            {message.images.length > 0 && (
              <small>
                <ImageIcon size={13} /> {message.images.length}
              </small>
            )}
            <button
              type="button"
              className="icon-button"
              aria-label={`Remove queued message: ${message.text}`}
              onClick={() => onRemove(message.id)}
            >
              <X size={14} />
            </button>
          </li>
        ))}
      </ol>
    );
  // The new look puts your words first, and under them when they are sent.
  return (
    <section className="queue" aria-label="Queued messages">
      {!isNew && heading}
      {list}
      {isNew && heading}
    </section>
  );
}
