import {
  test,
  expect,
  type Locator,
  type Page,
  type Request,
  type WebSocketRoute,
} from "@playwright/test";
import {
  execFileSync,
  spawn,
  type ChildProcessWithoutNullStreams,
} from "node:child_process";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
let child: ChildProcessWithoutNullStreams, project: string;
const fixtureErrors: string[] = [];
// All tests run in the look that ORCHESTRA_E2E_LOOK names: "new" (when it isn't set) or "old".
const LOOK = process.env.ORCHESTRA_E2E_LOOK ?? "new";
if (LOOK !== "old" && LOOK !== "new") throw new Error(`No such look: ${LOOK}`);
/** What the looks do in different ways, and nothing else. The old one makes an empty session in
 * a dialog, whose first message goes through the message box; in the new one a page does both at
 * once, with the runs beside it. */
const AGENTS = {
  codex: "Codex",
  claude: "Claude Code",
  antigravity: "Antigravity",
  openrouter: "OpenRouter",
};
const ways = {
  /** A menu in the new look, a select box in the old one. */
  async pick(page: Page, label: string, name: string) {
    if (LOOK === "old") {
      await page
        .getByLabel(label, { exact: true })
        .selectOption({ label: name });
      return;
    }
    const button = page.getByRole("button", {
      name: new RegExp(`(^|: )${label}: `),
    });
    await button.click();
    await page
      .getByRole("menuitemradio", { name: new RegExp(`^${name}`) })
      .click();
    await expect(button).toHaveAccessibleName(new RegExp(`: ${name}`));
    await expect(button).toBeFocused();
  },
  /** A model by its id, also one that the agent doesn't list. */
  async model(page: Page, label: string, id: string) {
    if (LOOK === "old") {
      await page.getByLabel(label, { exact: true }).fill(id);
      return;
    }
    await page.getByRole("button", { name: new RegExp(`^${label}: `) }).click();
    const field = page.getByRole("textbox", { name: "Find or name a model" });
    const other = page.getByRole("menuitem", { name: "Another model…" });
    await expect(field.or(other)).toBeVisible();
    if (await other.isVisible()) await other.click();
    await expect(field).toBeFocused();
    await field.fill(id);
    await field.press("Enter");
  },
  box: (page: Page) => page.getByRole("textbox", { name: "Message" }),
  /** Where a new session is set up. */
  place: (page: Page) =>
    LOOK === "new"
      ? page.getByRole("form", { name: "New session" })
      : page.getByRole("dialog"),
  open: (page: Page) =>
    page
      .getByRole("button", { name: "New session", exact: true })
      .first()
      .click(),
  /** Starts a session with its first message. `ready` is what must be true of a session that
   * is there; `write` is done in the text field before the words. */
  async start(
    page: Page,
    text: string,
    how: {
      agent: keyof typeof AGENTS;
      model?: string;
      access?: string;
      says?: string;
      separate?: boolean;
      enter?: boolean;
      write?: (box: Locator) => Promise<void>;
      ready?: () => Promise<void>;
    },
  ) {
    const isNew = LOOK === "new",
      box = ways.box(page),
      place = ways.place(page);
    await ways.open(page);
    // The title says where it will be. Another page's rules had hidden it once.
    if (isNew)
      await expect(
        page.getByRole("heading", { name: /^New session in / }),
      ).toBeVisible();
    await ways.pick(page, "Session agent", AGENTS[how.agent]);
    if (how.model) await ways.model(page, "Session model", how.model);
    if (how.access) await ways.pick(page, "Session permissions", how.access);
    if (how.says) await expect(place).toContainText(how.says);
    if (how.separate && isNew)
      await ways.pick(page, "Works in", "Separate copy");
    else if (how.separate)
      await page.getByRole("checkbox", { name: /Isolated copy/ }).check();
    if (!isNew) {
      await page.getByRole("button", { name: "Create session" }).click();
      await expect(place).not.toBeVisible();
      await how.ready?.();
    }
    await how.write?.(box);
    await box.fill(text);
    await expect(box).toHaveValue(text);
    const send = page.getByRole("button", {
      name: isNew ? "Start" : "Send message",
      exact: true,
    });
    await expect(send).toBeEnabled();
    if (how.enter) await box.press("Enter");
    else await send.click();
    await expect(place).not.toBeVisible();
    if (isNew) await how.ready?.();
  },
  async run(page: Page, kind: "Race" | "Relay") {
    if (LOOK === "new") await ways.open(page);
    else await page.getByRole("button", { name: "New run" }).click();
    await page.getByRole("radio", { name: new RegExp(kind) }).check();
  },
  theme: (page: Page, name: "Light" | "Dark") =>
    LOOK === "new"
      ? page.getByRole("radio", { name }).check()
      : page.getByLabel("Appearance").selectOption({ label: name }),
};
/** In the new look: what is chosen holds from the next message, and nothing goes out with
 * other access than the user chose. A session is open whose model was just changed. */
async function changeDuringAConversation(page: Page) {
  const box = ways.box(page),
    model = page.getByRole("button", { name: /^Model: / }),
    access = page.getByRole("button", { name: /^Access: / }),
    deny = page.getByRole("button", { name: "Deny", exact: true }),
    note = (text: string) => page.getByText(text, { exact: true });
  await expect(model).toHaveAccessibleName(/^Model: Fixture Large/);
  await expect(note("From here on: model fixture-large.")).toBeVisible();

  const patches: unknown[] = [],
    sent: string[] = [];
  let sessionAt = "",
    key = "";
  const listen = (request: Request) => {
    if (request.method() === "PATCH") {
      patches.push(request.postDataJSON());
      sessionAt = request.url();
      key = request.headers().authorization ?? "";
    }
    if (request.url().endsWith("/messages"))
      sent.push(request.postDataJSON().prompt);
  };
  page.on("request", listen);
  // While a turn runs, the choice is shown and waits.
  await expect(access).toHaveAccessibleName("Access: Read only");
  await box.fill("Change while it works");
  await box.press("Enter");
  await expect(deny).toBeVisible();
  await ways.pick(page, "Access", "Edit");
  await model.click();
  await page.getByRole("menuitemradio", { name: "High", exact: true }).click();
  await expect(model).toHaveAccessibleName(/^Model: Fixture Large, high$/);
  await page.waitForTimeout(300);
  expect(patches).toEqual([]);
  await deny.click();
  await expect(note("From here on: thinking high, access Edit.")).toBeVisible();
  expect(patches).toEqual([{ permission: "edit", effort: "high" }]);

  // The server refuses a change: the message that waits doesn't go out with the old access.
  await page.route("**/api/sessions/*", (route) =>
    route.request().method() === "PATCH"
      ? route.fulfill({ status: 409, json: { error: "Not now" } })
      : route.fallback(),
  );
  await box.fill("One more turn");
  await box.press("Enter");
  await expect(deny).toBeVisible();
  await ways.pick(page, "Access", "Read only");
  await box.fill("Only with less access");
  await box.press("Enter");
  await deny.click();
  await expect(page.getByRole("alert")).toContainText("Not now");
  await expect(access).toHaveAccessibleName("Access: Edit");
  await expect(
    page.getByRole("region", { name: "Queued messages" }),
  ).toContainText("Only with less access");
  // Also not a little later: the queue tries again when the server is only busy.
  await page.waitForTimeout(1500);
  expect(sent).toEqual(["Change while it works", "One more turn"]);
  await page.unroute("**/api/sessions/*");
  await page.getByRole("button", { name: "Dismiss error" }).click();
  await page.getByRole("button", { name: /^Remove queued message/ }).click();

  // A choice is taken back while the server still answers the first one: the last one counts.
  let answer = () => {};
  const slow = new Promise<void>((done) => (answer = done));
  await page.route("**/api/sessions/*", async (route) => {
    if (route.request().method() === "PATCH") await slow;
    await route.fallback();
  });
  patches.length = 0;
  await ways.pick(page, "Access", "Full access");
  await expect.poll(() => patches.length).toBe(1);
  await ways.pick(page, "Access", "Edit");
  await box.fill("With Edit after all");
  await box.press("Enter");
  await page.waitForTimeout(300);
  expect(sent).toHaveLength(2);
  answer();
  await expect(deny).toBeVisible();
  expect(patches).toEqual([{ permission: "full" }, { permission: "edit" }]);
  expect(sent.at(-1)).toBe("With Edit after all");
  await expect(access).toHaveAccessibleName("Access: Edit");
  await page.unroute("**/api/sessions/*");

  // Escape closes an open menu, also when nothing in it has the focus, and never the agent
  // behind it.
  await access.click();
  await expect(access).toHaveAttribute("aria-expanded", "true");
  await page.evaluate(() => (document.activeElement as HTMLElement).blur());
  await page.keyboard.press("Escape");
  await expect(access).toHaveAttribute("aria-expanded", "false");
  await page.waitForTimeout(300);
  await expect(deny).toBeVisible();

  // A key that goes elsewhere leaves no menu open behind it.
  await access.click();
  await expect(access).toHaveAttribute("aria-expanded", "true");
  await box.evaluate((field) => field.focus());
  await expect(access).toHaveAttribute("aria-expanded", "false");
  await expect(box).toBeFocused();

  // The old look doesn't show a choice that waits, so it doesn't hold there.
  const look = async (old: boolean) => {
    await page.getByRole("button", { name: "Settings", exact: true }).click();
    await page
      .getByRole("checkbox", { name: /^Old look/ })
      .setChecked(old, { timeout: 5000 });
    await page.keyboard.press("Escape");
    await expect(page.getByRole("dialog")).toHaveCount(0);
  };
  patches.length = 0;
  await ways.pick(page, "Access", "Full access");
  await look(true);
  // The model that was chosen in the new look: another one would start a new session.
  await expect(page.getByLabel("Model", { exact: true })).toHaveValue(
    "fixture-large",
  );
  await look(false);
  await expect(access).toHaveAccessibleName("Access: Edit");
  await deny.click();
  // The server refuses a change until the turn is over, which takes a moment on a busy computer.
  await expect(page.locator(".turn-line").last()).toHaveClass(/\bdone\b/);

  // Another window changes the session: this one shows it at once.
  const answered = await page.evaluate(
    async ([url, authorization]) => {
      const response = await fetch(url, {
        method: "PATCH",
        headers: { authorization, "Content-Type": "application/json" },
        body: JSON.stringify({ permission: "read-only" }),
      });
      return `${response.status} ${await response.text()}`;
    },
    [sessionAt, key],
  );
  expect(answered).toMatch(/^200 /);
  await expect(note("From here on: access Read only.")).toBeVisible();
  await expect(access).toHaveAccessibleName("Access: Read only");
  expect(patches).toEqual([{ permission: "read-only" }]);
  page.off("request", listen);
}
test.beforeEach(async ({ context }) => {
  // As the setting keeps it: only the old look is stored.
  if (LOOK === "old")
    await context.addCookies([
      {
        name: "orchestra-look",
        value: "old",
        domain: "127.0.0.1",
        path: "/",
        sameSite: "Strict",
      },
    ]);
});
type Ready = {
  url: string;
  project: string;
};
/** Starts a server of its own, on a port of its own as every start of Orchestra. */
async function startServer(): Promise<[ChildProcessWithoutNullStreams, Ready]> {
  // The fixture server (crates/orchestra/examples/ui_fixture.rs): the real app server and page
  // with a made-up agent. ORCHESTRA_E2E_FIXTURE is the full path of one that is already built.
  const fixture = process.env.ORCHESTRA_E2E_FIXTURE;
  const [program, args] = fixture
    ? [fixture, []]
    : [
        "cargo",
        ["run", "-q", "--locked", "-p", "orchestra", "--example", "ui_fixture"],
      ];
  const child = spawn(program, args, {
    cwd: resolve(".."),
    env: process.env,
    stdio: "pipe",
  });
  const ready = await new Promise<Ready>((yes, no) => {
    let output = "";
    const timer = setTimeout(
      () => no(new Error("Fixture server timed out")),
      590000, // the first `cargo run` compiles the server
    );
    child.stdout.on("data", (chunk) => {
      output += chunk;
      const match = output.match(/ORCHESTRA_E2E_READY (.+)\r?\n/);
      if (match) {
        clearTimeout(timer);
        yes(JSON.parse(match[1]));
      }
    });
    child.stderr.on("data", (chunk) => fixtureErrors.push(String(chunk)));
    child.once("error", (error) => {
      clearTimeout(timer);
      no(error); // there is no such program
    });
    child.once("exit", (code) => {
      clearTimeout(timer);
      no(new Error(`Fixture exited ${code}\n${fixtureErrors.join("")}`));
    });
  });
  return [child, ready];
}
/** A one-use address of the page. It lasts a minute, so each test asks for its own. */
const freshLink = () =>
  new Promise<string>((yes, no) => {
    let output = "";
    const timer = setTimeout(() => no(new Error("No address came")), 5000);
    const read = (chunk: Buffer) => {
      output += chunk;
      const match = output.match(/ORCHESTRA_E2E_LINK (.+?)\r?\n/);
      if (!match) return;
      clearTimeout(timer);
      child.stdout.off("data", read);
      yes(match[1]);
    };
    child.stdout.on("data", read);
    child.stdin.write("link\n");
  });
