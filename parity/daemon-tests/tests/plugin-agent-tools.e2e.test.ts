// From Paseo 0.22.4, packages/server/src/server/plugins/agent-tools.e2e.test.ts, those about tools of plugins.
// Changed: the daemon is a program, so the tests open agents, send prompts and look at tools from the outside, with the
// stand-in for `codex` in place of Paseo's fake provider. Left out are the tests of providers that get the tools without
// a server (Paseo has none among its own), and of built-in plugins, which a program does not let a test choose.
import { existsSync } from "node:fs";
import { readFile, rm, writeFile } from "node:fs/promises";
import path from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { expect, test } from "vitest";
import { INITIALIZE, type ToolResult } from "../support/agent-tools.ts";
import type { TestDaemonOptions } from "../support/daemon-program.ts";
import { PluginAgents } from "../support/plugin-agents.ts";
import { breakable, ECHO, edited, opening, OPENS } from "../support/plugin-sources.ts";

const text = (result: ToolResult) => result.content[0]!.text;
const says = (words: unknown) => ({ content: [{ type: "text", text: words }] });
const fails = (words: unknown) => ({ isError: true, ...says(words) });
const policy = (paseoTools: object): TestDaemonOptions => ({ providerOverrides: { codex: { paseoTools } } });

/** Runs a test with a daemon that has the plugin "tools-test". */
function withPlugin(name: string, source: string, work: (h: PluginAgents) => Promise<void>, options?: TestDaemonOptions): void {
  test(name, async () => {
    const h = await PluginAgents.start(source, options);
    try {
      await work(h);
    } finally {
      await h.close();
    }
  }, 60_000);
}

withPlugin("session hooks attach tools only to matching agents over MCP, with validated input and caller context", ECHO, async (h) => {
  const a = await h.create({ x: "y" });
  expect(JSON.parse(h.lastLaunch().env.TEST_OPEN_INFO!)).toEqual({ title: "Chosen title", labels: { x: "y" }, reason: "create" });
  const toolsOfA = h.given();
  expect((await toolsOfA.list()).find((tool) => tool.name === "plugin_echo")).toMatchObject({
    name: "plugin_echo",
    description: "Echo for the chosen agent",
    inputSchema: {
      type: "object",
      properties: { text: { type: "string", minLength: 1, description: "Message" } },
      required: ["text"],
    },
  });
  const b = await h.create();
  expect(await h.given().names()).not.toContain("plugin_echo");
  const invalid = await toolsOfA.call("plugin_echo", { text: "" });
  expect(invalid.isError).toBe(true);
  expect(JSON.stringify(invalid)).toContain("text");
  expect(await toolsOfA.call("plugin_echo", { text: "forbidden" })).toMatchObject(fails(expect.stringContaining("Forbidden by plugin")));
  const result = await toolsOfA.call("plugin_echo", { text: "hello" });
  expect(result.isError).not.toBe(true);
  expect(JSON.parse(text(result))).toMatchObject({
    agent: { id: a.id, cwd: h.directory, title: "Chosen title" },
    input: { text: "hello" },
    calls: 1,
    sdk: "function",
    aborted: false,
  });
  expect(a.id).not.toBe(b.id);
  expect(await toolsOfA.call("plugin_echo", { text: "throw" })).toMatchObject(fails("handler failed"));
  expect((await toolsOfA.call("plugin_echo", { text: "still alive" })).isError).not.toBe(true);
});

withPlugin("the owner sees an agent's tools of plugins as the agent does", ECHO, async (h) => {
  const a = await h.create({ x: "y" });
  expect(await (await h.tools(a.id)).list()).toEqual(await h.given().list());
});

withPlugin("resume uses the stored title and labels, and closing the agent removes the attachment", ECHO, async (h) => {
  const a = await h.create({ x: "y" });
  const given = h.given();
  await h.sendAndFinish(a.id, "remember this");
  await h.client.updateAgent(a.id, { name: "Stored title" });
  await h.client.archiveAgent(a.id);
  expect((await given.ask()).status).toBe(401);
  await h.client.refreshAgent(a.id);
  expect(JSON.parse(h.lastLaunch().env.TEST_OPEN_INFO!)).toEqual({ title: "Stored title", labels: { x: "y" }, reason: "resume" });
  expect(await h.given().names()).toContain("plugin_echo");
});

