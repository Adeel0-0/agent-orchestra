import { X } from "lucide-react";
import type { PendingImage } from "./images";

/** The images that go with a message, each with a way to take it off again. */
export function PendingImages({
  images,
  remove,
}: {
  images: readonly PendingImage[];
  remove: (index: number) => void;
}) {
  if (!images.length) return null;
  return (
    <div className="pending-images" aria-label="Attached images">
      {images.map((img, index) => (
        <div key={img.url} className="pending-image">
          <img src={img.url} alt={`Attached image ${index + 1}`} />
          <button
            type="button"
            className="icon-button"
            aria-label={`Remove image ${index + 1}`}
            onClick={() => remove(index)}
          >
            <X size={13} />
          </button>
        </div>
      ))}
    </div>
  );
}

/** Images that are pasted or dropped on the element with these handlers. */
export const takesImages = (add: (files: File[]) => void) => ({
  onPaste: (event: React.ClipboardEvent) => {
    const files = [...event.clipboardData.files].filter((file) =>
      file.type.startsWith("image/"),
    );
    if (!files.length) return;
    event.preventDefault();
    add(files);
  },
  onDragOver: (event: React.DragEvent) => {
    if (event.dataTransfer.types.includes("Files")) event.preventDefault();
  },
  onDrop: (event: React.DragEvent) => {
    if (!event.dataTransfer.files.length) return;
    event.preventDefault();
    add([...event.dataTransfer.files]);
  },
});