async function stopServer(child: ChildProcessWithoutNullStreams | undefined) {
  if (child?.pid && child.exitCode === null && child.signalCode === null) {
    const exit = new Promise<number | null>((resolve) =>
      child.once("exit", resolve),
    );
    child.stdin.end("stop\n");
    expect(await exit, fixtureErrors.join("\n")).toBe(0);
    expect(fixtureErrors).toEqual([]);
  }
}
test.beforeAll(async () => {
  test.setTimeout(600000); // the first `cargo run` compiles the fixture server
  const [started, ready] = await startServer();
  child = started;
  project = ready.project;
});
/** The run that is open: a dialog in the old look, a page in the new one. */
const openRun = (page: Page) =>
  LOOK === "new"
    ? page.getByRole("region", { name: /^(Race|Relay): / })
    : page.getByRole("dialog");
/** How the run stands. The page also says of each agent that it finished. */
const runState = (page: Page, word: string) =>
  LOOK === "new"
    ? openRun(page).getByRole("status").first().getByText(word)
    : openRun(page).getByText(word);
async function closeRun(page: Page) {
  if (LOOK === "new") await page.keyboard.press("Escape");
  else await page.getByRole("button", { name: "Close run" }).click();
  await expect(openRun(page)).toHaveCount(0);
}
test.afterAll(() => stopServer(child));
test("cold start, folder selection, approval, diff, model switch and themes", async ({
  page,
}) => {
  const browserErrors: string[] = [];
  page.on("pageerror", (error) => browserErrors.push(error.message));
  let socket: WebSocketRoute;
  let serverSocket: WebSocketRoute;
  const servers: WebSocketRoute[] = [];
  const connections: string[] = [];
  await page.routeWebSocket(/\/api\/sessions\/.*\/events/, (ws) => {
    socket = ws;
    connections.push(ws.url());
    serverSocket = ws.connectToServer();
    servers.push(serverSocket);
  });
  const url = await freshLink();
  await page.goto(url);
  await expect(
    page.getByRole("heading", { name: "Open a project to start" }),
  ).toBeVisible();
  await expect(page).not.toHaveURL(/bootstrap=/);
  await expect(
    page.getByRole("button", { name: "Settings", exact: true }),
  ).toBeVisible();
  // Nothing to compare yet: no empty panel, and the page scrolls at its edge.
  await expect(
    page.getByRole("complementary", { name: "Changes", exact: true }),
  ).not.toBeVisible();
  const edges = await page.evaluate(() => ({
    welcome: document.querySelector(".welcome")!.getBoundingClientRect().right,
    main: document.querySelector("main")!.getBoundingClientRect().right,
  }));
  expect(edges.welcome).toBe(edges.main);
  await expect(page.locator(".sidebar .open-folder kbd")).not.toHaveText("⌘");
  // Who is ready, and what the others need, in the server's own words.
  const agents = page.locator(".welcome");
  await expect(agents.getByText("Codex", { exact: true })).toBeVisible();
  await expect(
    agents.getByText("Configure a key privately in a terminal"),
  ).toBeVisible();
  await page.screenshot({ path: "test-results/start.png" });
  await page
    .getByRole("button", { name: "Open folder", exact: true })
    .first()
    .click();
  await expect(
    page.getByText("Sample project", { exact: true }).first(),
  ).toBeVisible();
  // No promise that Codex would ask: it never does at this level.
  await ways.start(page, "Change the greeting to goodbye", {
    agent: "codex",
    access: "Read only",
    says: "never asks",
  });
  await expect(page.getByRole("button", { name: "Allow edit" })).toBeVisible();
  await page.getByRole("button", { name: "Allow edit" }).click();
  await expect(
    page.getByText("The file now prints", { exact: false }),
  ).toBeVisible();
  await expect(
    page.getByRole("button", { name: /greeting.py/ }).first(),
  ).toBeVisible();
  await page
    .getByRole("button", { name: /greeting.py/ })
    .first()
    .click();
  await expect(
    page.getByText('+print("goodbye")', { exact: false }),
  ).toBeVisible();
  await page.screenshot({
    path: "test-results/workspace-light.png",
    fullPage: true,
  });
  // Drop the live socket and verify journal replay does not duplicate the turn.
  const count = connections.length;
  await socket!.close({ code: 1012, reason: "Offline acceptance disconnect" });
  await serverSocket!.close();
  await expect.poll(() => connections.length).toBe(count + 1);
  expect(new URL(connections.at(-1)!).searchParams.get("after")).not.toBe("0");
  await expect(
    page.getByText("The file now prints", { exact: false }),
  ).toHaveCount(1);
  // In the old look another model starts a new session, in the new one only another agent.
  if (LOOK === "old") {
    await ways.model(page, "Model", "fixture-large");
    await page
      .getByRole("textbox", { name: "Message" })
      .fill("Another test on the selected model");
    await page.getByRole("button", { name: "Send message" }).click();
  } else
    await ways.start(page, "Another test on the selected model", {
      agent: "codex",
      model: "fixture-large",
    });
  await expect(page.getByRole("button", { name: "Allow edit" })).toBeVisible();
  await page.getByRole("button", { name: "Deny", exact: true }).click();
  await expect(
    page.getByText("No files changed.", { exact: true }),
  ).toBeVisible();
  // The user's refusal is not the tool's failure.
  await expect(page.locator(".tool-card")).toContainText("Denied by you");
  await expect(page.getByText("You denied: greeting.py")).toBeVisible();
  // No text is too small to read.
  const smallest = await page.evaluate(() =>
    Math.min(
      ...[...document.querySelectorAll("body *")]
        .filter((el) =>
          [...el.childNodes].some(
            (n) => n.nodeType === Node.TEXT_NODE && n.textContent!.trim(),
          ),
        )
        .map((el) => parseFloat(getComputedStyle(el).fontSize)),
    ),
  );
  expect(smallest).toBeGreaterThanOrEqual(12);
  // A delayed response for the old session must not overwrite the new view.
  const firstSession = new URL(connections[0]).pathname.split("/")[3];
  let releaseOld!: () => void;
  let observedOld!: () => void;
  const delayed = new Promise<void>((resolve) => {
    releaseOld = resolve;
  });
  const requested = new Promise<void>((resolve) => {
    observedOld = resolve;
  });
  await page.route(`**/api/sessions/${firstSession}/diff`, async (route) => {
    observedOld();
    await delayed;
    await route.fulfill({
      json: {
        base_commit: "old",
        diff: "diff --git a/stale.py b/stale.py\n+WRONG OLD VIEW\n",
        untracked: [],
        truncated: false,
      },
    });
  });
  await page
    .getByRole("button", {
      name: "Change the greeting to goodbye",
      exact: true,
    })
    .click();
  await requested;
  await page
    .getByRole("button", {
      name: "Another test on the selected model",
      exact: true,
    })
    .click();
  await expect(
    page.getByText("No files changed.", { exact: true }),
  ).toBeVisible();
  const oldResponse = page.waitForResponse((response) =>
    response.url().endsWith(`/sessions/${firstSession}/diff`),
  );
  releaseOld();
  await oldResponse;
  await expect(
    page.getByRole("button", { name: /greeting.py/ }).first(),
  ).toBeVisible();
  await expect(page.getByText("WRONG OLD VIEW", { exact: false })).toHaveCount(
    0,
  );
  await page.unroute(`**/api/sessions/${firstSession}/diff`);
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await ways.theme(page, "Dark");
  await expect(page.locator("html")).toHaveAttribute("data-theme", "dark");
  await expect(page.locator("body")).toHaveCSS(
    "color",
    LOOK === "new" ? "rgb(233, 234, 230)" : "rgb(227, 234, 244)",
  );
  await page.getByRole("button", { name: "Close settings" }).click();
  await page.screenshot({
    path: "test-results/workspace-dark.png",
    fullPage: true,
  });
  await page.setViewportSize({ width: 820, height: 900 });
  await expect(
    page.getByRole("complementary", { name: "Changes", exact: true }),
  ).not.toBeVisible();
  await expect(page.getByRole("textbox", { name: "Message" })).toBeVisible();
  const width = await page.evaluate(() => document.documentElement.scrollWidth);
  expect(width).toBeLessThanOrEqual(820);
  await page.screenshot({
    path: "test-results/workspace-narrow.png",
    fullPage: true,
  });
  if (LOOK === "new") {
    // Behind an open drawer nothing takes the focus, whichever way the user goes.
    const list = page.getByRole("complementary", {
      name: "Projects and sessions",
    });
    await page.getByRole("button", { name: "Toggle projects" }).click();
    await expect(list).toBeVisible();
    for (const key of ["Tab", "Shift+Tab"])
      for (let step = 0; step < 25; step++) {
        await page.keyboard.press(key);
        expect(
          await page.evaluate(() =>
            Boolean(document.activeElement!.closest("main, .changes")),
          ),
        ).toBe(false);
      }
    await page.keyboard.press("Escape");
    await expect(list).not.toBeVisible();
    await page.keyboard.press("Tab");
    await expect(page.locator("main :focus, .changes :focus")).toHaveCount(1);
  }
  const storage = await page.evaluate(() => ({
    local: Object.keys(localStorage).sort(),
    session: Object.keys(sessionStorage),
  }));
  expect(storage).toEqual({ local: [], session: [] });
  // Nothing but the choices, and only for this computer's own pages.
  const cookies = await page.context().cookies();
  expect(cookies.map(({ name, value }) => `${name}=${value}`).sort()).toEqual(
    LOOK === "old"
      ? ["orchestra-look=old", "orchestra-theme=dark"]
      : ["orchestra-theme=dark"],
  );
  for (const cookie of cookies)
    expect(cookie).toMatchObject({ domain: "127.0.0.1", sameSite: "Strict" });
  await page.reload();
  await expect(
    page.getByRole("heading", { name: "Reconnect to your workspace" }),
  ).toBeVisible();
  // The first screen has the chosen theme too: a dark window must not start with a white one.
  const html = page.locator("html");
  await expect(html).toHaveAttribute("data-theme", "dark");
  // The next start has another port, and still knows the theme and the look.
  const [again, next] = await startServer();
  const { origin } = new URL(next.url);
  expect(origin).not.toBe(new URL(url).origin);
  await page.goto(origin);
  await expect(
    page.getByRole("heading", { name: "Reconnect to your workspace" }),
  ).toBeVisible();
  await expect(html).toHaveAttribute("data-theme", "dark");
  await page.goto("about:blank");
  await page.goto(next.url);
  await expect(
    page.getByRole("heading", { name: "Open a project to start" }),
  ).toBeVisible();
  await expect(html).toHaveAttribute("data-theme", "dark");
  if (LOOK === "old") await expect(html).not.toHaveAttribute("data-look");
  else await expect(html).toHaveAttribute("data-look", "new");
  await page.goto("about:blank");
  await stopServer(again);
  expect(browserErrors).toEqual([]);
  await page.close();
  await Promise.all(servers.map((server) => server.close()));
});