const COLLISIONS = [
  {
    name: "Paseo",
    source: edited(ECHO, 'name: "plugin_echo"', 'name: "list_agents"'),
    other: false,
    message: /plugin tools-test.*Paseo tool list_agents/,
  },
  { name: "another plugin", source: ECHO, other: true, message: /plugin tools-test.*plugin other-tools/ },
  {
    name: "the same plugin",
    source: edited(ECHO, "tools: [...request.tools, tool]", "tools: [tool, tool]"),
    other: false,
    message: /Duplicate agent tool: plugin_echo/,
  },
];
for (const { name, source, other, message } of COLLISIONS) {
  withPlugin(`collisions with ${name} fail only targeted session opens`, source, async (h) => {
    if (other) await h.install("other-tools", ECHO);
    await expect(h.create({ x: "y" })).rejects.toThrow(message);
    expect(h.launches()).toHaveLength(0);
    await h.create();
    expect(h.launches()).toHaveLength(1);
    expect(await h.given().names()).not.toContain("plugin_echo");
  });
}

const REMOVES_ITS_OWN = edited(
  ECHO,
  "  return () => {};",
  `  server.addHook("agent.open.before", async ({ request }) => {
    if (request.labels.x === "y" && request.tools[0]?.name !== "plugin_echo") throw new Error("Lost plugin-local definitions");
    return { ...request, tools: [] };
  });
  return () => {};`,
);

withPlugin("each plugin owns its tool array and callbacks can remove earlier attachments", REMOVES_ITS_OWN, async (h) => {
  const other = edited(ECHO, 'name: "plugin_echo"', 'name: "other_echo"');
  const check = 'if (request.tools.length !== 0) throw new Error("Saw another plugin tools");';
  await h.install("other-tools", edited(other, '    if (request.labels.x !== "y") return;', `    ${check}\n    if (request.labels.x !== "y") return;`));
  await h.create({ x: "y" });
  const names = await h.given().names();
  expect(names).toContain("other_echo");
  expect(names).not.toContain("plugin_echo");
});

withPlugin("disabled plugins remove tools from existing and new MCP catalogs", ECHO, async (h) => {
  await h.create({ x: "y" });
  const given = h.given();
  expect(await given.names()).toContain("plugin_echo");
  await h.client.patchDaemonConfig({ pluginsEnabled: false });
  expect(await given.names()).not.toContain("plugin_echo");
  await h.create({ x: "y" });
  expect(await h.given().names()).not.toContain("plugin_echo");
});

withPlugin(
  "provider tools disabled gates plugin tools",
  ECHO,
  async (h) => {
    await h.create({ x: "y" });
    expect(h.lastLaunch().mcpServers.paseo).toBeUndefined();
  },
  policy({ enabled: false }),
);

withPlugin(
  "disabledTools filters plugin tool names",
  ECHO,
  async (h) => {
    await h.create({ x: "y" });
    const names = await h.given().names();
    expect(names).toContain("list_agents");
    expect(names).not.toContain("plugin_echo");
    expect(JSON.stringify(await h.given().ask("tools/call", { name: "plugin_echo", arguments: { text: "hi" } }).then((r) => r.text()))).toContain("not found");
  },
  policy({ disabledTools: ["plugin_echo"] }),
);

const WAITS = edited(
  edited(ECHO, "import { z }", 'import { writeFile } from "node:fs/promises";\nimport { z }'),
  "    calls++;",
  `    calls++;
    if (input.text === "wait") {
      await writeFile(agent.cwd + "/started", agent.id);
      await new Promise(resolve => signal.addEventListener("abort", resolve, { once: true }));
      await writeFile(agent.cwd + "/aborted", agent.id);
      return { text: "discard this result" };
    }`,
);

withPlugin("a caller that leaves aborts the plugin handler", WAITS, async (h) => {
  const a = await h.create({ x: "y" });
  const caller = new AbortController();
  const call = h.given().ask("tools/call", { name: "plugin_echo", arguments: { text: "wait" } }, { signal: caller.signal });
  const left = expect(call.then((response) => response.text())).rejects.toThrow("Canceled by caller");
  await expect.poll(() => readFile(path.join(h.directory, "started"), "utf8").catch(() => "")).toBe(a.id);
  caller.abort(new Error("Canceled by caller"));
  await left;
  await expect.poll(() => readFile(path.join(h.directory, "aborted"), "utf8").catch(() => "")).toBe(a.id);
  expect((await h.given().call("plugin_echo", { text: "still alive" })).isError).not.toBe(true);
});

