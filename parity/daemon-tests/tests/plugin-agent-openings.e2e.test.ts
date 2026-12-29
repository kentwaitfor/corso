// From Paseo 0.22.4, packages/server/src/server/plugins/agent-tools.e2e.test.ts and agent-configuration.e2e.test.ts, those
// about what plugins change when an agent opens, and about opening it again.
// Changed: the daemon is a program, so the tests open agents, send prompts and look at tools from the outside, with the
// stand-in for `codex` in place of Paseo's fake provider. Left out are the tests of agents that are only opened to read
// their history, which no request of a client does, and of providers that are plugins.
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { writeFile } from "node:fs/promises";
import path from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { expect, test } from "vitest";
import { DaemonClient } from "../support/daemon-client.ts";
import type { TestDaemonOptions } from "../support/daemon-program.ts";
import { OwnModel, send } from "../support/own-model.ts";
import { PluginAgents } from "../support/plugin-agents.ts";
import { COMPANY, COMPANY_SERVER, ECHO, edited, opening, OPENS } from "../support/plugin-sources.ts";
import { readSavedAgent } from "../support/saved-state.ts";

const NOTHING = "export default function contribute() { return () => {}; }";
/** A server as codex is told about it. */
const COMPANY_FOR_CODEX = { url: COMPANY_SERVER.url };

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

withPlugin("an idle agent reopens once before its next prompt after a session-hook plugin reload", ECHO, async (h) => {
  const b = await h.create();
  const tools = await h.tools(b.id);
  expect(await tools.names()).not.toContain("plugin_echo");
  await h.write("tools-test", edited(ECHO, '    if (request.labels.x !== "y") return;', ""));
  await h.client.reloadPlugin("tools-test");
  expect(h.launches()).toHaveLength(1);
  await h.sendAndFinish(b.id, "first prompt");
  expect(h.launches()).toHaveLength(2);
  expect(await tools.names()).toContain("plugin_echo");
  await h.sendAndFinish(b.id, "second prompt");
  expect(h.launches()).toHaveLength(2);
  const { pid } = h.lastLaunch();
  expect(h.daemon.codex.requests("turn/start").map((turn) => turn.pid)).toEqual([pid, pid]);
  expect(h.daemon.codex.requests("turn/interrupt")).toHaveLength(0);
});

const wrapped = (profile: string) => opening(`{ ...request, wrap: ["/usr/bin/env", ${JSON.stringify(`TEST_WRAP=${profile}`)}] }`);

withPlugin("a plugin reload that changes the launch wrap reopens the idle session with the new wrap", wrapped("first"), async (h) => {
  const a = await h.create();
  expect(h.lastLaunch().env.TEST_WRAP).toBe("first");
  await h.write("tools-test", wrapped("second"));
  await h.client.reloadPlugin("tools-test");
  await h.sendAndFinish(a.id, "after reload");
  expect(h.launches()).toHaveLength(2);
  expect(h.lastLaunch().env.TEST_WRAP).toBe("second");
});

withPlugin("only one plugin can wrap the launch", wrapped("first"), async (h) => {
  await h.install("other-wrap", wrapped("other"));
  await expect(h.create()).rejects.toThrow(/wrap/);
  expect(h.launches()).toHaveLength(0);
});

withPlugin("a busy agent is steered after plugin reload and reopens only at its next idle prompt", ECHO, async (h) => {
  h.daemon.codex.takeSteers();
  const a = await h.create({ x: "y" });
  const release = await h.holdTurn(a.id, "busy prompt");
  await h.client.reloadPlugin("tools-test");
  await h.client.sendMessage(a.id, "steering prompt", { activeTurnBehavior: "steer" });
  await h.daemon.codex.arrived("turn/steer");
  expect(h.launches()).toHaveLength(1);
  expect(h.daemon.codex.requests("turn/interrupt")).toHaveLength(0);
  await release();
  await h.idle(a.id);
  await h.sendAndFinish(a.id, "idle prompt");
  expect(h.launches()).toHaveLength(2);
  expect(h.daemon.codex.requests("turn/interrupt")).toHaveLength(0);
  expect(await h.given().names()).toContain("plugin_echo");
  await h.sendAndFinish(a.id, "stable prompt");
  expect(h.launches()).toHaveLength(2);
});

