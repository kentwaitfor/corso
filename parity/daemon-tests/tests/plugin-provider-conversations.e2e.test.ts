// From Paseo 0.22.4, packages/server/src/server/agent/plugin-provider.test.ts: what an agent does whose AI provider is a
// plugin.
// Changed: there the provider is an object in the test. Here it is a plugin, and the test is a client of the daemon.
import { expect, test } from "vitest";
import { emit, harness, CAPABILITIES, PluginProvider, type Handle } from "../support/plugin-provider.ts";

const start = (options?: Parameters<typeof harness>[0], more?: Parameters<typeof PluginProvider.start>[2]) =>
  PluginProvider.start("plugin-direct", harness(options), more);

test("a plugin's provider is used like any other", async () => {
  const plugin = await start();

  const agent = await plugin.create();
  expect(await plugin.say(agent.id, "hello")).toBe("idle");

  expect(await plugin.items(agent.id)).toMatchObject([
    { type: "user_message", text: "hello" },
    { type: "assistant_message", text: "Hello", messageId: "answer-1" },
  ]);
  expect(await plugin.agent(agent.id)).toMatchObject({
    provider: "plugin-direct",
    runtimeInfo: { model: "plugin-model", modeId: "build" },
    currentModeId: "build",
    persistence: { provider: "plugin-direct", metadata: { pluginProviderPersistence: { version: 1, data: { token: "root" } } } },
  });
  await plugin.client.setAgentModel(agent.id, "plugin-model");
  expect(plugin.inputs("session.configure")).toMatchObject([{ changes: { model: "plugin-model" } }]);
  await plugin.client.archiveAgent(agent.id);
  expect(plugin.inputs("session.close")).toHaveLength(1);
});

test("a permission is asked for, with the MCP tool it is about, and answered", async () => {
  const plugin = await start({
    handle: (input, emit, memory) => {
      const { sessionId } = input;
      if (input.type === "session.permission") {
        emit({ type: "session.permission_resolved", sessionId, permissionId: input.permissionId });
        emit({ type: "session.turn", sessionId, turnId: memory.turn, state: "completed" });
        return true;
      }
      if (input.type !== "session.prompt") return false;
      memory.turn = "asking";
      const mcp = { server: "test_mcp", tool: "echo_ping" };
      const name = "mcp_test_mcp_echo_ping";
      const { clientMessageId } = input.prompt;
      emit({ type: "session.prompt_result", sessionId, clientMessageId, result: { type: "turn", turnId: "asking" } });
      emit({ type: "session.turn", sessionId, turnId: "asking", state: "started" });
      const detail = { type: "unknown", input: {}, output: null };
      const item = { id: "call-1", type: "tool_call", callId: "call-1", name, mcp, detail, status: "running", error: null };
      emit({ type: "timeline.item", sessionId, item });
      emit({ type: "session.permission", sessionId, request: { id: "permission-mcp", name, kind: "tool", mcp } });
      return true;
    },
  });
  const agent = await plugin.create();
  const mcp = { server: "test_mcp", tool: "echo_ping" };

  await plugin.client.sendMessage(agent.id, "ask");
  await expect.poll(async () => (await plugin.agent(agent.id)).pendingPermissions).toHaveLength(1);

  const [request] = (await plugin.agent(agent.id)).pendingPermissions;
  expect(request).toMatchObject({ id: "permission-mcp", provider: "plugin-direct", kind: "tool", mcp });
  expect(await plugin.items(agent.id)).toMatchObject([{ type: "user_message" }, { type: "tool_call", callId: "call-1", mcp }]);
  await plugin.client.respondToPermissionAndWait(agent.id, "permission-mcp", { behavior: "allow" });
  expect((await plugin.client.waitForFinish(agent.id, 15_000)).status).toBe("idle");
  expect(plugin.inputs("session.permission")).toMatchObject([
    { permissionId: "permission-mcp", response: { behavior: "allow" } },
  ]);
  expect((await plugin.agent(agent.id)).pendingPermissions).toEqual([]);
});

test("preserves skills in a plugin session's command list, and runs a command as one", async () => {
  const commands = [
    { name: "compact", description: "Compact the conversation" },
    { name: "diagnose", description: "Diagnose a bug", kind: "skill" },
  ];
  const plugin = await start({
    capabilities: [...CAPABILITIES, "prompt.command"],
    opening: [{ type: "session.commands", commands }],
  });
  const agent = await plugin.create();

  expect((await plugin.client.listCommands(agent.id)).commands).toEqual([
    { name: "compact", description: "Compact the conversation", argumentHint: "", kind: "command" },
    { name: "diagnose", description: "Diagnose a bug", argumentHint: "", kind: "skill" },
  ]);
  await plugin.say(agent.id, "/compact the start");
  await plugin.say(agent.id, "/unknown thing");
  expect(plugin.inputs("session.prompt").map(({ prompt }) => (prompt as { input: object }).input)).toEqual([
    { type: "command", name: "compact", arguments: "the start" },
    { type: "message", content: [{ type: "text", text: "/unknown thing" }] },
  ]);
});