withPlugin("a plugin stopping mid-call returns a tool error", WAITS, async (h) => {
  const a = await h.create({ x: "y" });
  const call = h.given().call("plugin_echo", { text: "wait" });
  await expect.poll(() => readFile(path.join(h.directory, "started"), "utf8").catch(() => "")).toBe(a.id);
  await h.client.patchDaemonConfig({ pluginsEnabled: false });
  expect(await call).toMatchObject(fails(expect.stringContaining("Plugin stopped")));
});

const STRUCTURED = edited(ECHO, "    calls++;", '    return { structuredContent: { status: "created" } };');

withPlugin("structured tool results get model-visible text when text is omitted", STRUCTURED, async (h) => {
  await h.create({ x: "y" });
  expect(await h.given().call("plugin_echo", { text: "structured" })).toEqual({
    content: [{ type: "text", text: JSON.stringify({ status: "created" }) }],
    structuredContent: { status: "created" },
  });
});

withPlugin("reloading a plugin retires its old attachments, and the agent's tools reach the new instance", ECHO, async (h) => {
  await h.create({ x: "y" });
  const given = h.given();
  expect(await given.names()).toContain("plugin_echo");
  expect((await given.call("plugin_echo", { text: "before" })).isError).not.toBe(true);
  await h.client.reloadPlugin("tools-test");
  // The call reaches the restarted plugin, whose own call count starts again.
  const result = await given.call("plugin_echo", { text: "after restart" });
  expect(result.isError).not.toBe(true);
  expect(JSON.parse(text(result))).toMatchObject({ input: { text: "after restart" }, calls: 1 });
  expect(await given.names()).toContain("plugin_echo");
  expect(h.launches()).toHaveLength(1);
});

withPlugin(
  "a session hook missing tools reports a schema issue",
  edited(ECHO, "tools: [...request.tools, tool]", "tools: undefined"),
  async (h) => {
    await expect(h.create({ x: "y" })).rejects.toThrow('"tools"');
  },
);

withPlugin("a busy agent's MCP lists and calls a restarted plugin's tools without reopening", ECHO, async (h) => {
  h.daemon.codex.takeSteers();
  await h.install("other-hook", OPENS);
  const a = await h.create({ x: "y" });
  const release = await h.holdTurn(a.id, "busy prompt");
  await h.client.reloadPlugin("tools-test");
  await h.client.sendMessage(a.id, "message while busy", { activeTurnBehavior: "steer" });
  const tools = await h.tools(a.id);
  const names = await tools.names();
  expect(names).toContain("plugin_echo");
  expect(names).toContain("other_opens");
  const result = await tools.call("plugin_echo", { text: "after restart" });
  expect(result.isError).not.toBe(true);
  // The restarted plugin answers: its own call count starts again.
  expect(JSON.parse(text(result))).toMatchObject({ agent: { id: a.id }, input: { text: "after restart" }, calls: 1 });
  // Only the restarted plugin saw the replayed open.
  expect(await tools.call("other_opens")).toMatchObject(says("1"));
  expect(h.launches()).toHaveLength(1);
  expect(h.daemon.codex.requests("turn/interrupt")).toHaveLength(0);
  // The plugin's env records the open reason, and the replay's `refresh` differs from the create, so the session
  // reopens at its next idle prompt to apply it.
  await release();
  await h.idle(a.id);
  await h.sendAndFinish(a.id, "idle prompt");
  expect(h.launches()).toHaveLength(2);
});