withPlugin("reloading a plugin keeps an agent it does not target on its provider session, with its subagents running", ECHO, async (h) => {
  const b = await h.create();
  await h.sendAndFinish(b.id, "Emit a provider child");
  expect(await h.subagents(b.id)).toEqual(["running"]);
  await h.client.reloadPlugin("tools-test");
  await h.sendAndFinish(b.id, "after reload");
  expect(h.launches()).toHaveLength(1);
  expect(await h.subagents(b.id)).toEqual(["running"]);
});

withPlugin("a restarted plugin that attaches the same tools keeps the agent's session, and the new instance answers", OPENS, async (h) => {
  const a = await h.create();
  await h.sendAndFinish(a.id, "Emit a provider child");
  await h.client.reloadPlugin("tools-test");
  await h.sendAndFinish(a.id, "after reload");
  expect(h.launches()).toHaveLength(1);
  expect(await h.subagents(a.id)).toEqual(["running"]);
  // The restarted instance counts the one replayed open.
  expect((await (await h.tools(a.id)).call("other_opens")).content).toEqual([{ type: "text", text: "1" }]);
});

withPlugin("a changed plugin does not reopen an agent while a subagent runs", wrapped("first"), async (h) => {
  const a = await h.create();
  await h.sendAndFinish(a.id, "Emit a provider child");
  await h.write("tools-test", wrapped("second"));
  await h.client.reloadPlugin("tools-test");
  await h.sendAndFinish(a.id, "after reload");
  expect(h.launches()).toHaveLength(1);
  expect(h.daemon.log()).toContain("Deferring stale plugin session reopen while background work is active");
});

const BY_METADATA = edited(OPENS, "opens++;", 'opens++;\n    if (request.metadata.tools !== "on") return;');

withPlugin("a plugin reload reruns its callback with the agent's current metadata", BY_METADATA, async (h) => {
  const a = await h.create();
  expect(await h.names(a.id)).not.toContain("other_opens");
  await h.client.setAgentMetadata(a.id, { tools: "on" });
  await h.client.reloadPlugin("tools-test");
  expect(await h.names(a.id)).toContain("other_opens");
  // The session launched without the tool, so it reopens at the next idle prompt.
  await h.sendAndFinish(a.id, "after metadata");
  expect(h.launches()).toHaveLength(2);
});

const SETS_X = opening('{ ...request, env: { ...request.env, TEST_X: "yes" } }');
const NEEDS_X = opening('request.env.TEST_X === "yes" ? { ...request, env: { ...request.env, TEST_Y: "yes" } } : undefined');

withPlugin("a plugin reruns when an earlier plugin changes what it receives, and the session reopens with the composed launch", OPENS, async (h) => {
  await h.install("a-sets-x", SETS_X);
  const a = await h.create();
  expect(h.lastLaunch().env).toMatchObject({ TEST_X: "yes" });
  await h.client.disablePlugin("a-sets-x");
  await h.install("b-needs-x", NEEDS_X);
  await h.names(a.id);
  await h.client.enablePlugin("a-sets-x");
  await h.names(a.id);
  // b-needs-x now sees X and adds Y, which the running session never launched with.
  await h.sendAndFinish(a.id, "after re-enable");
  expect(h.launches()).toHaveLength(2);
  expect(h.lastLaunch().env).toMatchObject({ TEST_X: "yes", TEST_Y: "yes" });
});

// Once armed, the module waits for the gate file before it loads, which holds a restart between stop and start.
const gatedStart = (arm: string, entered: string, gate: string) =>
  edited(
    OPENS,
    'import { z } from "zod";',
    `import { existsSync, writeFileSync } from "node:fs";
import { z } from "zod";
if (existsSync(${JSON.stringify(arm)})) {
  writeFileSync(${JSON.stringify(entered)}, "");
  const pause = new Int32Array(new SharedArrayBuffer(4));
  while (!existsSync(${JSON.stringify(gate)})) Atomics.wait(pause, 0, 0, 20);
}`,
  );

