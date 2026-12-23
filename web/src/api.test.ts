import { afterEach, describe, expect, it, vi } from "vitest";
import { Api, ConfirmError } from "./api";

const answer = (status: number, body: unknown) =>
  vi.stubGlobal("fetch", () =>
    Promise.resolve(new Response(JSON.stringify(body), { status })),
  );
const failure = (): Promise<unknown> =>
  new Api("token").request("/x", "POST", {}).then(
    () => null,
    (e: unknown) => e,
  );

describe("refused requests", () => {
  afterEach(() => vi.unstubAllGlobals());

  it("say what has to be confirmed when the server asks", async () => {
    answer(409, { error: "Pushes somewhere new", confirm: "https://new" });
    const e = await failure();
    expect(e).toBeInstanceOf(ConfirmError);
    expect((e as ConfirmError).message).toBe("Pushes somewhere new");
    expect((e as ConfirmError).confirm).toBe("https://new");
  });
  it("are plain errors otherwise", async () => {
    answer(409, { error: "A turn is already running" });
    const e = await failure();
    expect(e).toBeInstanceOf(Error);
    expect(e).not.toBeInstanceOf(ConfirmError);
    expect((e as Error).message).toBe("A turn is already running");
  });
});