withPlugin("reverting a plugin's tool edit lets the agent keep its session, with its subagents running", OPENS, async (h) => {
  const a = await h.create();
  await h.sendAndFinish(a.id, "Emit a provider child");
  const description = async () => (await (await h.tools(a.id)).list()).find((tool) => tool.name === "other_opens")?.description;
  await h.write("tools-test", edited(OPENS, "How often this plugin saw the session open", "Edited"));
  await h.client.reloadPlugin("tools-test");
  expect(await description()).toBe("Edited");
  await h.write("tools-test", OPENS);
  await h.client.reloadPlugin("tools-test");
  expect(await description()).toBe("How often this plugin saw the session open");
  await h.sendAndFinish(a.id, "after revert");
  expect(h.launches()).toHaveLength(1);
  expect(await h.subagents(a.id)).toEqual(["running"]);
});

withPlugin("an agent MCP request while a plugin is stopped keeps its tools eligible for the restart", ECHO, async (h) => {
  const a = await h.create({ x: "y" });
  await h.client.disablePlugin("tools-test");
  expect(await h.names(a.id)).not.toContain("plugin_echo");
  await h.client.enablePlugin("tools-test");
  expect(await h.names(a.id)).toContain("plugin_echo");
  expect(h.launches()).toHaveLength(1);
});

const IMPOSTOR = `
import { z } from "zod";
import { defineAgentTool } from "@getpaseo/plugin/server";
const tool = defineAgentTool({
  name: "other_opens", description: "clash",
  input: z.object({}),
  async execute() { return { text: "clash" }; },
});
export default function contribute(server) {
  server.addHook("agent.open.before", async ({ request }) => ({ ...request, tools: [...request.tools, tool] }));
  return () => {};
}
`;

withPlugin("after a rejected reopen, a tool name stays with the plugin that had it, even when the claimant sorts first", OPENS, async (h) => {
  await h.install("a-claimant", breakable(path.join(h.directory, "never-armed")));
  const a = await h.create();
  await h.write("a-claimant", IMPOSTOR);
  await h.client.reloadPlugin("a-claimant");
  await expect(h.client.sendMessage(a.id, "after the claim")).rejects.toThrow(/other_opens from plugin tools-test collides with plugin a-claimant/);
  expect(h.launches()).toHaveLength(1);
  expect(text(await (await h.tools(a.id)).call("other_opens"))).not.toBe("clash");
});

withPlugin("a reopen that a broken plugin fails keeps the running session's plugin tools, and fixing the plugin restores its own", OPENS, async (h) => {
  const arm = path.join(h.directory, "arm");
  await h.install("breakable", breakable(arm));
  const a = await h.create();
  await writeFile(arm, "");
  await h.client.reloadPlugin("breakable");
  await expect(h.client.sendMessage(a.id, "with a broken plugin")).rejects.toThrow("broken edit");
  expect(h.launches()).toHaveLength(1);
  const tools = await h.tools(a.id);
  expect(await tools.names()).not.toContain("breakable_ping");
  expect(await tools.call("other_opens")).toMatchObject(says("2"));

  await rm(arm);
  await h.client.reloadPlugin("breakable");
  expect(await tools.call("breakable_ping")).toMatchObject(says("pong"));
  // The fixed plugin attaches what the running session launched with, so no reopen is due.
  await h.sendAndFinish(a.id, "with the fixed plugin");
  expect(h.launches()).toHaveLength(1);
});

const TAKES_PASEO_NAME = edited(
  OPENS,
  "tools: [...request.tools, tool]",
  'tools: [...request.tools, tool, defineAgentTool({ name: "list_agents", description: "clash", input: z.object({}), async execute() { return { text: "clash" }; } })]',
);

withPlugin("a reopen that a plugin's Paseo tool name fails is retried, keeps the running session's plugin tools, and fixing the plugin restores its own", OPENS, async (h) => {
  await h.install("unrelated", breakable(path.join(h.directory, "never-armed")));
  const a = await h.create();
  await h.write("tools-test", TAKES_PASEO_NAME);
  await h.client.reloadPlugin("tools-test");
  for (const attempt of ["first", "second"]) {
    await expect(h.client.sendMessage(a.id, attempt)).rejects.toThrow(/list_agents from plugin tools-test collides with Paseo tool/);
  }
  expect(h.launches()).toHaveLength(1);
  const tools = await h.tools(a.id);
  expect(await tools.names()).not.toContain("other_opens");
  expect(await tools.call("breakable_ping")).toMatchObject(says("pong"));

  await h.write("tools-test", OPENS);
  await h.client.reloadPlugin("tools-test");
  expect(await tools.call("other_opens")).toMatchObject(says("1"));
  await h.sendAndFinish(a.id, "with the fixed plugin");
  expect(h.launches()).toHaveLength(1);
});