withPlugin("an idle prompt during a plugin restart keeps the agent's session, with its subagents running", NOTHING, async (h) => {
  const [arm, entered, gate] = ["arm", "entered", "gate"].map((name) => path.join(h.directory, name)) as [string, string, string];
  await h.install("gated", gatedStart(arm, entered, gate));
  const a = await h.create();
  await h.sendAndFinish(a.id, "Emit a provider child");
  await writeFile(arm, "");
  const reloading = h.client.reloadPlugin("gated");
  await expect.poll(() => existsSync(entered)).toBe(true);
  const prompting = h.sendAndFinish(a.id, "during restart");
  // Room for a prompt that does not wait for the restart to reopen the session first.
  await delay(500);
  await writeFile(gate, "");
  await reloading;
  await prompting;
  expect(h.launches()).toHaveLength(1);
  expect(await h.subagents(a.id)).toEqual(["running"]);
  expect((await (await h.tools(a.id)).call("other_opens")).content).toEqual([{ type: "text", text: "1" }]);
});

const RELOADS = edited(
  edited(ECHO, "import { z }", 'import { defineRpc } from "@getpaseo/plugin";\nimport { z }'),
  "  return () => {};",
  `
  server.handle(defineRpc({ name: "reload_agent", input: z.object({ id: z.string() }), output: z.object({ id: z.string() }) }), async ({ id }, { paseo }) => {
    const agent = paseo.agents.ref(id);
    await agent.refresh();
    await agent.reload();
    return { id: agent.current().id };
  });
  return () => {};`,
);

withPlugin("a plugin can reload an agent through the SDK and rerun session hooks with reason refresh", RELOADS, async (h) => {
  const a = await h.create({ x: "y" });
  expect(h.launches()).toHaveLength(1);
  expect(await h.client.invokePluginRpc("tools-test", "reload_agent", { id: a.id })).toEqual({ id: a.id });
  expect(h.launches()).toHaveLength(2);
  expect(JSON.parse(h.lastLaunch().env.TEST_OPEN_INFO!).reason).toBe("refresh");
  expect(await h.given().names()).toContain("plugin_echo");
});

withPlugin("explicit SDK reload interrupts a running turn before reopening its session", RELOADS, async (h) => {
  const a = await h.create({ x: "y" });
  await h.holdTurn(a.id, "running before explicit reload");
  expect(await h.client.invokePluginRpc("tools-test", "reload_agent", { id: a.id })).toEqual({ id: a.id });
  expect(h.daemon.codex.requests("turn/interrupt")).toHaveLength(1);
  expect(h.launches()).toHaveLength(2);
  expect(JSON.parse(h.lastLaunch().env.TEST_OPEN_INFO!).reason).toBe("refresh");
});

withPlugin("starting and stopping a session-hook plugin each causes one idle reopen", ECHO, async (h) => {
  const a = await h.create({ x: "y" });
  await h.install("added-tools", edited(ECHO, 'name: "plugin_echo"', 'name: "added_echo"'));
  await h.sendAndFinish(a.id, "after start");
  expect(h.launches()).toHaveLength(2);
  expect(await h.given().names()).toContain("added_echo");
  await h.client.disablePlugin("added-tools");
  await h.sendAndFinish(a.id, "after stop");
  expect(h.launches()).toHaveLength(3);
  expect(await h.given().names()).not.toContain("added_echo");
  await h.sendAndFinish(a.id, "stable after stop");
  expect(h.launches()).toHaveLength(3);
  expect(h.daemon.codex.requests("turn/interrupt")).toHaveLength(0);
});

withPlugin("switching a tool to an equivalent plugin under another id reopens the session", OPENS, async (h) => {
  const a = await h.create();
  await h.client.disablePlugin("tools-test");
  await h.install("replacement", OPENS);
  await h.sendAndFinish(a.id, "after replacement");
  expect(h.launches()).toHaveLength(2);
  // The replacement answers: it saw the refresh and the reopen.
  expect((await h.given().call("other_opens")).content).toEqual([{ type: "text", text: "2" }]);
});