test("isolated session: approve an edit, commit, verify state and merge back", async ({
  page,
}) => {
  const browserErrors: string[] = [];
  page.on("pageerror", (error) => browserErrors.push(error.message));
  // git may check files out with CRLF (core.autocrlf); compare text only.
  const greeting = () =>
    readFileSync(join(project, "greeting.py"), "utf8").replaceAll("\r", "");
  // The first test left its edit uncommitted in the project; start clean.
  execFileSync("git", ["-C", project, "checkout", "--", "greeting.py"]);
  await page.goto(await freshLink());
  // The project opened by the first test is remembered and selected again.
  await expect(
    page.getByText("Sample project", { exact: true }).first(),
  ).toBeVisible();
  const review = page.getByRole("region", { name: "Review" });
  await ways.start(page, "Change the greeting in isolation", {
    agent: "codex",
    separate: true,
    ready: () => expect(review.getByText(/^orchestra\//)).toBeVisible(),
  });
  await page.getByRole("button", { name: "Allow edit" }).click();
  await expect(
    page.getByText("The file now prints", { exact: false }).last(),
  ).toBeVisible();
  // The agent worked in its own folder: the project is untouched.
  expect(greeting()).toBe('print("hello")\n');
  await expect(
    review.getByText("1 uncommitted · 0 commits ahead"),
  ).toBeVisible();
  await expect(review.getByRole("button", { name: "Merge" })).toBeDisabled();
  await review.getByRole("button", { name: "Commit" }).click();
  await review.getByLabel("Commit message").fill("Say goodbye");
  await review
    .getByRole("button", { name: "Commit", exact: true })
    .last()
    .click();
  await expect(
    review.getByText("0 uncommitted · 1 commit ahead"),
  ).toBeVisible();
  await expect(
    page.getByText(/Committed [0-9a-f]+: Say goodbye/),
  ).toBeVisible();
  await review.getByRole("button", { name: "Merge" }).click();
  await expect(review.getByRole("alert")).toContainText("Merge orchestra/");
  await review
    .getByRole("alert")
    .getByRole("button", { name: "Merge" })
    .click();
  await expect(review.getByText(/This session was merged/)).toBeVisible();
  await expect(page.getByText("Git diff is unavailable")).toHaveCount(0);
  expect(greeting()).toBe('print("goodbye")\n');
  await page.screenshot({
    path: "test-results/review-merged.png",
    fullPage: true,
  });
  expect(browserErrors).toEqual([]);
  await page.close();
});

test("runs: a race keeps one entry, a relay finishes after an approving review", async ({
  page,
}) => {
  const browserErrors: string[] = [];
  page.on("pageerror", (error) => browserErrors.push(error.message));
  const greeting = () =>
    readFileSync(join(project, "greeting.py"), "utf8").replaceAll("\r", "");
  await page.goto(await freshLink());
  await expect(
    page.getByText("Sample project", { exact: true }).first(),
  ).toBeVisible();

  // Race: two agents edit the same file in their own copies; keep the second.
  await ways.run(page, "Race");
  await page.getByLabel("Run task").fill("Change the greeting");
  await ways.pick(page, "Entrant 1 agent", "Antigravity");
  await ways.pick(page, "Entrant 2 agent", "Antigravity");
  await page.getByRole("button", { name: "Start race" }).click();
  const run = openRun(page);
  await expect(runState(page, "Finished")).toBeVisible();
  await expect(run.getByRole("button", { name: "Keep this one" })).toHaveCount(
    2,
  );
  await run.getByRole("button", { name: "Keep this one" }).nth(1).click();
  await run.getByRole("button", { name: "Keep and merge" }).click();
  await expect(
    run.getByText("Kept", { exact: true }).filter({ visible: true }),
  ).toHaveCount(1);
  expect(greeting()).toBe('print("hi from antigravity")\n');
  await page.screenshot({ path: "test-results/run-race.png", fullPage: true });
  await closeRun(page);

  // Relay: the implementer edits, the reviewer approves in round 1.
  await ways.run(page, "Relay");
  await page.getByLabel("Run task").fill("Tidy the greeting");
  await ways.pick(page, "Implementer agent", "Antigravity");
  await ways.pick(page, "Reviewer agent", "Claude Code");
  await page.getByRole("button", { name: "Start relay" }).click();
  await expect(runState(page, "Finished")).toBeVisible();
  await expect(run.getByText("Round 1: approved")).toBeVisible();
  await page.screenshot({ path: "test-results/run-relay.png", fullPage: true });
  await run.getByRole("button", { name: "Open session" }).first().click();
  await expect(run).toHaveCount(0);
  await expect(page.getByRole("dialog")).not.toBeVisible();
  await expect(page.getByText("Updated greeting.py.").first()).toBeVisible();
  expect(browserErrors).toEqual([]);
  await page.close();
});

test("session search, slash commands and desktop notification setting", async ({
  page,
  context,
}) => {
  const browserErrors: string[] = [];
  page.on("pageerror", (error) => browserErrors.push(error.message));
  await context.grantPermissions(["notifications"]);
  await page.goto(await freshLink());
  await expect(
    page.getByText("Sample project", { exact: true }).first(),
  ).toBeVisible();
  // The newest session opens by itself, also while all projects are being watched.
  await expect(page.locator(".session-item.selected")).toHaveCount(1);
  await expect(page.locator(".message.user").first()).toBeVisible();

  // Search finds a session by its assistant reply, not only by title.
  await page.getByLabel("Search sessions").fill("offline acceptance");
  const hit = page.locator(".search-hit").first();
  await expect(hit).toContainText("Agent:");
  await expect(hit).toContainText("offline acceptance");
  await page.getByLabel("Search sessions").fill("no such words anywhere");
  await expect(page.getByText("No sessions match.")).toBeVisible();
  await page.getByLabel("Search sessions").fill("");
  await expect(page.locator(".search-hit")).toHaveCount(0);

  // While the agent works, the next messages can be written and wait their turn.
  const box = ways.box(page);
  const allow = page.getByRole("button", { name: "Allow edit" });
  const queue = page.getByRole("region", { name: "Queued messages" });
  // As the server does while it cleans up after a turn: refuse the first try.
  let refusals = 0;
  await page.route("**/api/sessions/*/messages", async (route) => {
    if (
      refusals === 0 &&
      route.request().postDataJSON().prompt === "Queue test two"
    ) {
      refusals++;
      await route.fulfill({
        status: 409,
        json: { error: "A turn is already running in this session" },
      });
    } else await route.continue();
  });
  await ways.start(page, "Queue test one", {
    agent: "codex",
    access: "Read only",
    enter: true,
  });
  await expect(allow).toBeVisible();
  await expect(box).toHaveValue("");
  await box.fill("Queue test two");
  await box.press("Enter");
  await box.fill("Queue test three");
  await page.getByRole("button", { name: "Queue message" }).click();
  await expect(queue.getByRole("listitem")).toHaveCount(2);
  await expect(page.locator(".message.user")).toHaveCount(1);
  await page.screenshot({ path: "test-results/queue.png" });
  await queue
    .getByRole("button", { name: "Remove queued message: Queue test three" })
    .click();
  await page.getByRole("button", { name: "Deny", exact: true }).click();
  // The second message is sent by itself, once.
  await expect(page.locator(".message.user")).toHaveCount(2);
  await expect(queue).toHaveCount(0);
  await expect(allow).toBeVisible();
  expect(refusals).toBe(1);
  // A stopped turn holds the queue until the user says so.
  await box.fill("Queue test four");
  await box.press("Enter");
  await box.fill("/stop");
  await box.press("Enter");
  const sendNow = queue.getByRole("button", { name: "Send now" });
  await expect(sendNow).toBeVisible();
  await expect(page.locator(".message.user")).toHaveCount(2);
  // Looking at a session that is ready must not release it.
  const sessionList = page.locator(".session-list");
  await sessionList
    .getByRole("button", {
      name: "Another test on the selected model",
      exact: true,
    })
    .click();
  await expect(page.locator(".message.user")).toHaveCount(1);
  await sessionList
    .getByRole("button", { name: "Queue test one", exact: true })
    .click();
  await expect(sendNow).toBeVisible();
  await page.waitForTimeout(500);
  await expect(page.locator(".message.user")).toHaveCount(2);
  await sendNow.click();
  await expect(page.locator(".message.user")).toHaveCount(3);
  await expect(page.locator(".message.user").last()).toContainText(
    "Queue test four",
  );
  await expect(allow).toBeVisible();
  await page.getByRole("button", { name: "Deny", exact: true }).click();
  await expect(page.getByRole("button", { name: "Stop turn" })).toHaveCount(0);
  await expect(page.locator(".message-author").last()).toContainText("Codex");
  // Up brings back what was sent before.
  await box.press("ArrowUp");
  await expect(box).toHaveValue("Queue test four");
  await box.press("ArrowDown");
  await expect(box).toHaveValue("");

  // The model list belongs to the chosen agent and works with the keyboard.
  if (LOOK === "new") {
    const choice = page.getByRole("button", { name: /^Model: / });
    await ways.pick(page, "Agent", "OpenRouter");
    await expect(choice).toHaveAccessibleName("Model: Choose a model");
    // The field has the focus as soon as the menu is asked for, not a moment later: on a busy
    // computer the first letters were lost.
    const focused = await choice.evaluate((button: HTMLButtonElement) => {
      button.click();
      return document.activeElement?.getAttribute("aria-label");
    });
    expect(focused).toBe("Find or name a model");
    await page.keyboard.press("Escape");
    await expect(choice).toBeFocused();
    await page.keyboard.press("Enter");
    // What is typed at once goes into the menu.
    await page.keyboard.type("large");
    await expect(
      page.getByRole("menuitemradio", { name: /offline model/ }),
    ).toHaveCount(1);
    await page.screenshot({ path: "test-results/models.png" });
    await page.keyboard.press("ArrowDown");
    await page.keyboard.press("Enter");
    await expect(choice).toHaveAccessibleName("Model: Large offline model");
    await expect(choice).toBeFocused();
    // Escape closes the menu and nothing else.
    await page.keyboard.press("Enter");
    await expect(page.getByRole("menu", { name: "Model" })).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(page.getByRole("menu")).toHaveCount(0);
    await expect(choice).toBeFocused();
    await ways.pick(page, "Agent", "Codex");
  } else {
    const model = page.getByLabel("Model", { exact: true });
    await ways.pick(page, "Agent", "OpenRouter");
    const models = page.getByRole("listbox", { name: "Models" });
    await model.fill("large");
    await expect(models.getByRole("option")).toHaveCount(1);
    await page.screenshot({ path: "test-results/models.png" });
    await model.press("ArrowDown");
    await model.press("Enter");
    await expect(model).toHaveValue("fixture-large");
    await expect(models.getByRole("option")).toHaveCount(0);
    await ways.pick(page, "Agent", "Codex");
    await model.click();
    await expect(page.getByText("Large offline model")).toHaveCount(0);
    await model.press("Escape");
  }

  // Slash commands act on the workspace and never reach the agent.
  await box.fill("/help");
  await box.press("Enter");
  await expect(page.getByText(/\/verify: Run the project/)).toBeVisible();
  await box.fill("/model fixture-large");
  await box.press("Enter");
  if (LOOK === "old")
    await expect(page.getByLabel("Model", { exact: true })).toHaveValue(
      "fixture-large",
    );
  else await changeDuringAConversation(page);
  await box.fill("/deploy");
  await box.press("Enter");
  await expect(page.getByText("Unknown command /deploy")).toBeVisible();
  // An unknown command keeps the text, so a prompt like "/tmp is full" is not lost.
  await expect(box).toHaveValue("/deploy");
  // A prompt that only starts like a command goes to the agent: no command runs.
  await box.fill("/help me read this stack trace");
  await expect(box).toHaveValue("/help me read this stack trace");

  // Freeing a blocked session always asks first. The desktop window replaces
  // window.confirm with one that answers later, which would count as a yes.
  await page.evaluate(() => {
    Object.assign(window, { confirm: async () => false });
  });
  const cancels: unknown[] = [];
  await page.route("**/api/sessions/*/cancel", async (route) => {
    cancels.push(route.request().postDataJSON());
    await route.fulfill({ json: {} });
  });
  await page.route("**/api/projects/*/sessions", async (route) => {
    const response = await route.fetch();
    const list = (await response.json()) as { title: string }[];
    await route.fulfill({
      json: list.map((s) =>
        s.title === "Queue test one" ? { ...s, status: "interrupted" } : s,
      ),
    });
  });
  await box.fill("/verify");
  await box.press("Enter");
  const recover = page.getByRole("button", {
    name: "Confirm processes stopped",
  });
  await recover.click();
  const question = page.getByRole("dialog");
  await expect(question).toContainText("does not stop them");
  expect(cancels).toEqual([]);
  await question.getByRole("button", { name: "Cancel" }).click();
  await recover.click();
  await question.getByRole("button", { name: "They are stopped" }).click();
  await expect.poll(() => cancels).toEqual([{ confirm_stopped: true }]);
  await page.unroute("**/api/projects/*/sessions");
  await page.unroute("**/api/sessions/*/cancel");
  await page.getByRole("button", { name: "Dismiss error" }).click();

  // Notifications are opt-in and remembered, and they are about every project.
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await expect(page.getByRole("dialog")).toContainText(
    "any session or run, in any project",
  );
  await page.getByRole("checkbox", { name: /Desktop notifications/ }).check();
  await expect(
    page.getByRole("checkbox", { name: /Desktop notifications/ }),
  ).toBeChecked();
  expect(
    await page.evaluate(() => localStorage.getItem("orchestra-notify")),
  ).toBe("on");
  await page.getByRole("checkbox", { name: /Desktop notifications/ }).uncheck();
  expect(
    await page.evaluate(() => localStorage.getItem("orchestra-notify")),
  ).toBeNull();
  await page.getByRole("button", { name: "Close settings" }).click();

  // Another session asks while the user reads and writes here.
  await ways.start(page, "Background task", {
    agent: "codex",
    separate: true,
    enter: true,
  });
  await expect(allow).toBeVisible();
  const reading = sessionList.getByRole("button", {
    name: "Another test on the selected model",
    exact: true,
  });
  await reading.click();
  await expect(page.locator(".message.user")).toHaveCount(1);
  const foot = page.getByRole("region", { name: "Next for you" });
  // Soon, although all was quiet a moment ago. More time here would hide a watch that sleeps.
  await expect(foot).toContainText("Background task needs approval");
  // The pointer still rests on the sessions: nothing may move below it. The line at the foot
  // says it meanwhile, and the list follows when the pointer has left.
  const listed = page
    .getByRole("region", { name: "Needs you" })
    .getByRole("button", { name: "Go to Background task needs approval" });
  await expect(listed).toHaveCount(0);
  await page.mouse.move(700, 300);
  await expect(listed).toBeVisible();
  // In a low window the lists scroll, and the line at the foot stays in view.
  const size = page.viewportSize()!;
  await page.setViewportSize({ width: 1360, height: 560 });
  const line = (await foot.boundingBox())!;
  expect(line.y + line.height).toBeLessThanOrEqual(560);
  await page.setViewportSize(size);
  const answers: string[] = [];
  page.on("request", (request) => {
    if (/\/permissions\//.test(request.url())) answers.push(request.url());
  });
  await box.fill("my draft ");
  await page.keyboard.press("F8");
  const request = page.getByRole("region", {
    name: "Request from Background task",
  });
  await expect(request).toContainText("greeting.py");
  await expect(
    request.getByRole("region", { name: "Action approval" }),
  ).toBeFocused();
  // Still the same session behind it, with its changes in view.
  await expect(page.locator(".message.user")).toHaveCount(1);
  await expect(
    page.getByRole("complementary", { name: "Changes", exact: true }),
  ).toBeVisible();
  // The line at the foot doesn't repeat the request that is open.
  await expect(foot).not.toContainText("Background task needs approval");
  await page.screenshot({ path: "test-results/request.png" });
  // Escape puts it off.
  await page.keyboard.press("Escape");
  await expect(request).toHaveCount(0);
  await expect(box).toBeFocused();
  await page.keyboard.press("F8");
  await expect(
    request.getByRole("region", { name: "Action approval" }),
  ).toBeFocused();
  // One press answers one request; a hurried second one goes nowhere. The server's reply comes
  // at the worst moment here: the event was first, and the panel has just let go of the request.
  await page.waitForTimeout(350);
  await page.evaluate(() => {
    const real = window.fetch;
    window.fetch = async (...args) => {
      const reply = await real(...args);
      if (!/\/permissions\//.test(String(args[0]))) return reply;
      window.fetch = real;
      const body = await reply.text();
      const panel = document.querySelector(".peek")!;
      if (panel.querySelector(".approval"))
        await new Promise<void>((yes) => {
          const seen = new MutationObserver(() => {
            if (panel.querySelector(".approval")) return;
            seen.disconnect();
            yes();
          });
          seen.observe(panel, { childList: true, subtree: true });
        });
      // The body was read beforehand, so that nothing delays it past this moment.
      return {
        ok: reply.ok,
        status: reply.status,
        headers: reply.headers,
        text: async () => body,
        json: async () => JSON.parse(body),
      } as Response;
    };
  });
  await page.keyboard.press("a");
  await expect(request).toHaveCount(0);
  await page.keyboard.press("a");
  await expect(box).toBeFocused();
  await expect(box).toHaveValue("my draft ");
  await expect(foot).toContainText("Allowed greeting.py · Background task");
  expect(answers).toHaveLength(1);
  // It ends while the user is elsewhere: F8 goes there, Alt+Left comes back.
  await expect(foot).toContainText("Background task finished");
  // The text belongs to the session it was written in: here it could go to another agent.
  await box.fill("my draft for this one");
  await page.keyboard.press("F8");
  await expect(page.getByText("The file now prints")).toBeVisible();
  await expect(box).toHaveValue("");
  await expect(foot).not.toContainText("Background task finished");
  await expect(
    foot.getByRole("button", {
      name: "Back to Another test on the selected model",
    }),
  ).toBeVisible();
  await page.keyboard.press("Alt+ArrowLeft");
  await expect(
    page.getByText("No files changed.", { exact: true }),
  ).toBeVisible();
  await expect(foot.getByRole("button", { name: /^Back to/ })).toHaveCount(0);
  await expect(box).toHaveValue("my draft for this one");
  await box.fill("");

  // What real agents send: Codex names its files in another field, and can ask for more
  // than one action.
  let send!: (event: Record<string, unknown>) => void;
  let seq = 1_000_000;
  await page.routeWebSocket(/\/api\/sessions\/.*\/events/, (ws) => {
    const server = ws.connectToServer();
    server.onMessage((text) => ws.send(text));
    send = (event) =>
      ws.send(
        JSON.stringify({ seq: seq++, timestamp: Date.now() / 1000, ...event }),
      );
  });
  const older = sessionList.getByRole("button", {
    name: "Another test on the selected model",
    exact: true,
  });
  await sessionList
    .getByRole("button", { name: "Queue test one", exact: true })
    .click();
  await older.click();
  await expect(page.locator(".message.user")).toHaveCount(1);
  send({ type: "message.user", text: "Split the module" });
  send({
    type: "tool.started",
    id: "real",
    name: "edit_file",
    input: { paths: ["src/cart.ts", "src/total.ts"] },
  });
  const card = page.locator(".tool-card").last();
  await expect(card).toContainText("Edit 2 files");
  await expect(card).toContainText("src/cart.ts, src/total.ts");
  const ask = page.getByRole("region", { name: "Action approval" }).last();
  send({
    type: "permission.requested",
    request_id: "wide",
    tool: "edit_file",
    input: { paths: ["src/cart.ts"], grant_root: "D:\\code\\shop\\packages" },
    reason: "Needed for the split",
  });
  await expect(
    ask.getByRole("button", {
      name: "Allow edits in packages until this session ends",
    }),
  ).toBeVisible();
  await expect(ask).toContainText("write anywhere in D:\\code\\shop\\packages");
  await expect(ask).not.toContainText("This action only");
  await page.screenshot({ path: "test-results/approval-lasting.png" });
  send({ type: "permission.answered", request_id: "wide", allow: true });
  // The record keeps how far the answer reaches.
  await expect(
    page.getByText(
      "You allowed: src/cart.ts, and edits anywhere in D:\\code\\shop\\packages until this session ends",
    ),
  ).toBeVisible();
  // A tool with a name that breaks careless code must not blank the page.
  send({ type: "tool.started", id: "odd", name: "constructor", input: {} });
  await expect(page.locator(".tool-card").last()).toContainText("constructor");
  send({
    type: "permission.requested",
    request_id: "net",
    tool: "run_command",
    input: {
      command: "npm install stripe",
      cwd: "D:\\code\\shop",
      network: {},
    },
    reason: "The route needs it",
  });
  await expect(ask).toContainText("npm install stripe");
  await expect(ask).toContainText("also asks for network access");
  await expect(ask).not.toContainText("This action only");
  await page.screenshot({ path: "test-results/approval-network.png" });

  // Escape closes the run on top, and doesn't stop the agent that works behind it.
  const stops: string[] = [];
  await page.route("**/api/sessions/*/cancel", async (route) => {
    stops.push(route.request().url());
    await route.fulfill({ json: {} });
  });
  await expect(page.getByRole("button", { name: "Stop turn" })).toBeVisible();
  await sessionList
    .getByRole("button", { name: /^Race: / })
    .first()
    .click();
  await expect(openRun(page)).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(openRun(page)).toHaveCount(0);
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await expect(box).toBeVisible();
  await page.waitForTimeout(200);
  expect(stops).toEqual([]);
  // The same where a new session is set up.
  await ways.open(page);
  await expect(ways.place(page)).toBeVisible();
  if (LOOK === "new") await box.fill("For later");
  await page.keyboard.press("Escape");
  await expect(ways.place(page)).toHaveCount(0);
  // Pressed twice in a hurry; the old look has always taken the second one for "stop".
  if (LOOK === "new") await page.keyboard.press("Escape");
  await page.waitForTimeout(200);
  expect(stops).toEqual([]);
  // It goes back to what was open, and what was written there waits.
  await expect(card).toContainText("constructor");
  await expect(box).toHaveValue("");
  if (LOOK === "new") {
    await ways.open(page);
    await expect(box).toHaveValue("For later");
    await box.fill("");
    await page.keyboard.press("Escape");
  }
  // One key finds projects, and in the new look also sessions, wherever they are.
  await page.keyboard.press("Control+k");
  await page.keyboard.type(LOOK === "new" ? "queue one" : "sample");
  const finds = page.getByRole("dialog");
  if (LOOK === "new") {
    await expect(finds.getByRole("option")).toHaveCount(1);
    await expect(finds.getByRole("option", { selected: true })).toContainText(
      "Queue test one",
    );
    await page.keyboard.press("Enter");
    await expect(finds).toHaveCount(0);
    await expect(box).toBeFocused();
    await expect(page.locator(".message.user")).toHaveCount(6); // three are from the changes
    await older.click();
  } else {
    await finds.getByRole("button", { name: /Sample project/ }).click();
    await expect(finds).toHaveCount(0);
  }

  // Failed is not empty, and a copy that can't be reviewed says why.
  const changes = page.getByRole("complementary", {
    name: "Changes",
    exact: true,
  });
  let refused = 0;
  await page.route("**/api/sessions/*/diff", (route) => {
    refused++;
    return route.fulfill({ status: 500, json: { error: "Git took too long" } });
  });
  await page.route("**/api/sessions/*/review", (route) =>
    route.fulfill({
      json: {
        isolated: true,
        status: "idle",
        verify_command: null,
        branch: null,
        target_branch: null,
        ahead: null,
        dirty: null,
        has_remote: false,
        gh_available: false,
        problem: "The folder of this session is missing",
      },
    }),
  );
  await sessionList
    .getByRole("button", {
      name: "Change the greeting to goodbye",
      exact: true,
    })
    .click();
  await expect(changes).toContainText("Couldn’t read the changes");
  await expect(changes).toContainText("Git took too long");
  await expect(changes).not.toContainText("No changes");
  await expect(changes).toContainText("The folder of this session is missing");
  await expect(changes.getByRole("button", { name: "Merge" })).toHaveCount(0);
  await expect(changes.getByRole("button", { name: "Discard" })).toBeVisible();
  await page.screenshot({ path: "test-results/changes-failed.png" });
  // The page asks when the session opens and once more after its old events. Only then is
  // nothing but the button left to ask again.
  await expect.poll(() => refused).toBe(2);
  await page.unroute("**/api/sessions/*/diff");
  await changes.getByRole("button", { name: "Try again" }).click();
  await expect(changes).not.toContainText("Couldn’t read the changes");
  expect(browserErrors).toEqual([]);
  await page.close();
});

test("paste an image into the message and see it in the transcript", async ({
  page,
}) => {
  const browserErrors: string[] = [];
  page.on("pageerror", (error) => browserErrors.push(error.message));
  // A failed start is not a first run: it says so, and can be tried again.
  let starts = 0;
  await page.route("**/api/settings", async (route) => {
    if (starts++ === 0)
      await route.fulfill({ status: 500, json: { error: "Disk is full" } });
    else await route.continue();
  });
  // A second project, where a session waits for an answer that would last.
  await page.route("**/api/projects", async (route) => {
    const list = await (await route.fetch()).json();
    await route.fulfill({
      json: [...list, { id: "far", path: "/far", name: "api-server" }],
    });
  });
  const far = {
    id: "far-session",
    project_id: "far",
    player: "codex",
    model: null,
    permission: "edit",
    title: "Rate limit login",
    status: "waiting_permission",
    backend_session_id: null,
    worktree: null,
    created: 1,
    updated: 2,
  };
  await page.route("**/api/projects/far/sessions", (route) =>
    route.fulfill({ json: [far] }),
  );
  await page.route("**/api/projects/far/runs", (route) =>
    route.fulfill({ json: [] }),
  );
  await page.routeWebSocket(/far-session\/events/, (ws) => {
    ws.send(JSON.stringify({ seq: 1, type: "message.user", text: "limit" }));
    ws.send(
      JSON.stringify({
        seq: 2,
        type: "permission.requested",
        request_id: "lasting",
        tool: "edit_file",
        input: { paths: ["login.ts"], grant_root: "D:\\api\\src" },
        reason: "",
      }),
    );
  });
  const granted: { url: string; body: unknown }[] = [];
  await page.route("**/api/sessions/far-session/permissions/*", (route) => {
    granted.push({
      url: new URL(route.request().url()).pathname,
      body: route.request().postDataJSON(),
    });
    return route.fulfill({ json: {} });
  });
  await page.goto(await freshLink());
  await expect(
    page.getByRole("heading", { name: "Couldn't load your workspace" }),
  ).toBeVisible();
  await expect(page.getByText("Disk is full")).toBeVisible();
  await expect(page.getByText("Open a project to start")).toHaveCount(0);
  await page.getByRole("button", { name: "Try again" }).click();
  await expect(
    page.getByText("Sample project", { exact: true }).first(),
  ).toBeVisible();
  const box = ways.box(page);
  // Paste a 1x1 PNG the way a browser delivers a screenshot from the clipboard.
  const paste = (el: HTMLElement | SVGElement) => {
    const bytes = Uint8Array.from(
      atob(
        "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==",
      ),
      (c) => c.charCodeAt(0),
    );
    const data = new DataTransfer();
    data.items.add(new File([bytes], "shot.png", { type: "image/png" }));
    el.dispatchEvent(
      new ClipboardEvent("paste", { clipboardData: data, bubbles: true }),
    );
  };
  const attached = page.getByRole("img", { name: "Attached image 1" });
  await ways.start(page, "What is in this screenshot?", {
    agent: "claude",
    write: async (field) => {
      await field.evaluate(paste);
      await expect(attached).toBeVisible();
      await page.getByRole("button", { name: "Remove image 1" }).click();
      await expect(attached).toHaveCount(0);
      await field.evaluate(paste);
      await expect(attached).toBeVisible();
    },
  });
  await expect(page.getByText("I can see 1 image(s).")).toBeVisible();
  // It is listed with its project, and a single key can't grant it.
  await expect(page.getByRole("region", { name: "Needs you" })).toContainText(
    "api-server",
  );
  await page.keyboard.press("F8");
  const lasting = page.getByRole("region", {
    name: "Request from Rate limit login",
  });
  await expect(
    lasting.getByRole("region", { name: "Action approval" }),
  ).toBeFocused();
  await page.waitForTimeout(350);
  await page.keyboard.press("a");
  await page.waitForTimeout(150);
  expect(granted).toEqual([]);
  await lasting
    .getByRole("button", {
      name: "Allow edits in src until this session ends",
    })
    .click();
  await expect(lasting).toHaveCount(0);
  expect(granted).toEqual([
    {
      url: "/api/sessions/far-session/permissions/lasting",
      body: { allow: true },
    },
  ]);
  const shown = page.getByRole("img", { name: "Image you attached" });
  await expect(shown).toBeVisible();
  // The picture really loaded from the server (not a broken image).
  await expect
    .poll(() => shown.evaluate((img: HTMLImageElement) => img.naturalWidth))
    .toBe(1);
  await expect(page.getByRole("img", { name: "Attached image 1" })).toHaveCount(
    0,
  );

  // The server gets the same image again, from what it kept of the first message.
  if (LOOK === "new") {
    await page.getByRole("button", { name: "Try again", exact: true }).click();
    await expect(page.getByText("I can see 1 image(s).")).toHaveCount(2);
    await expect(shown).toHaveCount(2);
    await expect(page.getByText("Sent again as a new message.")).toBeVisible();
  }

  // The look changes in the middle of a turn: at once, and nothing is lost.
  await ways.start(page, "Change the look", { agent: "codex", enter: true });
  const request = page
    .locator(".transcript")
    .getByRole("region", { name: "Action approval" });
  await expect(request).toBeVisible();
  const card = page.locator(".tool-card");
  await card.locator("summary").click();
  await box.fill("Queued before the change");
  await box.press("Enter");
  await box.fill("Not sent yet");
  await page.evaluate(() => {
    const kept = [".transcript .approval", ".tool-card", "textarea"].map(
      (part) => document.querySelector(part),
    );
    Object.assign(window, { kept });
  });
  const html = page.locator("html");
  const setting = page.getByRole("checkbox", { name: /^Old look/ });
  const stored = () =>
    page
      .context()
      .cookies()
      .then(
        (all) =>
          all.find(({ name }) => name === "orchestra-look")?.value ?? null,
      );
  async function choose(look: "old" | "new") {
    await page.getByRole("button", { name: "Settings", exact: true }).click();
    await setting.setChecked(look === "old");
    if (look === "new") await expect(html).toHaveAttribute("data-look", "new");
    else await expect(html).not.toHaveAttribute("data-look");
    expect(await stored()).toBe(look === "old" ? "old" : null);
    await page.getByRole("button", { name: "Close settings" }).click();
    await expect(box).toHaveValue("Not sent yet");
    await expect(
      page
        .getByRole("region", { name: "Queued messages" })
        .getByRole("listitem"),
    ).toHaveText("Queued before the change");
    await expect(card).toHaveAttribute("open");
    await expect(request.getByRole("button", { name: "Deny" })).toBeEnabled();
    // The same parts of the page, not new ones that look like them.
    expect(
      await page.evaluate(() =>
        (window as unknown as { kept: Element[] }).kept.map(
          (part) => part.isConnected,
        ),
      ),
    ).toEqual([true, true, true]);
    // The line under a turn, and one mark for all that waits: only in the new look.
    const marks = () =>
      page.evaluate(
        () =>
          [...document.querySelectorAll("body *")].filter(
            (part) =>
              getComputedStyle(part).clipPath.startsWith("polygon") &&
              part.checkVisibility(),
          ).length,
      );
    await expect(page.locator(".turn-line.waiting")).toHaveCount(
      look === "new" ? 1 : 0,
    );
    expect(await marks()).toBe(look === "new" ? 1 : 0);
  }
  await expect(setting).toHaveCount(0);
  await choose(LOOK === "new" ? "old" : "new");
  await page.screenshot({ path: "test-results/other-look.png" });
  await choose(LOOK);
  // A task that was written in the new look and not started outlives the change, too.
  if (LOOK === "old") await choose("new");
  const task = page.getByRole("form", { name: "New session" });
  await page.keyboard.press("Control+n");
  await task.getByRole("textbox", { name: "Message" }).fill("A task for later");
  await task.getByRole("radio", { name: "Race" }).check();
  await page.keyboard.press("Escape");
  await choose("old");
  await choose("new");
  await page.keyboard.press("Control+n");
  await expect(task.getByRole("radio", { name: "Race" })).toBeChecked();
  await expect(task.getByLabel("Run task")).toHaveValue("A task for later");
  await task.getByLabel("Run task").fill("");
  await page.keyboard.press("Escape");
  await expect(task).toHaveCount(0);
  if (LOOK === "old") await choose("old");
  await page
    .getByRole("button", { name: "Remove queued message", exact: false })
    .click();
  await request.getByRole("button", { name: "Deny" }).click();
  await expect(
    page.getByText("No files changed.", { exact: true }),
  ).toBeVisible();
  await expect(page.locator(".turn-line.done")).toHaveCount(
    LOOK === "new" ? 1 : 0,
  );
  await expect(box).toHaveValue("Not sent yet");

  // When the first message can't be sent, the session is there and the words are not lost.
  await box.fill("");
  await page.route("**/api/sessions/*/messages", (route) =>
    route.fulfill({ status: 409, json: { error: "The folder is in use" } }),
  );
  await ways.start(page, "Keep these words", { agent: "claude" });
  await expect(page.getByRole("alert")).toContainText("The folder is in use");
  await expect(box).toHaveValue("Keep these words");
  await page.unroute("**/api/sessions/*/messages");
  await page.getByRole("button", { name: "Send message" }).click();
  await expect(page.locator(".message.user")).toHaveText(/Keep these words/);
  await expect(box).toHaveValue("");

  // A race in the other project: one agent waits for an answer, the other has finished.
  const entrant = (session_id: string, slot: number, player: string) => ({
    session_id,
    role: "entrant",
    slot,
    player,
    model: null,
    worktree: `/${session_id}`,
    active: true,
  });
  const race = {
    id: "far-run",
    project_id: "far",
    kind: "race",
    status: "running",
    created: 1,
    updated: 2,
    state: {
      prompt: "Limit the login",
      members: [
        entrant("far-session", 1, "codex"),
        entrant("far-two", 2, "claude"),
      ],
      rounds: [],
      verify: {},
      notes: [],
    } as Record<string, unknown>,
  };
  await page.route("**/api/projects/far/runs", (route) =>
    route.fulfill({ json: [race] }),
  );
  const connected = new Set<WebSocketRoute>(),
    diffs: string[] = [],
    kept: unknown[] = [],
    stops: string[] = [];
  await page.route("**/api/runs/far-run", (route) =>
    route.fulfill({ json: race }),
  );
  const started: string[] = [];
  await page.route("**/api/projects/*/runs", (route) => {
    if (route.request().method() !== "POST") return route.fallback();
    started.push(route.request().url());
    return route.fulfill({ status: 409, json: { error: "Not in this test" } });
  });
  let merge = () => Promise.resolve(),
    refuse = "";
  await page.route("**/api/runs/far-run/keep", async (route) => {
    await merge();
    if (refuse) return route.fulfill({ status: 409, json: { error: refuse } });
    kept.push(route.request().postDataJSON());
    race.status = "kept";
    race.state = { ...race.state, winner: "far-two" };
    return route.fulfill({ json: race });
  });
  await page.route("**/cancel", (route) => {
    stops.push(route.request().url());
    return route.fulfill({ json: {} });
  });
  await page.route("**/api/sessions/far-*/diff", (route) => {
    diffs.push(route.request().url().split("/").at(-2)!);
    return route.fulfill({
      json: {
        base_commit: "a",
        diff: "diff --git a/login.ts b/login.ts\n--- a/login.ts\n+++ b/login.ts\n@@ -1 +1 @@\n-old\n+limited\n",
        untracked: [],
        truncated: false,
      },
    });
  });
  const asking: WebSocketRoute[] = [];
  await page.routeWebSocket(/far-session\/events/, (ws) => {
    asking.push(ws);
    ws.send(JSON.stringify({ seq: 1, type: "message.user", text: "limit" }));
    ws.send(
      JSON.stringify({
        seq: 2,
        type: "permission.requested",
        request_id: "again",
        tool: "edit_file",
        input: { paths: ["login.ts"] },
        reason: "",
      }),
    );
  });
  await page.routeWebSocket(/far-two\/events/, (ws) => {
    connected.add(ws);
    ws.onClose(() => connected.delete(ws));
    const events = [
      { type: "message.user", text: "Limit the login" },
      { type: "text.delta", text: "Five tries for each address." },
      { type: "turn.completed", stop_reason: "end_turn" },
    ];
    events.forEach((event, index) =>
      ws.send(JSON.stringify({ seq: index + 1, timestamp: index, ...event })),
    );
  });
  await page
    .getByRole("navigation")
    .getByRole("button", { name: "api-server", exact: true })
    .click();
  // The conversation behind the page may have read its own changes.
  await expect.poll(() => diffs.length).toBeGreaterThan(0);
  if (LOOK === "new") {
    // Found from another project: its own project opens with it.
    await page
      .getByRole("navigation")
      .getByRole("button", { name: "Sample project", exact: true })
      .click();
    await expect(page.locator(".project-item.selected")).toHaveText(
      "Sample project",
    );
    await box.focus();
    await page.keyboard.press("Control+k");
    await page
      .getByRole("dialog")
      .getByRole("combobox")
      .fill("Limit the login");
    await page.keyboard.press("Enter");
    await expect(openRun(page)).toBeFocused();
    await expect(page.locator(".project-item.selected")).toHaveText(
      "api-server",
    );
    await page.keyboard.press("Escape");
    await expect(openRun(page)).toHaveCount(0);
    await expect(box).toBeFocused();
    await page.waitForTimeout(100); // for the changes of the conversation behind it
  }
  const before = diffs.length;
  await page.getByRole("button", { name: "Race: Limit the login" }).click();
  const run = openRun(page),
    keep = run.getByRole("button", { name: "Keep this one" });
  await expect(run).toBeVisible();
  if (LOOK === "new") {
    await expect(box).not.toBeVisible();
    await expect(runState(page, "1 of 2 finished")).toBeVisible();
    const lane = (name: string) =>
      run.getByRole("region", { name, exact: true });
    await expect(lane("Claude Code")).toContainText(
      "Five tries for each address.",
    );
    await expect(lane("Claude Code")).toContainText("Not checked by Orchestra");
    await expect(lane("Claude Code").getByText("+limited")).toBeVisible();
    // Nothing is read of an agent that isn't done, and nothing can be kept yet.
    await expect(lane("Codex")).toContainText(
      "Its changes show here when it finishes.",
    );
    expect(diffs.slice(before)).toEqual(["far-two"]);
    await expect(keep).toHaveCount(1);
    await expect(keep).toBeDisabled();
    // A new session lies over the race, and Escape comes back to it.
    await page.keyboard.press("Control+n");
    await expect(ways.place(page)).toBeVisible();
    await expect(ways.box(page)).toBeFocused();
    await expect(run).toHaveCount(0);
    // Enter on the kind chooses nothing more, and starts no agents.
    await ways.box(page).fill("Not yet");
    await page.getByRole("radio", { name: "Race" }).check();
    await page.keyboard.press("Enter");
    await expect(ways.place(page)).toBeVisible();
    expect(started).toEqual([]);
    await page.getByRole("textbox", { name: "Run task" }).fill("");
    await page.keyboard.press("Escape");
    await expect(ways.place(page)).toHaveCount(0);
    await expect(run).toBeFocused();
    await expect(box).not.toBeVisible();
    // Its request opens over the page. Escape puts it off, and the page stays.
    await lane("Codex").getByRole("button", { name: "Answer" }).click();
    const waiting = page.getByRole("region", { name: /^Request from / });
    await expect(
      waiting.getByRole("region", { name: "Action approval" }),
    ).toBeFocused();
    await page.keyboard.press("Escape");
    await expect(waiting).toHaveCount(0);
    await expect(run).toBeVisible();
    // Answered: the button that opened it goes, and the focus stays on the page.
    const answer = lane("Codex").getByRole("button", { name: "Answer" });
    await answer.click();
    await waiting.getByRole("button", { name: "Deny" }).click();
    await expect(waiting).toHaveCount(0);
    expect(granted.at(-1)).toEqual({
      url: "/api/sessions/far-session/permissions/again",
      body: { allow: false },
    });
    for (const ws of asking)
      ws.send(
        JSON.stringify({
          seq: 3,
          type: "permission.answered",
          request_id: "again",
          allow: false,
        }),
      );
    await expect(answer).toHaveCount(0);
    await expect(run).toBeFocused();
  }
  race.status = "done";
  await expect(runState(page, "Finished")).toBeVisible();
  await keep.last().click();
  if (LOOK === "new") {
    // The question lies on top: Escape closes only that.
    const question = run.getByRole("alertdialog");
    await expect(question).toBeFocused();
    await expect(question).toContainText("Keep Claude Code’s work?");
    await expect(question).toContainText("Orchestra didn’t check it.");
    await page.keyboard.press("Escape");
    await expect(question).toHaveCount(0);
    await expect(keep.last()).toBeFocused();
    await keep.last().click();
  }
  await expect(run).toContainText(
    "Commit and merge this entry into your project, and discard the others?",
  );
  expect(kept).toEqual([]);
  if (LOOK === "new") {
    // While it merges there is no way back, so the question stays and offers none.
    const question = run.getByRole("alertdialog");
    let go = () => {};
    merge = () => new Promise((done) => (go = done));
    refuse = "The merge has conflicts";
    await question.getByRole("button", { name: "Keep and merge" }).click();
    await expect(
      question.getByRole("button", { name: "Merging…" }),
    ).toBeDisabled();
    await expect(
      question.getByRole("button", { name: "Cancel" }),
    ).toBeDisabled();
    await page.keyboard.press("Escape");
    await expect(question).toBeVisible();
    await keep.first().click();
    await expect(question).toContainText("Keep Claude Code’s work?");
    // It failed: the reason is there, and the choice is open again.
    go();
    await expect(question.getByRole("alert")).toContainText(
      "The merge has conflicts",
    );
    await expect(
      question.getByRole("button", { name: "Cancel" }),
    ).toBeEnabled();
    merge = () => Promise.resolve();
    refuse = "";
  }
  await run.getByRole("button", { name: "Keep and merge" }).click();
  await expect(
    run.getByText("Kept", { exact: true }).filter({ visible: true }),
  ).toHaveCount(1);
  expect(kept).toEqual([{ session_id: "far-two" }]);
  await page.screenshot({ path: "test-results/run-kept.png" });
  // Leaving closes the connections and stops nobody.
  if (LOOK === "new") {
    expect(connected.size).toBe(1);
    await page.keyboard.press("Alt+ArrowLeft");
    await expect(run).toHaveCount(0);
  } else await closeRun(page);
  await expect(box).toBeVisible();
  await expect.poll(() => connected.size).toBe(0);
  expect(stops).toEqual([]);
  expect(browserErrors).toEqual([]);
  await page.close();
});

test("pull request: an address changed by an agent has to be confirmed", async ({
  page,
}) => {
  const browserErrors: string[] = [];
  page.on("pageerror", (error) => browserErrors.push(error.message));
  const folder = mkdtempSync(join(tmpdir(), "orchestra-e2e-"));
  const git = (...args: string[]) =>
    execFileSync("git", args, { encoding: "utf8" }).trim();
  const mine = join(folder, "mine.git"),
    other = join(folder, "other.git");
  for (const repository of [mine, other])
    git("init", "-q", "--bare", repository);
  git("-C", project, "remote", "add", "origin", mine);
  await page.goto(await freshLink());
  await expect(
    page.getByText("Sample project", { exact: true }).first(),
  ).toBeVisible();
  const review = page.getByRole("region", { name: "Review" });
  await ways.start(page, `Push to ${other}`, {
    agent: "antigravity",
    separate: true,
    ready: () => expect(review.getByText(/^orchestra\//)).toBeVisible(),
  });
  await expect(
    page.getByText(/changed during this turn: remote\.origin\.url/),
  ).toBeVisible();
  await review.getByRole("button", { name: "Commit" }).click();
  await review.getByLabel("Commit message").fill("New greeting");
  await review
    .getByRole("button", { name: "Commit", exact: true })
    .last()
    .click();
  await expect(review.getByText(/1 commit ahead/)).toBeVisible();

  const pushed = (repository: string) => git("-C", repository, "for-each-ref");
  await review.getByRole("button", { name: "Pull request" }).click();
  await review.getByLabel("Pull request title").fill("New greeting");
  await review.getByRole("button", { name: "Push and open" }).click();
  const question = review.getByRole("alert");
  await expect(question).toContainText(other);
  await page.screenshot({
    path: "test-results/push-address.png",
    fullPage: true,
  });
  // Cancelling goes back to the form, with nothing pushed.
  await question.getByRole("button", { name: "Cancel" }).click();
  await expect(review.getByLabel("Pull request title")).toHaveValue(
    "New greeting",
  );
  expect(pushed(mine) + pushed(other)).toBe("");
  await review.getByRole("button", { name: "Push and open" }).click();
  await question.getByRole("button", { name: "Push anyway" }).click();
  await expect(
    page.getByText("Opened pull request https://example.invalid/pull/1"),
  ).toBeVisible();
  await expect(
    page.getByRole("link", { name: "https://example.invalid/pull/1" }),
  ).toHaveAttribute("href", "https://example.invalid/pull/1");
  expect(pushed(mine)).toBe("");
  expect(pushed(other)).toContain("refs/heads/orchestra/");
  expect(browserErrors).toEqual([]);
  await page.close();
  git("-C", project, "remote", "remove", "origin");
  rmSync(folder, { recursive: true, force: true });
});

test("opening a long session asks for its state a few times, not once per old turn", async ({
  page,
}) => {
  const browserErrors: string[] = [];
  page.on("pageerror", (error) => browserErrors.push(error.message));
  await page.route("**/api/projects", (route) =>
    route.fulfill({
      json: [
        { id: "far", path: "/far", name: "api-server" },
        { id: "next", path: "/next", name: "web-shop" },
      ],
    }),
  );
  const session = {
    id: "long-session",
    project_id: "far",
    player: "codex",
    model: null,
    permission: "edit",
    title: "Long work",
    status: "idle",
    backend_session_id: null,
    worktree: null,
    created: 1,
    updated: 2,
  };
  const asked = { sessions: 0, diff: 0, review: 0 };
  await page.route("**/api/projects/far/sessions", (route) => {
    asked.sessions++;
    return route.fulfill({ json: [session] });
  });
  await page.route("**/api/projects/next/sessions", (route) =>
    route.fulfill({
      json: [
        { ...session, id: "next-session", project_id: "next", title: "Cart" },
      ],
    }),
  );
  await page.route("**/api/sessions/next-session/*", (route) =>
    route.fulfill({ status: 404, json: { error: "none" } }),
  );
  await page.routeWebSocket(/next-session\/events/, (ws) =>
    ws.send(
      JSON.stringify({ seq: 1, type: "message.user", text: "Fix the cart" }),
    ),
  );
  await page.route("**/api/projects/*/runs", (route) =>
    route.fulfill({ json: [] }),
  );
  await page.route("**/api/sessions/long-session/diff", (route) => {
    asked.diff++;
    return route.fulfill({
      json: { available: true, diff: "", untracked: [], truncated: false },
    });
  });
  await page.route("**/api/sessions/long-session/review", (route) => {
    asked.review++;
    return route.fulfill({ status: 404, json: { error: "none" } });
  });
  const turns = 200;
  const old: string[] = [];
  const event = (type: string, more: object = {}) =>
    old.push(
      JSON.stringify({ seq: old.length + 1, timestamp: 1, type, ...more }),
    );
  for (let i = 1; i <= turns; i++) {
    event("message.user", { text: `Question ${i}` });
    event("file.changed", { path: `file${i}.ts`, kind: "update" });
    event("text.delta", { text: `Answer ${i}` });
    event("turn.completed", { stop_reason: "end_turn" });
  }
  const sockets: WebSocketRoute[] = [];
  const addresses: string[] = [];
  await page.routeWebSocket(/long-session\/events/, (ws) => {
    sockets.push(ws);
    addresses.push(ws.url());
    const after = Number(new URL(ws.url()).searchParams.get("after"));
    for (const line of old.slice(after)) ws.send(line);
  });
  await page.goto(await freshLink());
  await page.getByRole("button", { name: "Long work" }).first().click();
  await expect(page.getByText(`Answer ${turns}`)).toBeVisible();
  await page.waitForTimeout(1500); // longer than a change may wait
  for (const [what, times] of Object.entries(asked))
    expect(times, `${what}: ${JSON.stringify(asked)}`).toBeLessThanOrEqual(6);

  // A turn that ends now still asks, also after the connection was lost.
  const before = { ...asked };
  event("turn.completed", { stop_reason: "end_turn" });
  sockets.at(-1)!.send(old.at(-1)!);
  await expect.poll(() => asked.diff).toBe(before.diff + 1);
  await expect.poll(() => asked.review).toBe(before.review + 1);
  event("turn.completed", { stop_reason: "end_turn" });
  await sockets.at(-1)!.close();
  await expect.poll(() => asked.diff).toBe(before.diff + 2);
  expect(addresses.at(-1)).toContain(`after=${old.length - 1}`);

  // A turn ends just before the user opens another project, and the page is due to ask in the
  // middle of the change. The other project's session opens all the same.
  event("turn.completed", { stop_reason: "end_turn" });
  sockets.at(-1)!.send(old.at(-1)!);
  await page
    .getByRole("navigation")
    .getByRole("button", { name: "web-shop", exact: true })
    .evaluate((button: HTMLElement) => {
      button.click();
      const until = performance.now() + 300;
      while (performance.now() < until);
    });
  await expect(page.getByText("Fix the cart")).toBeVisible();
  expect(browserErrors).toEqual([]);
  await page.close();
});

test("answers: code, tables, copy, edit and send again, and nothing is read twice", async ({
  page,
}) => {
  const browserErrors: string[] = [];
  page.on("pageerror", (error) => browserErrors.push(error.message));
  const outside: string[] = [];
  page.on("request", (request) => {
    if (request.url().includes("evil.invalid")) outside.push(request.url());
  });
  await page.context().grantPermissions(["clipboard-read", "clipboard-write"]);
  // Who reads an answer asks it for its line ends first. Nothing else of the page tells that it
  // was read again, because the same elements come out.
  await page.addInitScript(() => {
    const real = String.prototype.replaceAll;
    Object.assign(window, { reads: 0 });
    String.prototype.replaceAll = function (...args: [never, never]) {
      if (this.includes("The first answer"))
        (window as unknown as { reads: number }).reads++;
      return real.apply(this, args);
    };
  });
  const reads = () =>
    page.evaluate(() => (window as unknown as { reads: number }).reads);
  await page.route("**/api/projects", (route) =>
    route.fulfill({ json: [{ id: "far", path: "/far", name: "api-server" }] }),
  );
  const session = (id: string, title: string, player: string) => ({
    id,
    project_id: "far",
    player,
    model: null,
    effort: null,
    permission: "edit",
    title,
    status: "idle",
    backend_session_id: null,
    worktree: null,
    created: 1,
    updated: 2,
  });
  const sessions = [session("answers", "Answers", "codex")];
  await page.route("**/api/projects/far/sessions", (route) => {
    if (route.request().method() === "GET")
      return route.fulfill({ json: sessions });
    sessions.push(session("elsewhere", "Elsewhere", "claude"));
    return route.fulfill({ json: sessions.at(-1) });
  });
  await page.route("**/api/sessions/elsewhere/*", (route) =>
    route.fulfill({ status: 404, json: { error: "none" } }),
  );
  const elsewhere: string[] = [];
  await page.route("**/api/sessions/elsewhere/messages", (route) => {
    elsewhere.push(route.request().postDataJSON().prompt);
    return route.fulfill({ json: {} });
  });
  await page.routeWebSocket(/elsewhere\/events/, () => {});
  await page.route("**/api/projects/*/runs", (route) =>
    route.fulfill({ json: [] }),
  );
  await page.route("**/api/sessions/answers/*", (route) =>
    route.fulfill({ status: 404, json: { error: "none" } }),
  );
  const sent: string[] = [];
  await page.route("**/api/sessions/answers/messages", (route) => {
    sent.push(route.request().postDataJSON().prompt);
    return route.fulfill({ json: {} });
  });
  const fence = "```";
  const code = 'const a = "b"; // \u202ehidden';
  const answer = [
    "The first answer. <b>bold</b> ![shot](https://evil.invalid/x.png)",
    `${fence}ts\n${code}\n${fence}`,
    "| Name | Size |\n|---|--:|\n| one | 12 |",
    "- [x] built\n- [ ] saved",
  ].join("\n\n");
  let socket: WebSocketRoute | undefined,
    seq = 0;
  const event = (type: string, more: object = {}) =>
    socket!.send(
      JSON.stringify({ seq: ++seq, timestamp: 1700000000, type, ...more }),
    );
  await page.routeWebSocket(/answers\/events/, (ws) => {
    socket = ws;
    event("message.user", { text: "How?" });
    event("tool.started", { id: "t", name: "Bash", input: { command: "ls" } });
    event("tool.output", { id: "t", chunk: "a long output" });
    event("tool.finished", { id: "t", ok: true });
    event("text.delta", { text: answer });
    event("turn.completed", { stop_reason: "end_turn" });
  });
  await page.goto(await freshLink());
  const shown = page.locator(".message.assistant");
  await expect(shown).toContainText("The first answer. <b>bold</b> shot");
  await expect(shown.locator("img, b, input")).toHaveCount(0);
  expect(outside).toEqual([]);
  await expect(shown.getByRole("cell", { name: "12" })).toBeVisible();
  await expect(
    shown.getByRole("img", { name: "Done:", exact: true }),
  ).toBeVisible();
  await expect(shown.getByRole("img", { name: "Not done:" })).toBeVisible();
  const safe = 'const a = "b"; // \\u{202e}hidden';
  await expect(shown.locator("pre code")).toHaveText(safe);

  // A tool's output is in the page only when somebody looks at it.
  const card = page.locator(".tool-card");
  await expect(card).toHaveCount(1);
  await expect(page.getByText("a long output")).toHaveCount(0);
  await card.locator("summary").click();
  await expect(page.getByText("a long output")).toBeVisible();

  const box = ways.box(page);
  // The Changes panel can have one of its own.
  const again = page
    .locator(".transcript")
    .getByRole("button", { name: "Try again" });
  const before = await reads();
  expect(before).toBeGreaterThan(0);
  await box.pressSequentially("half a thought");
  await expect(box).toHaveValue("half a thought");
  expect(await reads(), "read again while the user writes").toBe(before);

  if (LOOK === "new") {
    await expect(shown.locator(".code-word")).toHaveText("const");
    const clipboard = async () =>
      // Windows gives line ends of its own.
      (await page.evaluate(() => navigator.clipboard.readText())).replace(
        /\r\n/g,
        "\n",
      );
    await page.getByRole("button", { name: "Copy code" }).click();
    await expect(page.getByRole("status").getByText("Copied")).toBeAttached();
    expect(await clipboard()).toBe(safe);
    await page.getByRole("button", { name: "Copy answer" }).click();
    await expect.poll(clipboard).toBe(answer.replace("\u202e", "\\u{202e}"));

    // The last message comes back to be changed, and the draft after it.
    const edit = page.getByRole("button", { name: "Edit and send again" });
    await edit.click();
    await expect(box).toHaveValue("How?");
    await expect(box).toBeFocused();
    await expect(page.getByText("Your draft comes back")).toBeVisible();
    await page.getByRole("button", { name: "Don’t change it" }).click();
    await expect(box).toHaveValue("half a thought");
    await edit.click();
    await box.fill("How exactly?");
    await edit.click(); // it is there already: what was changed stays
    await expect(box).toBeFocused();
    await expect(box).toHaveValue("How exactly?");
    await box.press("Enter");
    await expect(box).toHaveValue("half a thought");
    await expect.poll(() => sent).toEqual(["How exactly?"]);
  }

  // The next answer comes in pieces; the one before it is left alone.
  const started = await reads();
  event("message.user", { text: "And then?" });
  for (let i = 0; i < 10; i++) {
    event("text.delta", { text: `word${i} ` });
    await page.waitForTimeout(60); // longer than the page collects events
  }
  await expect(shown.last()).toContainText("word9");
  expect(await reads(), "read again while the agent writes").toBe(started);
  await expect(page.getByText("a long output")).toBeVisible();
  if (LOOK === "new") {
    await expect(again).toHaveCount(0);
    event("error", { message: "Limit reached" });
    event("turn.completed", { stop_reason: "error" });
    await again.click();
    await expect.poll(() => sent).toEqual(["How exactly?", "And then?"]);
    await expect(box).toHaveValue("half a thought");

    // Sent to another agent, in a session of its own: the draft stays with this one.
    event("message.user", { text: "And then?" });
    event("turn.completed", { stop_reason: "end_turn" });
    await page.getByRole("button", { name: "Edit and send again" }).click();
    await expect(box).toHaveValue("And then?");
    await ways.pick(page, "Agent", "Claude Code");
    await box.press("Enter");
    await expect.poll(() => elsewhere).toEqual(["And then?"]);
    await expect(box).toHaveValue("");
    await page.getByRole("button", { name: /^Answers/ }).click();
    await expect(box).toHaveValue("half a thought");
  }
  expect(browserErrors).toEqual([]);
  await page.close();
});

test("sessions: rename, archive, delete, and remove the project", async ({
  page,
}) => {
  test.skip(LOOK === "old", "the old look has no menus for it");
  const browserErrors: string[] = [];
  page.on("pageerror", (error) => browserErrors.push(error.message));
  await page.goto(await freshLink());
  const list = page.locator(".session-list"),
    row = (title: string) =>
      list.getByRole("button", { name: title, exact: true }),
    said = page.locator(".transcript").getByText("The change is correct."),
    fold = list.getByRole("button", { name: /^Archived/ });
  const menu = async (title: string, entry: RegExp) => {
    await page.getByRole("button", { name: `More: ${title}` }).click();
    await page.getByRole("menuitem", { name: entry }).click();
  };
  for (const title of ["Tidy one", "Tidy two"]) {
    await ways.start(page, title, { agent: "claude" });
    await expect(said).toBeVisible();
  }

  // Escape in the field keeps the old name and does nothing else.
  const field = page.getByRole("textbox", { name: "Session title" });
  await menu("Tidy two", /^Rename/);
  await expect(field).toBeFocused();
  await field.fill("Nothing");
  await field.press("Escape");
  await expect(row("Tidy two")).toBeFocused();
  await menu("Tidy two", /^Rename/);
  await field.fill("Tidy <three>");
  await field.press("Enter");
  await expect(row("Tidy <three>")).toBeVisible();
  await expect(row("Tidy two")).toHaveCount(0);

  // The open session leaves the list: the one below it opens.
  await menu("Tidy <three>", /^Archive/);
  await expect(row("Tidy <three>")).toHaveCount(0);
  await expect(row("Tidy one")).toHaveAttribute("aria-current", "true");
  await page.goto(await freshLink());
  await expect(fold).toHaveText("Archived 1");
  await fold.click();
  await row("Tidy <three>").click();
  await expect(said).toBeVisible();
  // A new message takes it out of the archive.
  await ways.box(page).fill("And now?");
  await ways.box(page).press("Enter");
  await expect(said).toHaveCount(2);
  await expect(fold).toHaveCount(0);

  // The server answers late, and the user is somewhere else by then: they stay there, with what
  // they wrote.
  let answer = () => {};
  const late = new Promise<void>((done) => (answer = done));
  await page.route("**/api/sessions/*", async (route) => {
    await late;
    await route.continue();
  });
  await menu("Tidy <three>", /^Archive/);
  await row("Tidy one").click();
  await ways.box(page).fill("half a thought");
  answer();
  // Archived is still unfolded from before.
  await expect(
    page.locator(".archived").getByTitle(/^Tidy <three>/),
  ).toBeVisible();
  await expect(row("Tidy one")).toHaveAttribute("aria-current", "true");
  await expect(ways.box(page)).toHaveValue("half a thought");
  await page.unroute("**/api/sessions/*");
  await menu("Tidy <three>", /^Back to the list/);
  await expect(fold).toHaveCount(0);
  await ways.box(page).fill("");
  await row("Tidy <three>").click();

  // Deleting asks first, and it is gone after a reload, too.
  const question = page.getByRole("dialog", { name: "Delete this session?" });
  await menu("Tidy <three>", /^Delete/);
  await expect(question).toContainText("Tidy <three>");
  await question.getByRole("button", { name: "Cancel" }).click();
  await expect(row("Tidy <three>")).toBeVisible();
  await menu("Tidy <three>", /^Delete/);
  await question.getByRole("button", { name: "Delete" }).click();
  await expect(question).toHaveCount(0);
  await expect(row("Tidy <three>")).toHaveCount(0);
  await expect(row("Tidy one")).toHaveAttribute("aria-current", "true");
  await page.goto(await freshLink());
  await expect(row("Tidy one")).toBeVisible();
  await expect(row("Tidy <three>")).toHaveCount(0);

  // The project leaves the list, and its folder brings it back as it was.
  await menu("Sample project", /^Remove/);
  await expect(
    page.getByRole("button", { name: "Sample project", exact: true }),
  ).toHaveCount(0);
  await page
    .getByRole("button", { name: /Open folder/ })
    .first()
    .click();
  await expect(row("Tidy one")).toBeVisible();
  expect(browserErrors).toEqual([]);
  await page.close();
});