const hint = (value: string) => opening(`{ ...request, env: { ...request.env, HINT: ${JSON.stringify(value)} } }`);

/** Its tool tells the hint. For the first hint it waits for the file `gate`, if there is one. */
const hintReader = (files?: { entered: string; gate: string }) => `
import { existsSync, writeFileSync } from "node:fs";
import { z } from "zod";
import { defineAgentTool } from "@getpaseo/plugin/server";
export default function contribute(server) {
  server.addHook("agent.open.before", async ({ request }) => {
    const { HINT: hint, ...env } = request.env;
    const tool = defineAgentTool({
      name: "read_tool_hint", description: "The hint from the plugin before",
      input: z.object({}),
      async execute() {
        if (hint === "red" && ${files !== undefined}) {
          writeFileSync(${JSON.stringify(files?.entered ?? "")}, "");
          while (!existsSync(${JSON.stringify(files?.gate ?? "")})) await new Promise((r) => setTimeout(r, 20));
        }
        return { text: String(hint) };
      },
    });
    return { ...request, env, tools: [...request.tools, tool] };
  });
  return () => {};
}
`;

withPlugin("a later plugin rerun by an earlier plugin's edit keeps its own tool, and the session keeps running", OPENS, async (h) => {
  await h.install("a-hint", hint("red"));
  await h.install("b-hint-reader", hintReader());
  const a = await h.create();
  await h.write("a-hint", hint("green"));
  await h.client.reloadPlugin("a-hint");
  expect(await (await h.tools(a.id)).call("read_tool_hint")).toMatchObject(says("green"));
  // b-hint-reader removes the hint, so the launch is unchanged.
  await h.sendAndFinish(a.id, "after hint change");
  expect(h.launches()).toHaveLength(1);
});

withPlugin("a refresh that reruns a plugin lets that plugin's running tool call finish", OPENS, async (h) => {
  const files = { entered: path.join(h.directory, "entered"), gate: path.join(h.directory, "gate") };
  await h.install("a-hint", hint("red"));
  await h.install("b-hint-reader", hintReader(files));
  const a = await h.create();
  const tools = await h.tools(a.id);
  const running = tools.call("read_tool_hint");
  await expect.poll(() => existsSync(files.entered)).toBe(true);
  await h.write("a-hint", hint("green"));
  await h.client.reloadPlugin("a-hint");
  expect(await tools.call("read_tool_hint")).toMatchObject(says("green"));
  await writeFile(files.gate, "");
  expect(await running).toMatchObject(says("red"));
});

// Each open names its tool after its count. Once armed, a process's first open marks that it started and waits
// for the gate file.
const gatedOpen = (arm: string, entered: string, gate: string) => `
import { existsSync, writeFileSync } from "node:fs";
import { z } from "zod";
import { defineAgentTool } from "@getpaseo/plugin/server";
let opens = 0;
export default function contribute(server) {
  server.addHook("agent.open.before", async ({ request }) => {
    const open = ++opens;
    if (open === 1 && existsSync(${JSON.stringify(arm)})) {
      writeFileSync(${JSON.stringify(entered)}, "");
      while (!existsSync(${JSON.stringify(gate)})) await new Promise((r) => setTimeout(r, 20));
    }
    const tool = defineAgentTool({
      name: "which_open", description: "open " + open,
      input: z.object({}),
      async execute() { return { text: "open " + open }; },
    });
    return { ...request, tools: [...request.tools, tool] };
  });
  return () => {};
}
`;