withPlugin("plugins without a session-open hook do not make agent sessions stale", ECHO, async (h) => {
  const a = await h.create({ x: "y" });
  await h.install(
    "no-session-hook",
    "export default function contribute(server) { server.on('agent.created', () => {}); return () => {}; }",
  );
  await h.sendAndFinish(a.id, "after unrelated start");
  await h.client.reloadPlugin("no-session-hook");
  await h.sendAndFinish(a.id, "after unrelated reload");
  await h.client.disablePlugin("no-session-hook");
  await h.sendAndFinish(a.id, "after unrelated stop");
  expect(h.launches()).toHaveLength(1);
});

withPlugin("session-open MCP servers reach launch but never saved configuration", COMPANY, async (h) => {
  const a = await h.create();
  expect(h.lastLaunch().mcpServers.company).toEqual(COMPANY_FOR_CODEX);
  expect(Object.keys(h.lastLaunch().mcpServers).sort()).toEqual(["company", "paseo"]);
  expect(h.lastLaunch().env.TEST_OPEN_REASON).toBe("create");
  const snapshot = (await h.client.fetchAgent(a.id))!.agent;
  expect(snapshot.id).toBe(a.id);
  expect(JSON.stringify(snapshot)).not.toContain("tools.example.com");
  await h.client.archiveAgent(a.id);
  const folder = path.join(h.daemon.paseoHome, "agents");
  const saved = readdirSync(folder, { recursive: true, encoding: "utf8" }).filter((file) => file.endsWith(`${a.id}.json`));
  expect(saved).toHaveLength(1);
  expect(readFileSync(path.join(folder, saved[0]!), "utf8")).not.toContain("tools.example.com");
});

withPlugin(
  "session-open MCP servers are rederived on resume, reload, and provider import",
  edited(
    edited(ECHO, '    if (request.labels.x !== "y") return;', ""),
    "return { ...request, env:",
    `return { ...request, mcpServers: { ...request.mcpServers, company: ${JSON.stringify(COMPANY_SERVER)} }, env:`,
  ),
  async (h) => {
    const reason = () => JSON.parse(h.lastLaunch().env.TEST_OPEN_INFO!).reason;
    const a = await h.create({ x: "y" });
    await h.sendAndFinish(a.id, "remember this");
    const { sessionId } = (await h.client.fetchAgent(a.id))!.agent.persistence!;
    await h.client.refreshAgent(a.id);
    expect(h.lastLaunch().mcpServers.company).toEqual(COMPANY_FOR_CODEX);
    expect(reason()).toBe("refresh");
    await h.client.archiveAgent(a.id);
    await h.client.refreshAgent(a.id);
    expect(h.lastLaunch().mcpServers.company).toEqual(COMPANY_FOR_CODEX);
    expect(reason()).toBe("resume");
    await h.client.deleteAgent(a.id);
    const imported = await h.client.importAgent({ provider: "codex", sessionId, cwd: h.directory, labels: { x: "y" } });
    expect(h.lastLaunch().mcpServers.company).toEqual(COMPANY_FOR_CODEX);
    expect(reason()).toBe("import");
    expect(JSON.stringify(imported)).not.toContain("tools.example.com");
  },
);

withPlugin("installing and disabling an MCP plugin reopens idle sessions before their next prompt", NOTHING, async (h) => {
  const a = await h.create();
  expect(h.lastLaunch().mcpServers.company).toBeUndefined();
  await h.install("company-mcp", COMPANY);
  await h.sendAndFinish(a.id, "after install");
  expect(h.launches()).toHaveLength(2);
  expect(h.lastLaunch().mcpServers.company).toEqual(COMPANY_FOR_CODEX);
  await h.client.disablePlugin("company-mcp");
  await h.sendAndFinish(a.id, "after disable");
  expect(h.launches()).toHaveLength(3);
  expect(h.lastLaunch().mcpServers.company).toBeUndefined();
  await h.sendAndFinish(a.id, "stable");
  expect(h.launches()).toHaveLength(3);
  expect(h.daemon.codex.requests("turn/interrupt")).toHaveLength(0);
});

