// Written for the port. Paseo tests parts of this without a daemon: pictures from the tools of Claude and Codex, and the
// rows for Codex's sleeping and for what it types into a running command. All rows here are those of Paseo 0.22.4.
import { readFileSync, statSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, beforeEach, expect, test } from "vitest";
import { createDaemonTestContext, type DaemonTestContext } from "../../support/daemon-test-context.ts";
import { createMessageCollector } from "../../support/message-collector.ts";

type Notice = [method: string, params: Record<string, unknown>];

/** One pixel. */
const PNG = `iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==`;
const PNG_NAME = "6b7fa434f92a8b80aab02d9bf1a12e49ffcae424e4013a1c4f68b67e3d2bbcd0.png";
/** The name for the data "aGk=". */
const JPG_NAME = "8f434346648f6b96df89dda901c5176b10a6d83961dd3c1ac88b59b2dc327aa4.jpg";
const LIMIT = 90_000;

let ctx: DaemonTestContext;

beforeEach(async () => {
  ctx = await createDaemonTestContext({ claude: true });
});
afterEach(() => ctx.cleanup(), 60_000);

/** An agent that got one message and answered. */
async function agentAfter(provider: string, modeId: string, message: string) {
  const agent = await ctx.client.createAgent({ provider, cwd: ctx.daemon.workDir, modeId });
  await ctx.client.observeTimeline([agent.id]).ready;
  await ctx.client.sendMessage(agent.id, message);
  const finished = await ctx.client.waitForFinish(agent.id, 30_000);
  expect(finished.status).toBe("idle");
  return { id: agent.id, session: finished.final?.persistence?.sessionId };
}

const codexAfter = (...notices: Notice[]) => agentAfter("codex", "full-access", `NOTIFY ${JSON.stringify(notices)}`);
const completed = (item: Record<string, unknown>): Notice => ["item/completed", { item }];