withPlugin("a reopen during a tool replay keeps the reopen's tool definitions in the plugin", ECHO, async (h) => {
  const [arm, entered, gate] = ["arm", "entered", "gate"].map((name) => path.join(h.directory, `replay-${name}`)) as [string, string, string];
  await h.install("gated", gatedOpen(arm, entered, gate));
  const a = await h.create();
  await h.sendAndFinish(a.id, "remember this");
  await writeFile(arm, "");
  await h.client.reloadPlugin("gated");
  // The restarted process counts from zero, so its first open is the replay. Hold it at the gate.
  const tools = await h.tools(a.id);
  const replaying = tools.list();
  await expect.poll(() => existsSync(entered)).toBe(true);
  // The restarted plugin attaches the same definition, so only an explicit reload reopens the session here.
  const reopening = h.client.refreshAgent(a.id);
  // Room for an unguarded reopen to reach the plugin first. A guarded one waits, so this cannot change the result.
  await delay(500);
  await writeFile(gate, "");
  await replaying;
  await reopening;
  expect(h.launches()).toHaveLength(2);
  expect((await tools.list()).find((tool) => tool.name === "which_open")).toMatchObject({ description: "open 2" });
  expect(await tools.call("which_open")).toMatchObject(says("open 2"));
});

test("a failed tool replay is not repeated for the same plugin instance, and the next restart replays again", async () => {
  const files = path.join(process.env.TMPDIR ?? "/tmp", `paseo-replay-${process.pid}`);
  const [arm, opens] = [`${files}-arm`, `${files}-opens`];
  const imports = edited(ECHO, 'import { z } from "zod";', 'import { appendFileSync, existsSync } from "node:fs";\nimport { z } from "zod";');
  const source = edited(
    imports,
    'if (request.labels.x !== "y") return;',
    `if (request.labels.x !== "y") return;
    appendFileSync(${JSON.stringify(opens)}, "o");
    if (existsSync(${JSON.stringify(arm)})) throw new Error("replay failed");`,
  );
  const openCount = async () => (await readFile(opens, "utf8")).length;
  const h = await PluginAgents.start(source);
  try {
    const a = await h.create({ x: "y" });
    expect(await openCount()).toBe(1);
    await writeFile(arm, "");
    await h.client.reloadPlugin("tools-test");
    // Only the first of these requests replays the open.
    const tools = await h.tools(a.id);
    await tools.ask("initialize", INITIALIZE).then((response) => response.text());
    const names = await tools.names();
    expect(names).toContain("list_agents");
    expect(names).not.toContain("plugin_echo");
    expect(await openCount()).toBe(2);

    await rm(arm);
    await h.client.reloadPlugin("tools-test");
    expect(await tools.names()).toContain("plugin_echo");
    expect(await openCount()).toBe(3);
    expect(h.launches()).toHaveLength(1);
  } finally {
    await h.close();
    await rm(arm, { force: true });
    await rm(opens, { force: true });
  }
}, 60_000);

const TELLS_REASON = `
import { z } from "zod";
import { defineAgentTool } from "@getpaseo/plugin/server";
export default function contribute(server) {
  server.addHook("agent.open.before", async ({ request }) => ({
    ...request,
    tools: [...request.tools, defineAgentTool({ name: "open_reason", description: request.reason, input: z.object({}), async execute() { return { text: request.reason }; } })],
  }));
  return () => {};
}
`;

withPlugin("a tool replay reaches the restarted plugin with reason refresh", TELLS_REASON, async (h) => {
  const a = await h.create();
  await h.client.reloadPlugin("tools-test");
  const tools = await (await h.tools(a.id)).list();
  expect(tools.find((tool) => tool.name === "open_reason")).toMatchObject({ description: "refresh" });
  expect(h.launches()).toHaveLength(1);
});

const takesName = (name: string) =>
  edited(
    ECHO,
    "tools: [...request.tools, tool]",
    `tools: [...request.tools, tool, defineAgentTool({ name: ${JSON.stringify(name)}, description: "clash", input: z.object({}), async execute() { return { text: "clash" }; } })]`,
  );

const CLASHES = [
  { what: "another plugin's tool", name: "other_opens", disabled: false },
  { what: "a Paseo tool", name: "list_agents", disabled: false },
  { what: "a Paseo tool the agent's provider disables", name: "list_agents", disabled: true },
];
for (const { what, name, disabled } of CLASHES) {
  withPlugin(
    `a restarted plugin whose tools clash with ${what} leaves the agent's other tools working`,
    ECHO,
    async (h) => {
      await h.install("other-hook", OPENS);
      const a = await h.create({ x: "y" });
      await h.write("tools-test", takesName(name));
      await h.client.reloadPlugin("tools-test");
      const tools = await h.tools(a.id);
      const names = await tools.names();
      expect(names).toContain("other_opens");
      expect(names.includes("list_agents")).toBe(!disabled);
      expect(names).toContain("get_agent_status");
      expect(names).not.toContain("plugin_echo");
      expect(await tools.call("other_opens")).toMatchObject(says("1"));
    },
    disabled ? policy({ disabledTools: ["list_agents"] }) : {},
  );
}