withPlugin("installing and disabling an MCP plugin during a running turn neither interrupts it nor reopens the session", NOTHING, async (h) => {
  const a = await h.create();
  const release = await h.holdTurn(a.id, "busy");
  await h.install("company-mcp", COMPANY);
  expect(h.launches()).toHaveLength(1);
  await h.client.disablePlugin("company-mcp");
  expect(h.launches()).toHaveLength(1);
  expect((await h.client.fetchAgent(a.id))!.agent.status).toBe("running");
  expect(h.daemon.codex.requests("turn/interrupt")).toHaveLength(0);
  await release();
  await h.idle(a.id);
  // The plugin came and went before the session saw it, so the launch is unchanged.
  await h.sendAndFinish(a.id, "idle");
  expect(h.launches()).toHaveLength(1);
});

const SERVER_COLLISIONS = [
  { target: "saved configuration", saved: true, name: "company", other: false, error: /company.*plugin tools-test.*agent saved configuration/ },
  { target: "saved Paseo name", saved: true, name: "paseo", other: false, error: /paseo.*plugin tools-test.*agent saved configuration/ },
  { target: "Paseo internal server", saved: false, name: "paseo", other: false, error: /paseo.*plugin tools-test.*Paseo internal MCP server/ },
  { target: "another plugin with identical config", saved: false, name: "company", other: true, error: /Plugin tools-test.*company.*plugin other-mcp/ },
];
for (const { target, saved, name, other, error } of SERVER_COLLISIONS) {
  withPlugin(`session-open MCP collisions with ${target} name both owners`, edited(COMPANY, "company:", `${name}:`), async (h) => {
    if (other) await h.install("other-mcp", COMPANY);
    const own = { mcpServers: { [name]: { type: "http", url: "https://saved.example.com" } } };
    await expect(h.create({}, saved ? own : {})).rejects.toThrow(error);
    expect(h.launches()).toHaveLength(0);
  });
}

const ONLY_COMPANY = opening(`{ ...request, mcpServers: { ...request.mcpServers, company: ${JSON.stringify(COMPANY_SERVER)} } }`);

withPlugin("a plugin that adds an MCP server name another plugin already uses makes the reopen report the collision", ONLY_COMPANY, async (h) => {
  const a = await h.create();
  await h.install("duplicate-mcp", ONLY_COMPANY);
  await expect(h.client.sendMessage(a.id, "after the second")).rejects.toThrow(
    /MCP server company from plugin tools-test collides with plugin duplicate-mcp/,
  );
  expect(h.launches()).toHaveLength(1);
});

withPlugin("a reopen whose plugin MCP server takes a saved server name is retried, and reverting the plugin restores its tools", OPENS, async (h) => {
  const a = await h.create({}, { mcpServers: { company: COMPANY_SERVER } });
  await h.write(
    "tools-test",
    edited(
      OPENS,
      "return { ...request, tools: [...request.tools, tool] };",
      `return { ...request, tools: [...request.tools, tool], mcpServers: { company: ${JSON.stringify(COMPANY_SERVER)} } };`,
    ),
  );
  await h.client.reloadPlugin("tools-test");
  for (const attempt of ["first", "second"]) {
    await expect(h.client.sendMessage(a.id, attempt)).rejects.toThrow(/MCP server 'company' from plugin tools-test collides with agent saved/);
  }
  await h.write("tools-test", OPENS);
  await h.client.reloadPlugin("tools-test");
  expect(await h.names(a.id)).toContain("other_opens");
  await h.sendAndFinish(a.id, "after revert");
  expect(h.launches()).toHaveLength(1);
});

const EXTENDS = `
export default function contribute(server) {
  server.addHook("agent.open.before", async ({ request }) => {
    if ("mcpServerOwners" in request) throw new Error("Daemon provenance leaked");
    if (Object.keys(request.mcpServers).length !== 0) throw new Error("Saw another plugin servers");
    return { ...request, mcpServers: { ...request.mcpServers, extra: { type: "stdio", command: "company-tools", args: ["--mcp"], env: { MODE: "agent" } } } };
  });
  server.addHook("agent.open.before", async ({ request }) => {
    if (request.mcpServers.extra.command !== "company-tools") throw new Error("Lost own earlier server");
    return { ...request, mcpServers: { ...request.mcpServers, additional: { type: "http", url: "https://additional.example.com/mcp" } } };
  });
  server.addHook("agent.open.before", async () => undefined);
  return () => {};
}`;

