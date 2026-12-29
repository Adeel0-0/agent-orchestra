import { describe, expect, it } from "vitest";
import {
  activity,
  latestVerify,
  mergeEvents,
  splitDiff,
  timeline,
} from "./timeline";
describe("durable transcript presentation", () => {
  it("deduplicates replay offsets and preserves event order", () => {
    const merged = mergeEvents(
      [{ seq: 1, type: "message.user", text: "hi" }],
      [
        { seq: 1, type: "message.user", text: "hi" },
        { seq: 2, type: "text.delta", text: "hello" },
      ],
    );
    expect(merged.map((e) => e.seq)).toEqual([1, 2]);
  });
  it("assembles streamed tool output and resolves approvals", () => {
    const events = [
      { seq: 1, type: "message.user", text: "edit" },
      { seq: 2, type: "text.delta", text: "I will " },
      { seq: 3, type: "text.delta", text: "inspect." },
      {
        seq: 4,
        type: "tool.started",
        id: "t",
        name: "edit_file",
        input: { path: "a.py" },
      },
      {
        seq: 5,
        type: "permission.requested",
        request_id: "r",
        tool: "edit_file",
        input: { path: "a.py" },
      },
      { seq: 6, type: "permission.answered", request_id: "r", allow: true },
      { seq: 7, type: "tool.output", id: "t", chunk: "first" },
      { seq: 8, type: "tool.output", id: "t", chunk: "second" },
      { seq: 9, type: "tool.finished", id: "t", ok: true },
    ];
    const rows = timeline(events);
    expect(
      rows.find((r) => r.kind === "message" && r.role === "assistant")?.text,
    ).toBe("I will inspect.");
    expect(rows.find((r) => r.kind === "tool")?.output).toBe("firstsecond");
    expect(rows.find((r) => r.kind === "permission")?.answered).toBe(true);
  });
  it("does not leave a cancelled tool looking active", () => {
    const rows = timeline([
      { seq: 1, type: "tool.started", id: "t", name: "run_command", input: {} },
      { seq: 2, type: "turn.completed", stop_reason: "cancelled" },
    ]);
    expect(rows[0].status).toBe("cancelled");
  });
  it("keeps a file that changes its type as one file", () => {
    // Git writes it twice: the old kind deleted, the new one added.
    const files = splitDiff(
      "diff --git a/n b/n\ndeleted file mode 100644\n--- a/n\n+++ /dev/null\n@@ -1 +0,0 @@\n-old\n" +
        "diff --git a/n b/n\nnew file mode 120000\n--- /dev/null\n+++ b/n\n@@ -0,0 +1 @@\n+target\n" +
        "diff --git a/o b/o\n--- a/o\n+++ b/o\n@@ -1 +1 @@\n-x\n+y\n",
    );
    expect(files.map((f) => [f.path, f.added, f.removed])).toEqual([
      ["n", 1, 1],
      ["o", 1, 1],
    ]);
  });
  it("separates file diffs without treating +++ headers as added source", () => {
    const files = splitDiff(
      "diff --git a/a.py b/a.py\n--- a/a.py\n+++ b/a.py\n@@ -1 +1 @@\n-old\n+new\n",
    );
    expect(files[0].path).toBe("a.py");
    expect(files[0].added).toBe(1);
    expect(files[0].removed).toBe(1);
  });
});

describe("a session that was changed", () => {
  const say = (event: object) =>
    timeline([{ seq: 1, type: "session.changed", ...event }]).map(
      (row) => row.text,
    );
  it("says from where on what holds", () => {
    expect(
      say({ model: "sonnet", effort: "xhigh", permission: "read-only" }),
    ).toEqual([
      "From here on: model sonnet, thinking extra high, access Read only.",
    ]);
    expect(say({ model: null, effort: null })).toEqual([
      "From here on: the agent’s default model, default thinking.",
    ]);
  });
  it("says nothing about a new title, and shows hidden characters", () => {
    expect(say({ title: "New name" })).toEqual([]);
    expect(say({ model: "a\u202eb" })).toEqual([
      "From here on: model a\\u{202e}b.",
    ]);
  });
});

describe("session activity", () => {
  const events = (...types: string[]) =>
    types.map((type, i) => ({ seq: i + 1, type, stop_reason: "end_turn" }));
  it("is running again once a permission is answered", () => {
    const asked = ["message.user", "permission.requested"];
    expect(activity(events(...asked), "idle")).toBe("waiting_permission");
    expect(activity(events(...asked, "permission.answered"), "idle")).toBe(
      "running",
    );
  });
  it("waits until the last of several requests is answered", () => {
    const turn = [
      { type: "message.user" },
      { type: "permission.requested", request_id: "one" },
      { type: "permission.requested", request_id: "two" },
      { type: "permission.answered", request_id: "two" },
      { type: "permission.answered", request_id: "one" },
      { type: "permission.requested", request_id: "three" },
      { type: "message.user" },
      { type: "permission.requested", request_id: "four" },
      { type: "permission.answered", request_id: "four" },
    ].map((event, i) => ({ seq: i + 1, ...event }));
    const after = (count: number) => activity(turn.slice(0, count), "idle");
    expect(after(4)).toBe("waiting_permission");
    expect(after(5)).toBe("running");
    // What the last turn left open doesn't count in this one.
    expect(after(9)).toBe("running");
  });
  it("stays idle when a quick turn ends before its answer is recorded", () => {
    const turn = ["message.user", "permission.requested", "turn.completed"];
    expect(activity(events(...turn, "permission.answered"), "running")).toBe(
      "idle",
    );
  });
});

