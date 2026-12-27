import type { FormEvent, RefObject } from "react";
import { Send, ShieldCheck, Square, X } from "lucide-react";
import { accessName, accessText } from "./access";
import { atEdge, recall } from "./composer";
import type { PendingImage } from "./images";
import { useNewLook } from "./look";
import { ModelPicker } from "./ModelPicker";
import type { Model } from "./types";

/** The message box, with who gets the message and what they may do. */
export function MessageBox({
  box,
  agentSelect,
  text,
  placeholder,
  images,
  sent,
  recalled,
  agents,
  agent,
  model,
  models,
  access,
  separate,
  busy,
  submitting,
  onWrite,
  onRecall,
  onSubmit,
  onStop,
  onAgent,
  onModel,
  onAddImages,
  onRemoveImage,
}: {
  box: RefObject<HTMLTextAreaElement | null>;
  agentSelect: RefObject<HTMLSelectElement | null>;
  text: string;
  placeholder: string;
  images: readonly PendingImage[];
  /** What was sent before, oldest first, and the one that is shown again now. */
  sent: readonly string[];
  recalled: number | null;
  agents: readonly { id: string; name: string }[];
  agent: string;
  model: string;
  models: readonly Model[];
  access: string;
  /** The session works in its own copy of the project. */
  separate: boolean;
  busy: boolean;
  submitting: boolean;
  onWrite: (text: string) => void;
  onRecall: (text: string, index: number | null) => void;
  onSubmit: (event?: FormEvent) => void;
  onStop: () => void;
  onAgent: (id: string) => void;
  onModel: (model: string) => void;
  onAddImages: (files: File[]) => void;
  onRemoveImage: (index: number) => void;
}) {
  const isNew = useNewLook();
  return (
    <form
      className="composer"
      onSubmit={onSubmit}
      onDragOver={(event) => {
        if (event.dataTransfer.types.includes("Files")) event.preventDefault();
      }}
      onDrop={(event) => {
        if (!event.dataTransfer.files.length) return;
        event.preventDefault();
        onAddImages([...event.dataTransfer.files]);
      }}
    >
      {images.length > 0 && (
        <div className="pending-images" aria-label="Attached images">
          {images.map((img, index) => (
            <div key={img.url} className="pending-image">
              <img src={img.url} alt={`Attached image ${index + 1}`} />
              <button
                type="button"
                className="icon-button"
                aria-label={`Remove image ${index + 1}`}
                onClick={() => onRemoveImage(index)}
              >
                <X size={13} />
              </button>
            </div>
          ))}
        </div>
      )}
      <textarea
        onPaste={(event) => {
          const files = [...event.clipboardData.files].filter((f) =>
            f.type.startsWith("image/"),
          );
          if (!files.length) return;
          event.preventDefault();
          onAddImages(files);
        }}
        ref={box}
        aria-label="Message"
        placeholder={placeholder}
        value={text}
        onChange={(event) => onWrite(event.target.value)}
        onKeyDown={(event) => {
          if (
            (event.key === "ArrowUp" || event.key === "ArrowDown") &&
            !(event.shiftKey || event.ctrlKey || event.altKey) &&
            !(event.metaKey || event.nativeEvent.isComposing) &&
            (!text || recalled !== null)
          ) {
            const step = event.key === "ArrowUp" ? -1 : 1;
            const caret = event.currentTarget.selectionStart;
            if (!atEdge(text, caret, step)) return;
            const earlier = recall(sent, recalled, step);
            if (earlier) {
              event.preventDefault();
              onRecall(earlier.text, earlier.index);
            }
          }
          if (
            event.key === "Enter" &&
            !event.shiftKey &&
            !event.nativeEvent.isComposing
          ) {
            event.preventDefault();
            onSubmit();
          }
        }}
        rows={3}
      />
      <div className="composer-controls">
        <label className="agent-picker">
          <span className={`mini-avatar ${agent}`} />
          <select
            aria-label="Agent"
            ref={agentSelect}
            value={agent}
            disabled={busy}
            onChange={(event) => onAgent(event.target.value)}
          >
            {agents.map((item) => (
              <option key={item.id} value={item.id}>
                {item.name}
              </option>
            ))}
          </select>
        </label>
        <ModelPicker
          value={model}
          onChange={onModel}
          models={models}
          disabled={busy}
        />
        <span
          className={`permission-label ${access}`}
          title={accessText(agent, access)}
        >
          <ShieldCheck size={12} />
          {accessName(access)}
        </span>
        {isNew && (
          <span className="place-label">
            {separate ? "Separate copy" : "Project folder"}
          </span>
        )}
        <div className="composer-buttons">
          {busy && (
            <button
              type="button"
              className="stop-button"
              aria-label="Stop turn"
              onClick={onStop}
            >
              <Square size={13} fill="currentColor" />
              Stop
            </button>
          )}
          {/* In the new look it is always there, so that Stop doesn't move. */}
          {(isNew || !busy || text.trim()) && (
            <button
              className="send-button"
              aria-label={busy ? "Queue message" : "Send message"}
              title={busy ? "Send when this turn is done" : "Send"}
              disabled={!text.trim() || submitting}
            >
              {isNew ? busy ? "Queue" : "Send" : <Send size={17} />}
            </button>
          )}
        </div>
      </div>
    </form>
  );
}