test("notices during the opening are at the start of the conversation", async () => {
  const notice = { id: "startup", severity: "warning", title: "Full access", description: "Tools run without asking." };
  const plugin = await start({
    opening: [
      { type: "session.notice", notice },
      { type: "session.notice", notice: { id: "dismissed", severity: "info", title: "Hidden", dismissed: true } },
    ],
  });
  const agent = await plugin.create();
  await plugin.say(agent.id, "hello");

  expect(await plugin.items(agent.id)).toMatchObject([
    { type: "notification", level: "warning", message: "Full access\nTools run without asking." },
    { type: "user_message" },
    { type: "assistant_message" },
  ]);
});

test("a plugin's session and turn metrics reach clients", async () => {
  const metrics = [
    { label: "Model", value: "plugin-model" },
    { label: "Cache", value: "82%", tone: "ok" },
  ];
  const plugin = await start({
    capabilities: [...CAPABILITIES, "session.metrics"],
    handle: (input, emit) => {
      if (input.type !== "session.prompt") return false;
      const { sessionId, prompt } = input;
      const { clientMessageId } = prompt;
      emit({ type: "session.prompt_result", sessionId, clientMessageId, result: { type: "turn", turnId: "one" } });
      emit({ type: "session.turn", sessionId, turnId: "one", state: "started" });
      emit({ type: "timeline.item", sessionId, item: { type: "assistant_message", id: "answer", text: "Done" } });
      emit({ type: "session.metrics", sessionId, metrics: [{ label: "Cost", value: "$1.23" }] });
      const metrics = [{ label: "Model", value: "plugin-model" }, { label: "Cache", value: "82%", tone: "ok" }];
      emit({ type: "session.turn", sessionId, turnId: "one", state: "completed", metrics });
      return true;
    },
  });
  const agent = await plugin.create();
  await plugin.say(agent.id, "hello");

  const { entries } = await plugin.client.fetchAgentTimeline(agent.id, { direction: "tail", limit: 0, projection: "canonical" });
  expect(entries.at(-1)).toMatchObject({ item: { text: "Done" }, turnMetrics: metrics });
  expect((await plugin.agent(agent.id)).sessionMetrics).toEqual([{ label: "Cost", value: "$1.23" }]);
});

const LONG_TURN: Handle = (input, emit, memory) => {
  const { sessionId } = input;
  if (input.type === "session.interrupt") {
    emit({ type: "session.turn", sessionId, turnId: memory.turn, state: "canceled" });
    emit({ type: "request.completed", requestId: input.requestId });
    return true;
  }
  if (input.type !== "session.prompt") return false;
  const { clientMessageId, delivery } = input.prompt;
  if (delivery === "steer") {
    emit({ type: "session.prompt_result", sessionId, clientMessageId, result: { type: "steer", turnId: memory.turn } });
    emit({ type: "session.turn", sessionId, turnId: memory.turn, state: "completed" });
    return true;
  }
  memory.count = (memory.count ?? 0) + 1;
  memory.turn = `long-${memory.count}`;
  emit({ type: "session.prompt_result", sessionId, clientMessageId, result: { type: "turn", turnId: memory.turn } });
  emit({ type: "session.turn", sessionId, turnId: memory.turn, state: "started" });
  if (memory.count > 1) emit({ type: "session.turn", sessionId, turnId: memory.turn, state: "completed" });
  return true;
};

test.each([true, false])("a message in the middle of a turn, with prompt.steer: %s", async (steers) => {
  const capabilities = steers ? [...CAPABILITIES, "prompt.steer"] : CAPABILITIES;
  const plugin = await start({ capabilities, handle: LONG_TURN });
  const agent = await plugin.create();
  await plugin.client.sendMessage(agent.id, "first");
  await expect.poll(async () => (await plugin.agent(agent.id)).status).toBe("running");

  await plugin.client.sendMessage(agent.id, "follow up", { activeTurnBehavior: "steer" });

  expect((await plugin.client.waitForFinish(agent.id, 15_000)).status).toBe("idle");
  const prompts = plugin.inputs("session.prompt").map(({ prompt }) => {
    const { clientMessageId: _, ...rest } = prompt as Record<string, unknown>;
    return rest;
  });
  expect(prompts).toEqual([
    { delivery: "auto", input: { type: "message", content: [{ type: "text", text: "first" }] } },
    {
      delivery: steers ? "steer" : "auto",
      input: { type: "message", content: [{ type: "text", text: "follow up" }] },
      ...(steers && { clearPendingPermissions: true }),
    },
  ]);
  expect(plugin.inputs("session.interrupt")).toHaveLength(steers ? 0 : 1);
  expect(await plugin.messages(agent.id)).toEqual(["first", "follow up"]);
});