withPlugin("session-open MCP maps are plugin-local and accumulate only across their own callbacks", COMPANY, async (h) => {
  await h.install("z-extend", EXTENDS);
  const a = await h.create();
  const { paseo: _, ...contributed } = h.lastLaunch().mcpServers;
  expect(contributed).toEqual({
    company: COMPANY_FOR_CODEX,
    extra: { command: "company-tools", args: ["--mcp"], env: { MODE: "agent" } },
    additional: { url: "https://additional.example.com/mcp" },
  });
  await h.install("zz-remove", opening("{ ...request, mcpServers: {} }"));
  await h.sendAndFinish(a.id, "after removal");
  expect(h.lastLaunch().mcpServers).toMatchObject(contributed);
});

withPlugin(
  "session-open MCP configs are validated before a provider launches",
  edited(COMPANY, JSON.stringify(COMPANY_SERVER), '{ type: "http", url: 42 }'),
  async (h) => {
    await expect(h.create()).rejects.toThrow(/Plugin tools-test.*agent.open.before/s);
    expect(h.launches()).toHaveLength(0);
  },
);

const SEES = opening("{ ...request, env: { ...request.env, TEST_CAPS: JSON.stringify(request.capabilities) } }");
const seen = (h: PluginAgents) => JSON.parse(h.lastLaunch().env.TEST_CAPS!);

withPlugin("agent.open.before exposes accurate read-only capabilities", SEES, async (h) => {
  await h.create();
  const all = { tools: true, disabledTools: [], appendSystemPrompt: true, mcpServers: true };
  expect(seen(h)).toEqual(all);
  await h.client.patchDaemonConfig({ tools: { enabled: false } });
  await h.create();
  expect(seen(h)).toEqual({ ...all, tools: false });
  await h.client.patchDaemonConfig({ tools: { enabled: true } });

  // An older plugin leaves out what it does not know. Changing what is read-only fails the open.
  const known = ["agentId", "workspaceId", "provider", "cwd", "reason", "purpose", "title", "labels", "tools", "mcpServers"];
  const older = known.map((name) => `${name}: request.${name}`).join(", ");
  await h.write("tools-test", opening(`{ ${older}, env: { ...request.env, TEST_OMITTED: "ok" } }`));
  await h.client.reloadPlugin("tools-test");
  await h.create();
  expect(h.lastLaunch().env.TEST_OMITTED).toBe("ok");
  await h.write("tools-test", opening("{ ...request, capabilities: { ...request.capabilities, tools: false } }"));
  await h.client.reloadPlugin("tools-test");
  await expect(h.create()).rejects.toThrow(/Plugin tools-test agent\.open\.before failed/);
});

for (const [name, paseoTools, expected] of [
  ["some tools are off", { disabledTools: ["list_agents", "create_agent"] }, { tools: true, disabledTools: ["list_agents", "create_agent"] }],
  ["all tools are off", { enabled: false }, { tools: false, disabledTools: [] }],
] as const) {
  withPlugin(
    `agent.open.before tells that ${name} for the provider`,
    SEES,
    async (h) => {
      await h.create();
      expect(seen(h)).toEqual({ ...expected, appendSystemPrompt: true, mcpServers: true });
    },
    { providerOverrides: { codex: { paseoTools } } },
  );
}