describe("review and verify events", () => {
  const ev = (seq: number, type: string, extra: object = {}) => ({
    seq,
    type,
    ...extra,
  });
  it("shows review actions and verify results in the transcript", () => {
    const rows = timeline([
      ev(1, "review.committed", { message: "Committed abc: x" }),
      ev(2, "verify.started", { message: "Verifying: npm test" }),
      ev(3, "verify.result", { ok: false, message: "Verification failed" }),
    ]);
    expect(rows.map((r) => [r.kind, r.text])).toEqual([
      ["notice", "Committed abc: x"],
      ["notice", "Verifying: npm test"],
      ["error", "Verification failed"],
    ]);
  });
  it("reports the newest verification", () => {
    expect(latestVerify([ev(1, "text.delta")])).toBeNull();
    expect(latestVerify([ev(1, "verify.started")])?.running).toBe(true);
    const done = latestVerify([
      ev(1, "verify.started"),
      ev(2, "verify.result", { ok: true, message: "passed", output: "ok" }),
    ]);
    expect(done).toEqual({
      running: false,
      ok: true,
      message: "passed",
      output: "ok",
    });
  });
});

describe("true states", () => {
  const start = [
    { seq: 1, type: "message.user", text: "edit" },
    {
      seq: 2,
      type: "tool.started",
      id: "t",
      name: "edit_file",
      input: { path: "a.py" },
    },
    {
      seq: 3,
      type: "permission.requested",
      request_id: "r",
      tool: "edit_file",
      input: { path: "a.py" },
    },
  ];
  it("tells a refusal of the user from a failure of the tool", () => {
    const denied = timeline([
      ...start,
      { seq: 4, type: "permission.answered", request_id: "r", allow: false },
      { seq: 5, type: "tool.finished", id: "t", ok: false },
    ]);
    expect(denied.find((r) => r.kind === "tool")?.status).toBe("denied");
    const failed = timeline([
      ...start,
      { seq: 4, type: "permission.answered", request_id: "r", allow: true },
      { seq: 5, type: "tool.finished", id: "t", ok: false },
    ]);
    expect(failed.find((r) => r.kind === "tool")?.status).toBe("failed");
  });
  it("knows a refusal that is recorded after a quick tool has ended", () => {
    const rows = timeline([
      ...start,
      { seq: 4, type: "tool.finished", id: "t", ok: false },
      { seq: 5, type: "permission.answered", request_id: "r", allow: false },
    ]);
    expect(rows.find((r) => r.kind === "tool")?.status).toBe("denied");
  });
  it("doesn't blame the user for an earlier failure on the same file", () => {
    const again = start.map((e) => ({
      ...e,
      seq: e.seq + 10,
      ...(e.type === "tool.started" ? { id: "t2" } : {}),
      ...(e.type === "permission.requested" ? { request_id: "r2" } : {}),
    }));
    const rows = timeline([
      ...start,
      { seq: 4, type: "permission.answered", request_id: "r", allow: true },
      { seq: 5, type: "tool.finished", id: "t", ok: false },
      ...again,
      { seq: 14, type: "tool.finished", id: "t2", ok: false },
      { seq: 15, type: "permission.answered", request_id: "r2", allow: false },
    ]);
    expect(rows.filter((r) => r.kind === "tool").map((r) => r.status)).toEqual([
      "failed",
      "denied",
    ]);
  });
  it("keeps an unanswered request apart from a refused one", () => {
    const rows = timeline([
      ...start,
      { seq: 4, type: "turn.completed", stop_reason: "cancelled" },
    ]);
    const row = rows.find((r) => r.kind === "permission");
    expect(row?.answered).toBe(true);
    expect(row?.allow).toBeUndefined();
  });
  it("marks good news, warnings and plain notes differently", () => {
    const tones = timeline([
      { seq: 1, type: "review.committed", message: "Committed 1a: x" },
      { seq: 2, type: "notice", message: "Note" },
      { seq: 3, type: "notice", message: "Changed", git_settings: ["x"] },
      {
        seq: 4,
        type: "review.pr",
        message: "Opened pull request https://example.invalid/pull/1",
        url: "https://example.invalid/pull/1",
      },
      { seq: 5, type: "review.pr", message: "Opened", url: "javascript:x" },
    ]);
    expect(tones.map((r) => r.tone)).toEqual([
      "good",
      "info",
      "warning",
      "good",
      "good",
    ]);
    expect(tones[3].url).toBe("https://example.invalid/pull/1");
    expect(tones[4].url).toBeUndefined();
  });
  it("calls a turn failed when it reported an error and then ended", () => {
    expect(
      activity(
        [
          { seq: 1, type: "message.user" },
          { seq: 2, type: "error", message: "limit" },
          { seq: 3, type: "turn.completed", stop_reason: "end_turn" },
        ],
        "idle",
      ),
    ).toBe("error");
    expect(
      activity(
        [
          { seq: 1, type: "message.user" },
          { seq: 2, type: "error", message: "limit" },
          { seq: 3, type: "turn.completed", stop_reason: "end_turn" },
          { seq: 4, type: "message.user" },
          { seq: 5, type: "turn.completed", stop_reason: "end_turn" },
        ],
        "idle",
      ),
    ).toBe("idle");
  });
});