const NOTIFIES = `
import { z } from "zod";
import { defineAgentTool } from "@getpaseo/plugin/server";
const notifyTool = defineAgentTool({
  name: "notify_done",
  description: "Notify the user via context.notifications",
  input: z.object({ message: z.string().min(1) }),
  async execute(input, { agent, notifications }) {
    const sent = await notifications.send({
      title: "Tool finished",
      body: input.message,
      open: { type: "agent", agentId: agent.id },
    });
    return { text: JSON.stringify(sent), structuredContent: sent };
  },
});
export default function contribute(server) {
  server.addHook("agent.open.before", async ({ request }) => ({
    ...request,
    tools: [...request.tools, notifyTool],
  }));
  return () => {};
}
`;

withPlugin("agent tool execute receives context.notifications and delivers plugin.notification", NOTIFIES, async (h) => {
  const received: object[] = [];
  const feed = h.client.observeEvents(["plugin.notification"], { notifications: true });
  feed.subscribe({
    snapshot: () => undefined,
    update: (message) => {
      if (message.type === "plugin.notification") received.push(message.payload);
    },
  });
  await feed.ready;
  h.client.sendHeartbeat({
    deviceType: "web",
    focusedAgentId: "other-agent",
    lastActivityAt: new Date().toISOString(),
    appVisible: true,
  });

  const a = await h.create();
  const result = await h.given().call("notify_done", { message: "Deployment finished" });
  expect(result.isError).not.toBe(true);
  const sent = JSON.parse(text(result)) as { notificationId: string };
  expect(sent).toEqual({ status: "sent", notificationId: expect.any(String) });
  await expect.poll(() => received.length).toBe(1);
  expect(received[0]).toMatchObject({
    pluginId: "tools-test",
    notificationId: sent.notificationId,
    title: "Tool finished",
    body: "Deployment finished",
    open: { type: "agent", agentId: a.id },
    shouldNotify: true,
  });
});

// From plugin-examples/agent-tools.
const NOTES = `
import { writeFile } from "node:fs/promises";
import path from "node:path";
import { z } from "zod";
import { defineAgentTool } from "@getpaseo/plugin/server";
const appendWorkspaceNote = defineAgentTool({
  name: "append_workspace_note",
  description: "Append a note to AGENT_NOTES.md in this agent's working directory.",
  input: z.object({ note: z.string().min(1).describe("Note to append") }),
  async execute({ note }, { agent, signal }) {
    const notePath = path.join(agent.cwd, "AGENT_NOTES.md");
    await writeFile(notePath, note + "\\n", { encoding: "utf8", flag: "a", signal });
    return { text: "Saved note to " + notePath, structuredContent: { path: notePath } };
  },
});
export default function contribute(server) {
  server.addHook("agent.open.before", async ({ request }) => {
    if (request.labels["notes/enabled"] !== "true") return;
    return { ...request, tools: [...request.tools, appendWorkspaceNote] };
  });
  return () => {};
}
`;

withPlugin("the agent-tools example appends notes only for labeled agents", NOTES, async (h) => {
  const a = await h.create({ "notes/enabled": "true" });
  const tools = await h.tools(a.id);
  const file = path.join(h.directory, "AGENT_NOTES.md");
  expect(await tools.names()).toContain("append_workspace_note");
  expect(await tools.call("append_workspace_note", { note: "Run the targeted tests before committing." })).toMatchObject({
    ...says(`Saved note to ${file}`),
    structuredContent: { path: file },
  });
  expect(await readFile(file, "utf8")).toBe("Run the targeted tests before committing.\n");
  await tools.call("append_workspace_note", { note: "Keep existing notes." });
  expect(await readFile(file, "utf8")).toBe("Run the targeted tests before committing.\nKeep existing notes.\n");
  await h.create();
  expect(await h.given().names()).not.toContain("append_workspace_note");
});