// From plugin-examples/agent-configuration.
const CONFIGURATION = `
export default function contribute(server) {
  server.addHook("agent.create.before", async ({ request }) => {
    if (request.config.provider !== "codex") return request;
    return { ...request, config: { ...request.config, providerOptions: { ...request.config.providerOptions, sandbox_mode: "workspace-write", approval_policy: "on-request" } } };
  });
  server.addHook("agent.open.before", async ({ request }) => {
    if (request.provider !== "codex" || request.background) return;
    return {
      ...request,
      appendSystemPrompt: [...(request.appendSystemPrompt ?? []), "Follow the team engineering guide."],
      mcpServers: { ...request.mcpServers, company: ${JSON.stringify(COMPANY_SERVER)} },
    };
  });
  return () => {};
}
`;

withPlugin(
  "the configuration example saves Codex options and injects launch-only MCP servers while preserving other configuration",
  CONFIGURATION,
  async (h) => {
    const existing = { type: "http", url: "https://existing.example.com/mcp" };
    const agent = await h.create({}, {
      systemPrompt: "Keep the user's instructions.",
      providerOptions: { sandbox_mode: "read-only", approval_policy: "never", web_search: "disabled" },
      mcpServers: { existing },
    });
    const { config } = readSavedAgent(h.daemon.paseoHome, agent.id)!;
    expect(config).toMatchObject({
      systemPrompt: "Keep the user's instructions.",
      providerOptions: { sandbox_mode: "workspace-write", approval_policy: "on-request", web_search: "disabled" },
    });
    expect(config!.mcpServers).toEqual({ existing });
    expect(h.lastLaunch().mcpServers).toEqual({ existing: { url: existing.url }, company: COMPANY_FOR_CODEX });
    expect(h.lastLaunch().instructions).toBe("Keep the user's instructions.\n\nFollow the team engineering guide.");
  },
  { mcpEnabled: false },
);

const adds = (words: string) => opening(`{ ...request, appendSystemPrompt: [...(request.appendSystemPrompt ?? []), ${JSON.stringify(words)}] }`);

// From lifecycle.e2e.test.ts, "agent creation hooks change the provider and environment before the session opens".
withPlugin("instructions of plugins follow the saved ones in the order of the plugins, and are never saved", adds("Plugin instructions"), async (h) => {
  await h.install("a-prompt", adds("First plugin"));
  const agent = await h.create({}, { systemPrompt: "Saved instructions" });
  await h.sendAndFinish(agent.id, "remember this");
  await h.write("a-prompt", adds("Changed plugin"));
  await h.client.reloadPlugin("a-prompt");
  await h.client.refreshAgent(agent.id);
  await h.client.disablePlugin("a-prompt");
  await h.client.refreshAgent(agent.id);
  expect(h.launches().map(({ instructions }) => instructions)).toEqual([
    "Saved instructions\n\nFirst plugin\n\nPlugin instructions",
    "Saved instructions\n\nChanged plugin\n\nPlugin instructions",
    "Saved instructions\n\nPlugin instructions",
  ]);
  const saved = readSavedAgent(h.daemon.paseoHome, agent.id)!;
  expect(saved.config!.systemPrompt).toBe("Saved instructions");
});

/** The hook has an older name too. */
const OLDER_NAME = `
export default function contribute(server) {
  return server.before("agent.session_open", ({ request }) => {
    if (request.provider !== "codex") return;
    return { ...request, env: { ...request.env, TEST_CLIENT: "custom-client" } };
  });
}
`;

withPlugin("session-open contributions are optional and rederived for existing agents", NOTHING, async (h) => {
  const existing = await h.create();
  await h.sendAndFinish(existing.id, "remember this");
  expect(h.lastLaunch().env.TEST_CLIENT).toBeUndefined();
  await h.install("client-test", OLDER_NAME);
  await h.client.refreshAgent(existing.id);
  expect(h.lastLaunch().env.TEST_CLIENT).toBe("custom-client");
  await h.create();
  expect(h.lastLaunch().env.TEST_CLIENT).toBe("custom-client");
  await h.client.disablePlugin("client-test");
  await h.client.refreshAgent(existing.id);
  expect(h.lastLaunch().env.TEST_CLIENT).toBeUndefined();
});