const child = (id: string, more: object = {}) => ({
  type: "session.opened",
  sessionId: id,
  capabilities: [],
  restoration: "parent",
  title: "Plugin child",
  cwd: "/workspace",
  ...more,
});
const childTurn = (id: string, state: string, turnId = "turn") => ({ type: "session.turn", sessionId: id, turnId, state });

test("a plugin's children keep their parents, and their status is that of the latest turn", async () => {
  const plugin = await start();
  const agent = await plugin.create();
  const open = plugin.inputs("session.open")[0]!.sessionId as string;
  const kid = (id: string, more: object = {}) => child(id, { parentSessionId: open, ...more });
  const statuses = async () => {
    const { subagents } = await plugin.client.listProviderSubagents(agent.id);
    return Object.fromEntries(subagents.map(({ id, status }) => [id, status]));
  };

  await plugin.say(
    agent.id,
    emit(
      kid("a", { toolCallId: "a-task", capabilities: ["session.subsession"] }),
      { type: "timeline.item", sessionId: "a", item: { type: "assistant_message", id: "a-message", text: "From a" } },
      kid("a.b", { parentSessionId: "a", toolCallId: "a.b-task" }),
      kid("again"),
      childTurn("again", "started", "first"),
      childTurn("again", "completed", "first"),
      kid("canceled"),
      childTurn("canceled", "started"),
      childTurn("canceled", "canceled"),
      { type: "session.closed", sessionId: "canceled" },
      kid("failed"),
      childTurn("failed", "failed"),
      { type: "session.closed", sessionId: "failed" },
      kid("quiet"),
      { type: "session.closed", sessionId: "quiet" },
      kid("restarted"),
      childTurn("restarted", "canceled"),
      childTurn("restarted", "started"),
      { type: "session.closed", sessionId: "restarted" },
      kid("broken"),
      childTurn("broken", "canceled"),
      { type: "session.closed", sessionId: "broken", error: { message: "Provider failed to close" } },
    ),
  );

  expect(await statuses()).toEqual({
    a: "running",
    "a.b": "running",
    again: "completed",
    canceled: "canceled",
    failed: "failed",
    quiet: "completed",
    restarted: "completed",
    broken: "failed",
  });
  const { subagents } = await plugin.client.listProviderSubagents(agent.id);
  const nested = subagents.find(({ id }) => id === "a.b");
  expect(nested).toMatchObject({ parentSubagentId: "a", toolCallId: "a.b-task", title: "Plugin child" });
  const { rows } = await plugin.client.fetchProviderSubagentTimeline(agent.id, "a", { direction: "tail", limit: 0 });
  expect(rows.map(({ item }) => item)).toMatchObject([{ type: "assistant_message", text: "From a" }]);

  await plugin.say(agent.id, emit(childTurn("again", "started", "second")));
  expect((await statuses()).again).toBe("running");
  await plugin.say(agent.id, emit(childTurn("again", "failed", "second")));
  expect((await statuses()).again).toBe("failed");
});

test("a runtime that fails instead of answering a prompt is not asked again", async () => {
  const plugin = await start({
    handle: (input, emit) => {
      if (input.type !== "session.prompt") return false;
      const { sessionId } = input;
      emit({ type: "session.runtime_failed", sessionId, error: { message: "Start a new thread" } });
      emit({ type: "session.closed", sessionId });
      return true;
    },
  });
  const agent = await plugin.create();

  await plugin.client.sendMessage(agent.id, "hello").catch(() => undefined);
  const finished = await plugin.client.waitForFinish(agent.id, 15_000);

  expect(finished).toMatchObject({ status: "error", error: "Start a new thread" });
  expect(plugin.inputs("session.prompt")).toHaveLength(1);
});

