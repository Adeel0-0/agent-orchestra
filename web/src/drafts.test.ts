import { describe, expect, it } from "vitest";
import { afterSending, NOTHING, over, type Draft } from "./drafts";

const image = (url: string) => ({ media_type: "image/png", data: "x", url });
const draft = (text: string, ...urls: string[]): Draft => ({
  text,
  images: urls.map(image),
});

describe("an earlier message in the message box", () => {
  it("keeps what was written there", () => {
    const now = draft("half a thought", "a"),
      shown = over(now, draft("the old one"));
    expect(shown).toMatchObject({ text: "the old one", under: now });
    expect(afterSending(shown, shown)).toEqual(now);
  });
  it("lies over an empty box too, so that the page knows", () => {
    expect(over(NOTHING, draft("one")).under).toEqual(NOTHING);
  });
});

describe("the message box after sending", () => {
  it("is empty", () => {
    const sent = draft("go", "a");
    expect(afterSending(sent, sent)).toEqual(NOTHING);
  });
  it("keeps what was added since", () => {
    const sent = draft("go", "a"),
      now = { text: "and more", images: [...sent.images, image("b")] };
    expect(afterSending(now, sent)).toEqual(draft("and more", "b"));
  });
  it("has both, when there was a draft and something new", () => {
    const sent = over(draft("draft", "d"), draft("go", "a")),
      now = { ...sent, text: "new" };
    expect(afterSending(now, sent)).toEqual(draft("new\n\ndraft", "d"));
  });
});
