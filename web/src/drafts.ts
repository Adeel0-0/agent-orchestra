import type { PendingImage } from "./images";

/** What is written in the message box and not sent. */
export type Draft = {
  text: string;
  images: PendingImage[];
  /** What was there before an earlier message was put over it to be changed. */
  under?: Draft;
};
export const NOTHING: Draft = { text: "", images: [] };

/** An earlier message, in the box to be changed. What was written there comes back later. */
export const over = (now: Draft, earlier: Draft): Draft => ({
  text: earlier.text,
  images: earlier.images,
  under: { text: now.text, images: now.images },
});

/** The box when `sent` has left it: what was added since, and the draft that lay under it. */
export function afterSending(now: Draft, sent: Draft): Draft {
  const { under = NOTHING } = now,
    added = now.text === sent.text ? "" : now.text;
  return {
    text: [added, under.text].filter(Boolean).join("\n\n"),
    images: [
      ...now.images.filter((image) => !sent.images.includes(image)),
      ...under.images,
    ],
  };
}