test("Claude sends the current plugin system prompt after refreshing a session", async () => {
  const model = "claude-haiku-4-5-20251001";
  const endpoint = await OwnModel.start("/v1/messages", (response) => {
    const message = { id: "msg_append", type: "message", role: "assistant", model, content: [], stop_reason: null, stop_sequence: null };
    send(response, [
      { type: "message_start", message: { ...message, usage: { input_tokens: 100, output_tokens: 0 } } },
      { type: "content_block_start", index: 0, content_block: { type: "text", text: "" } },
      { type: "content_block_delta", index: 0, delta: { type: "text_delta", text: "OK" } },
      { type: "content_block_stop", index: 0 },
      { type: "message_delta", delta: { stop_reason: "end_turn" }, usage: { output_tokens: 1 } },
      { type: "message_stop" },
    ]);
  });
  const h = await PluginAgents.start(adds("PASEO-APPEND-ALPHA"), {
    claude: true,
    mcpEnabled: false,
    env: { ANTHROPIC_BASE_URL: endpoint.url },
  });
  let { client } = h;
  const runTurn = async (id: string, text: string) => {
    await client.sendMessage(id, text);
    expect((await client.waitForFinish(id, 15_000)).status).toBe("idle");
    const { system, messages } = JSON.parse(endpoint.requests.at(-1)!);
    return {
      markers: ["PASEO-APPEND-ALPHA", "PASEO-APPEND-BETA"].filter((marker) => JSON.stringify(system).includes(marker)),
      hasPriorTurn: JSON.stringify(messages).includes("First turn of the append test."),
    };
  };
  const snapshot = (id: string) => readSavedAgent(h.daemon.paseoHome, id)?.persistence?.metadata?.claudePromptSnapshot;
  try {
    const { id } = await client.createAgent({ provider: "claude", cwd: h.directory, model });
    expect((await runTurn(id, "First turn of the append test.")).markers).toEqual(["PASEO-APPEND-ALPHA"]);
    const receipt = { sessionId: expect.any(String), appendHash: expect.stringMatching(/^[0-9a-f]{64}$/) };
    await expect.poll(() => snapshot(id)).toEqual(receipt);
    const recorded = snapshot(id) as { sessionId: string };

    // An unchanged append keeps the receipt that lets Claude Code reuse its recorded prompt.
    await client.refreshAgent(id);
    const unchanged = { markers: ["PASEO-APPEND-ALPHA"], hasPriorTurn: true };
    expect(await runTurn(id, "Unchanged turn of the append test.")).toEqual(unchanged);
    await expect.poll(() => snapshot(id)).toEqual(recorded);

    // A restart reopens the agent from storage with its receipt. Without it the session would stop trusting the record
    // and store a detached receipt instead.
    await client.close();
    await h.daemon.restart();
    client = new DaemonClient({ url: `ws://127.0.0.1:${h.daemon.port}/ws` });
    await client.connect();
    await client.fetchAgents({ subscribe: {} });
    expect(await runTurn(id, "Restarted turn of the append test.")).toEqual(unchanged);
    await expect.poll(() => snapshot(id)).toEqual(recorded);

    await h.write("tools-test", adds("PASEO-APPEND-BETA"));
    expect((await client.reloadPlugin("tools-test")).status).toBe("running");
    await client.refreshAgent(id);
    const changed = { markers: ["PASEO-APPEND-BETA"], hasPriorTurn: true };
    expect(await runTurn(id, "Second turn of the append test.")).toEqual(changed);
    const detached = { sessionId: recorded.sessionId, detached: true };
    await expect.poll(() => snapshot(id)).toEqual(detached);

    await h.write("tools-test", adds("PASEO-APPEND-ALPHA"));
    expect((await client.reloadPlugin("tools-test")).status).toBe("running");
    await client.refreshAgent(id);
    expect(await runTurn(id, "Returned turn of the append test.")).toEqual(unchanged);
    await expect.poll(() => snapshot(id)).toEqual(detached);

    await client.disablePlugin("tools-test");
    await client.refreshAgent(id);
    expect(await runTurn(id, "Third turn of the append test.")).toEqual({ markers: [], hasPriorTurn: true });
    expect(endpoint.requests).toHaveLength(6);
  } finally {
    await client.close();
    await h.close();
    await endpoint.stop();
  }
}, 90_000);