test("text that comes again as a whole is shown once, and a tool keeps its place", async () => {
  const plugin = await start();
  const agent = await plugin.create();
  const says = (text: string) => ({ type: "timeline.item", item: { type: "assistant_message", id: "split", text } });
  const tool = (status: string) => ({
    type: "timeline.item",
    item: { type: "tool_call", id: "tool", callId: "call", name: "read", detail: { type: "unknown", input: null, output: null }, error: null, status },
  });

  await plugin.say(agent.id, emit(tool("running"), says("a 😀"), says("a 😀 b"), says("a 😀 b"), tool("completed")));

  const items = (await plugin.items(agent.id)).slice(1);
  expect(items.filter(({ type }) => type === "assistant_message")).toMatchObject([{ messageId: "split", text: "a 😀 b" }]);
  const { entries } = await plugin.client.fetchAgentTimeline(agent.id, { direction: "tail", limit: 0, projection: "projected" });
  expect(entries.slice(1).map(({ item }) => item)).toMatchObject([
    { type: "tool_call", callId: "call", status: "completed" },
    { type: "assistant_message", text: "a 😀 b" },
  ]);
});

test("the user's own options for a plugin go below those of the agent", async () => {
  const plugin = await start(
    {},
    { providerOverrides: { "plugin-direct": { options: { nested: { base: true, replace: "config" }, list: [1, 2], scalar: "config" } } } },
  );
  await plugin.create();
  const agent = await plugin.create({ providerOptions: { nested: { replace: "agent" }, list: [3] } });

  const options = plugin.inputs("session.open").map(({ config }) => (config as { providerOptions: object }).providerOptions);
  expect(options).toEqual([
    { nested: { base: true, replace: "config" }, list: [1, 2], scalar: "config" },
    { nested: { base: true, replace: "agent" }, list: [3], scalar: "config" },
  ]);
  expect(agent.id).toBeTruthy();
});

test("only what the plugin may know of the session's variables reaches it", async () => {
  const plugin = await start({
    hooks: `server.addHook("agent.open.before", async ({ request }) => ({ ...request,
      env: { ...request.env, SESSION_TOKEN: "session", CLAUDECODE: "parent", PASEO_NODE_ENV: "development" } }));`,
  });
  const agent = await plugin.create();

  const { env } = plugin.inputs("session.open")[0]!.config as { env: Record<string, string> };
  expect(env).toMatchObject({ SESSION_TOKEN: "session", PASEO_AGENT_ID: agent.id });
  expect(env).not.toHaveProperty("CLAUDECODE");
  expect(env).not.toHaveProperty("PASEO_NODE_ENV");
});

test("a picture reaches the plugin as nothing but a picture", async () => {
  const plugin = await start({ capabilities: [...CAPABILITIES, "prompt.image"] });
  const agent = await plugin.create();
  const data = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]).toString("base64");

  await plugin.client.sendMessage(agent.id, "Inspect this", { images: [{ data, mimeType: "image/png" }] });
  await plugin.client.waitForFinish(agent.id, 15_000);

  const { input } = plugin.inputs("session.prompt")[0]!.prompt as { input: { content: { type: string }[] } };
  expect(input.content.filter(({ type }) => type === "image")).toEqual([{ type: "image", data, mimeType: "image/png" }]);
});

test("a send that throws is the error of the prompt", async () => {
  const plugin = await start({
    handle: (input) => {
      if (input.type === "session.prompt") throw new Error("Provider send failed");
      return false;
    },
  });
  const agent = await plugin.create();

  await plugin.client.sendMessage(agent.id, "hello").catch(() => undefined);

  expect(await plugin.client.waitForFinish(agent.id, 15_000)).toMatchObject({ status: "error", error: "Provider send failed" });
});

test("a session that does not open is an error with the plugin's words, and the next one can open", async () => {
  const plugin = await start({
    handle: (input, emit, memory) => {
      if (input.type !== "session.open" || memory.failed) return false;
      memory.failed = true;
      emit({ type: "request.failed", requestId: input.requestId, error: { message: "Registration is in progress" } });
      return true;
    },
  });
  await expect(plugin.create()).rejects.toThrow("Registration is in progress");
  const agent = await plugin.create();
  expect(await plugin.say(agent.id, "hello")).toBe("idle");
});

test("a plugin that dies is an error for its agents", async () => {
  const plugin = await start({
    handle: (input) => {
      if (input.type !== "session.prompt") return false;
      setTimeout(() => process.exit(1), 50);
      return false;
    },
  });
  const agent = await plugin.create();

  await plugin.say(agent.id, "hello");

  await expect.poll(async () => (await plugin.client.listPlugins())[0]?.status, { timeout: 15_000 }).toBe("failed");
  await expect.poll(async () => (await plugin.agent(agent.id)).lastError).toContain("Plugin process exited");
});