/** The rows of an agent, without what was said. The folder of the pictures has another name in each daemon. */
async function rows(id: string) {
  const { entries } = await ctx.client.fetchAgentTimeline(id, { direction: "tail", limit: 0 });
  return entries.flatMap(({ item }) => {
    if (item.type === "tool_call") return [item];
    if (item.type !== "assistant_message" || !item.messageId?.startsWith("tool-image:")) return [];
    return [{ ...item, text: item.text.replace(/file:\/\/\S+\/(paseo|corso)-attachments\//, "KEPT/") }];
  });
}

/** The same conversation, as the provider saved it. */
async function rowsAfterImport(provider: string, { id, session }: { id: string; session?: string }) {
  await ctx.client.deleteAgent(id);
  if (!session) throw new Error("The agent has no session");
  const agent = await ctx.client.importAgent({ provider, sessionId: session, cwd: ctx.daemon.workDir });
  return rows(agent.id);
}

const picture = (call: string, link: string, index = 0) => ({
  type: "assistant_message",
  text: `\n\n![Image](${link})\n\n`,
  messageId: `tool-image:${call}:${index}`,
});

test("Codex shows the pictures of tools, those that it made and those that it looked at", async () => {
  const image = (data: string, mimeType?: string) => ({ type: "image", data, mimeType });
  const content = [{ type: "text", text: "Two" }, image(PNG, "image/png"), image("aGk=", "image/jpeg"), image("aGk=")];
  const shot = { type: "mcpToolCall", id: "shot", server: "browser", tool: "shot", arguments: {}, error: null };
  const generated = (id: string, more: Record<string, unknown>) =>
    completed({ type: "imageGeneration", id, status: "completed", ...more });
  const agent = await codexAfter(
    completed({ ...shot, status: "completed", result: { content } }),
    completed({ type: "imageView", id: "view", path: "/tmp/a b/(ü).png" }),
    completed({ type: "imageView", id: "near", path: "shots/a b.png" }),
    ["item/started", { item: { type: "imageGeneration", id: "data", status: "inProgress", result: "" } }],
    generated("data", { result: PNG }),
    generated("saved", { result: PNG, savedPath: "/tmp/saved.png" }),
    generated("web", { result: "https://example.test/a(1).png" }),
    generated("nothing", { result: "" }),
    generated("failed", { status: "failed", revisedPrompt: "A dog", result: "" }),
    generated("refused", { status: "failed", failure: { message: "No" }, result: "" }),
  );

  const failure = (callId: string, prompt: string | null, message: string) => ({
    type: "tool_call",
    callId,
    name: "image_generation",
    status: "failed",
    error: { message },
    detail: { type: "unknown", input: { prompt }, output: null },
  });
  const mark = { type: "text", text: "[image]" };
  const expected = [
    {
      type: "tool_call",
      callId: "shot",
      name: "browser.shot",
      mcp: { server: "browser", tool: "shot" },
      status: "completed",
      error: null,
      // One without a type is no picture for Paseo.
      detail: { type: "unknown", input: {}, output: { content: [content[0], mark, mark, { type: "image", data: "aGk=" }] } },
    },
    picture("shot", `KEPT/${PNG_NAME}`),
    picture("shot", `KEPT/${JPG_NAME}`, 1),
    picture("view", "file:///tmp/a%20b/(%C3%BC\\).png"),
    picture("near", "shots/a b.png"),
    picture("data", `KEPT/${PNG_NAME}`),
    picture("saved", "file:///tmp/saved.png"),
    picture("web", "https://example.test/a(1\\).png"),
    failure("failed", "A dog", "Image generation failed"),
    failure("refused", null, "No"),
  ];
  expect(await rows(agent.id)).toEqual(expected);
  expect(await rowsAfterImport("codex", agent)).toEqual(expected);
}, LIMIT);

test("Claude shows a picture that a tool gave back", async () => {
  const file = path.join(ctx.daemon.workDir, "dot.png");
  writeFileSync(file, Buffer.from(PNG, "base64"));
  const agent = await agentAfter("claude", "bypassPermissions", `TOOL Read ${JSON.stringify({ file_path: file })}`);

  const { entries } = await ctx.client.fetchAgentTimeline(agent.id, { direction: "tail", limit: 0 });
  const [, link] = /\((file:\/\/\S+-attachments\/\S+)\)/.exec(JSON.stringify(entries)) ?? [];
  const kept = fileURLToPath(link ?? "");
  expect(readFileSync(kept).toString("base64")).toBe(PNG);
  expect(statSync(kept).mode & 0o777).toBe(0o600);

  const [call, ...pictures] = await rows(agent.id);
  expect(call).toMatchObject({ name: "Read", status: "completed", detail: { type: "read", content: "[image]" } });
  const callId = call?.type === "tool_call" ? call.callId : "";
  expect(pictures).toEqual([picture(callId, `KEPT/${PNG_NAME}`)]);
  expect(await rowsAfterImport("claude", agent)).toEqual([call, ...pictures]);
}, LIMIT);

test("Codex shows how long it sleeps", async () => {
  const collector = createMessageCollector(ctx.client);
  const item = { type: "sleep", id: "long", durationMs: 90_500 };
  const agent = await codexAfter(["item/started", { item }], completed(item), completed({ type: "sleep", id: "short" }));
  const sleep = (callId: string, status: string, detail: Record<string, unknown>) => ({
    type: "tool_call",
    callId,
    name: "sleep",
    status,
    error: null,
    detail: { type: "plain_text", ...detail },
  });
  const heard = collector.messages.flatMap((message) => {
    if (message.type !== "agent_stream" || message.payload.event.type !== "timeline") return [];
    const { item } = message.payload.event;
    return item.type === "tool_call" ? [item] : [];
  });
  collector.unsubscribe();
  const over = [
    sleep("long", "completed", { label: "1m 30s", text: "Slept for 1m 30s" }),
    sleep("short", "completed", { text: "Slept" }),
  ];
  expect(heard).toEqual([sleep("long", "running", { label: "1m 30s", text: "Sleeping for 1m 30s" }), ...over]);
  expect(await rows(agent.id)).toEqual(over);
  // Codex saves no end of a sleep. The last item of a turn that has none either counts as running.
  const saved = [over[0], sleep("short", "running", { text: "Sleeping" })];
  expect(await rowsAfterImport("codex", agent)).toEqual(saved);
}, LIMIT);

test("Codex shows what it types into a running command", async () => {
  const command = { type: "commandExecution", id: "cat", command: "cat", cwd: "/tmp", processId: "77" };
  const typed = (more: Record<string, unknown>): Notice => ["item/commandExecution/terminalInteraction", more];
  const { id } = await codexAfter(
    typed({ processId: "77", stdin: "early\n" }),
    ["item/started", { item: { ...command, status: "inProgress" } }],
    typed({ itemId: "cat", processId: 77, stdin: "late\n" }),
    typed({ itemId: "cat", processId: "77", stdin: "late\n" }),
    typed({ itemId: "other" }),
    completed({ ...command, status: "completed", exitCode: 0, aggregatedOutput: "" }),
  );
  const row = (callId: string, detail: Record<string, unknown>, processId?: string) => ({
    type: "tool_call",
    callId,
    name: "terminal",
    status: "completed",
    error: null,
    detail: { type: "plain_text", icon: "square_terminal", ...detail },
    ...(processId && { metadata: { processId } }),
  });
  expect(await rows(id)).toEqual([
    row("terminal-session-77-1", { label: "cat", text: "early\n" }, "77"),
    expect.objectContaining({ callId: "cat", name: "shell" }),
    row("terminal-session-77-2", { label: "cat", text: "late\n" }, "77"),
    row("other-3", {}),
  ]);
}, LIMIT);
