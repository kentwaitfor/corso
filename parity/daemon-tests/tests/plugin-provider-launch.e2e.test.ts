// From Paseo 0.22.4, packages/server/src/server/agent/plugin-provider.test.ts and
// packages/server/src/server/plugins (index.test.ts, runtime.test.ts and lifecycle.e2e.test.ts): how a plugin's provider is registered, started, checked, listed and
// imported from.
// Changed: there the provider is an object in the test. Here it is a plugin, and the test is a client of the daemon.
import { chmod, mkdir, mkdtemp, realpath, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { expect, onTestFinished, test } from "vitest";
import { CAPABILITIES, emit, harness, PLUGIN_ID, PluginProvider, type HarnessOptions, type Handle } from "../support/plugin-provider.ts";
import type { TestDaemonOptions } from "../support/daemon-program.ts";

const ID = "plugin-direct";
const start = (options?: HarnessOptions, more?: TestDaemonOptions) => PluginProvider.start(ID, harness(options), more);

async function entry(plugin: PluginProvider, id = ID) {
  const { entries } = await plugin.client.getProvidersSnapshot({ cwd: plugin.workspace });
  return entries.find(({ provider }) => provider === id);
}

/** What the daemon thinks of the provider, after it looked. */
async function settled(plugin: PluginProvider, id = ID) {
  await expect.poll(async () => (await entry(plugin, id))?.status, { timeout: 20_000 }).not.toBe("loading");
  return (await entry(plugin, id))!;
}

async function program(folder: string, name: string): Promise<string> {
  await mkdir(folder, { recursive: true });
  const file = path.join(folder, name);
  await writeFile(file, "#!/bin/sh\necho 1.2.3\n");
  await chmod(file, 0o755);
  return file;
}

test("a plugin's catalog is offered, and a model's own thinking options win", async () => {
  const plugin = await start({
    handle: (input, emit) => {
      if (input.type !== "catalog") return false;
      const models = [
        { id: "shared", label: "Shared" },
        { id: "fast", label: "Fast", thinkingOptions: [{ id: "light", label: "Light" }], defaultThinkingOptionId: "light" },
        { id: "planner", label: "Planner", thinkingOptions: [] },
      ];
      const thinkingOptions = [{ id: "deep", label: "Deep" }];
      const defaults = { defaultModel: "shared", defaultMode: "build", defaultThinkingOption: "deep" };
      const modes = [{ id: "build", label: "Build" }];
      emit({ type: "catalog", requestId: input.requestId, catalog: { models, modes, thinkingOptions, ...defaults } });
      return true;
    },
  });

  const offer = await settled(plugin);

  expect(offer).toMatchObject({ status: "ready", label: "Plugin direct", defaultModeId: "build", modes: [{ id: "build" }] });
  const models = offer.models?.map(({ id, isDefault, thinkingOptions, defaultThinkingOptionId }) => [
    id,
    isDefault,
    thinkingOptions?.map((option) => option.id),
    defaultThinkingOptionId,
  ]);
  expect(models).toEqual([
    ["shared", true, ["deep"], "deep"],
    ["fast", false, ["light"], "light"],
    ["planner", false, [], undefined],
  ]);
});

test("a catalog that failed once is there at the next try", async () => {
  const plugin = await PluginProvider.start(ID, (root) =>
    harness({
      memory: { repaired: path.join(root, "repaired") },
      handle: (input, emit, memory) => {
        if (input.type !== "catalog" || process.getBuiltinModule("node:fs").existsSync(memory.repaired)) return false;
        emit({ type: "request.failed", requestId: input.requestId, error: { message: "Provider request failed" } });
        return true;
      },
    })(root),
  );
  expect(await settled(plugin)).toMatchObject({ status: "error", error: expect.stringContaining("Provider request failed") });

  await writeFile(path.join(plugin.root, "repaired"), "");
  await plugin.client.refreshProvidersSnapshot({ cwd: plugin.workspace, providers: [ID] });

  await expect.poll(async () => (await entry(plugin))?.status, { timeout: 20_000 }).toBe("ready");
});

test.each([
  { command: undefined, args: ["default"] },
  { command: ["append"], args: ["default", "extra"] },
])("the same launch for the check and the connection: $command", async ({ command, args }) => {
  const env = { PLUGIN_SETTING: "custom", CLAUDECODE: "parent" };
  const override = { env, ...(command && { command: [process.execPath, "default", "extra"] }) };
  const plugin = await start(
    {
      registration: `command: [${JSON.stringify(process.execPath)}, "default"],
        async status(request) { note({ type: "status", launch: request.launch }); return { available: true }; }`,
    },
    { providerOverrides: { [ID]: override } },
  );
  await settled(plugin);

  const launches = [...plugin.inputs("status"), ...plugin.inputs("connect")].map(({ launch }) => launch);
  expect(launches.length).toBeGreaterThanOrEqual(2);
  for (const launch of launches) {
    expect(launch).toMatchObject({ command: process.execPath, args, env: { PLUGIN_SETTING: "custom" } });
    expect((launch as { env: object }).env).not.toHaveProperty("CLAUDECODE");
    expect((launch as { env: object }).env).not.toHaveProperty("PASEO_NODE_ENV");
  }
});

test("a missing program makes the provider unavailable, without a connection", async () => {
  const plugin = await start({ registration: `command: ["missing-provider-program"]` });

  expect(await settled(plugin)).toMatchObject({ status: "unavailable" });
  const rows = (await plugin.client.getProviderDiagnostic(ID)).diagnostic.split("\n");

  expect(rows[0]).toBe("Plugin direct");
  expect(rows).toContain("  Configured command: missing-provider-program");
  expect(rows).toContain("  PATH matches: none");
  expect(rows).toContain("  Error: missing-provider-program not found on PATH");
  expect(plugin.inputs()).toEqual([]);
});

test("the user's PATH for the provider decides where its program is", async () => {
  const plugin = await start(
    { registration: `command: ["node"]` },
    { providerOverrides: { [ID]: { env: { PATH: "/nonexistent-bin" } } } },
  );
  expect(await settled(plugin)).toMatchObject({ status: "unavailable" });
  const rows = (await plugin.client.getProviderDiagnostic(ID)).diagnostic.split("\n");
  expect(rows).toContain("  Daemon PATH: /nonexistent-bin");
  expect(rows).toContain("  Error: node not found on PATH");
});

test("a program in the home folder's .local/bin is found, unless the user gave the provider a PATH", async () => {
  const home = await realpath(await mkdtemp(path.join(tmpdir(), "plugin-home-")));
  onTestFinished(() => rm(home, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 }));
  const file = await program(path.join(home, ".local", "bin"), "local-bin-cli");
  const registration = `command: ["local-bin-cli"]`;

  const plugin = await start({ registration }, { paseoHomeRoot: home });
  await settled(plugin);
  const { diagnostic } = await plugin.client.getProviderDiagnostic(ID);
  expect(diagnostic.split("\n")).toContain(`  Resolved path: ${file}`);

  const env = { PATH: "/nonexistent-bin", HOME: home };
  const other = await start({ registration }, { providerOverrides: { [ID]: { env } } });
  expect(await settled(other)).toMatchObject({ status: "unavailable" });
});

test("the diagnostic has the launch and the provider's own rows", async () => {
  const plugin = await start({
    registration: `command: [${JSON.stringify(process.execPath)}, "agent"],
      async status() { return { available: true, diagnostic: "Sign-in: work account\\nPlan: Pro" }; }`,
  });
  const { diagnostic } = await plugin.client.getProviderDiagnostic(ID);
  const rows = diagnostic.split("\n");
  expect(rows[0]).toBe("Plugin direct");
  for (const row of [
    "  Command source: default",
    `  Configured command: ${process.execPath} agent`,
    `  Resolved path: ${process.execPath}`,
    "  Sign-in: work account",
    "  Plan: Pro",
  ]) {
    expect(rows).toContain(row);
  }
});

test("a provider without a program has only its own rows", async () => {
  const plugin = await start();
  const { diagnostic } = await plugin.client.getProviderDiagnostic(ID);
  expect(diagnostic.split("\n")[0]).toBe("Plugin direct");
  expect(diagnostic).not.toContain("Configured command");
});

test("a provider that needs settings is there only once it has some", async () => {
  const registration = `requiresConfiguration: true, async status() { note({ type: "status" }); return { available: true }; }`;
  const plugin = await start({ registration });
  expect(await entry(plugin)).toBeUndefined();
  expect(plugin.inputs()).toEqual([]);

  await plugin.client.patchDaemonConfig({ providers: { [ID]: { enabled: true } } });

  await expect.poll(async () => (await entry(plugin))?.status, { timeout: 20_000 }).toBe("ready");
});

const LAUNCH_WRAP = `server.addHook("agent.open.before", async ({ request }) => ({ ...request, wrap: ["/usr/bin/env", "--", "a b"] }));`;

test("a launch wrap needs a provider that declares it, and a connection that has it", async () => {
  const none = await start({ hooks: LAUNCH_WRAP });
  await expect(none.create()).rejects.toThrow();
  expect(none.inputs("session.open")).toEqual([]);

  const declares = await start({ hooks: LAUNCH_WRAP, registration: "launchWrap: true" });
  await expect(declares.create()).rejects.toThrow("session.launch_wrap");
  expect(declares.inputs("session.open")).toEqual([]);

  const capabilities = [...CAPABILITIES, "session.launch_wrap"];
  const wraps = await start({ hooks: LAUNCH_WRAP, registration: "launchWrap: true", capabilities });
  await wraps.create();
  expect(wraps.inputs("session.open")).toMatchObject([{ config: { wrap: ["/usr/bin/env", "--", "a b"] } }]);
});

test("providers are there only while their plugin runs", async () => {
  const plugin = await start();
  expect(await entry(plugin)).toBeDefined();
  await plugin.client.disablePlugin(PLUGIN_ID);
  await expect.poll(() => entry(plugin)).toBeUndefined();
  await plugin.client.enablePlugin(PLUGIN_ID);
  await expect.poll(() => entry(plugin)).toBeDefined();
});

/** Adds one more plugin whose only content is the start of its program. */
async function install(plugin: PluginProvider, id: string, contribute: string) {
  const folder = path.join(plugin.root, id);
  await mkdir(folder);
  await writeFile(path.join(folder, "paseo-plugin.json"), JSON.stringify({ id, requirements: { paseo: ">=0.22.0" } }));
  await writeFile(path.join(folder, "index.server.ts"), `export default function contribute(server) { ${contribute} return () => {}; }`);
  await writeFile(path.join(folder, "icon.svg"), '<svg viewBox="0 0 24 24"><path d="M4 4h16v16H4z" /></svg>');
  await plugin.client.installDirectoryPlugin(folder).catch(() => undefined);
  return (await plugin.client.listPlugins()).find((one) => one.id === id);
}

test("a plugin's icon, its link, and an id that another plugin has", async () => {
  const plugin = await start();
  const connect = `async connect() { throw new Error("not opened by this test"); }`;
  const one = (id: string, more = "") => `server.registerProvider({ id: "${id}", label: "Other", ${more} ${connect} });`;

  expect(await install(plugin, "with-icon", one("icon-agent", 'icon: "icon.svg",'))).toMatchObject({ status: "running" });
  expect(await entry(plugin, "icon-agent")).toMatchObject({
    iconSvg: '<svg viewBox="0 0 24 24"><path d="M4 4h16v16H4z" /></svg>',
  });
  expect(await install(plugin, "bad-link", one("link-agent", 'docsUrl: "file:///etc/passwd",'))).toMatchObject({
    status: "failed",
    error: "Plugin provider link-agent docsUrl must be an http(s) URL",
  });
  expect(await install(plugin, "same-id", one(ID))).toMatchObject({
    status: "failed",
    error: `Plugin same-id cannot register provider ID "${ID}" twice`,
  });
  expect(await entry(plugin)).toMatchObject({ label: "Plugin direct" });
});

const LISTS: Handle = (input, emit, memory) => {
  const { requestId, sessionId } = input;
  if (input.type === "sessions") {
    const persistence = { version: 1, data: { token: "native-1" } };
    const session = { persistence, cwd: memory.cwd, title: "Listed session", updatedAt: "2026-04-01T00:00:00.000Z" };
    emit({ type: "sessions", requestId, sessions: [session] });
    return true;
  }
  if (input.type !== "session.open" || input.history !== "replay") return false;
  const { persistence } = input;
  const { capabilities } = memory;
  emit({ type: "session.opened", requestId, sessionId, capabilities, restoration: "core", persistence, cwd: input.config.cwd });
  const say = (item: object) => emit({ type: "timeline.item", sessionId, item });
  say({ type: "user_message", id: "user-1", text: "go" });
  say({ type: "assistant_message", id: "answer-1", text: "Done" });
  const metrics = [{ label: "Model", value: "plugin-model" }];
  emit({ type: "session.turn", sessionId, turnId: "old", state: "completed", metrics });
  emit({ type: "session.metrics", sessionId, metrics: [{ label: "Cost", value: "$1.23" }] });
  emit({ type: "session.ready", requestId, sessionId });
  return true;
};

test("sessions of a plugin's provider are listed and imported with their history and metrics", async () => {
  const capabilities = [...CAPABILITIES, "session.list", "session.metrics"];
  const plugin = await PluginProvider.start(ID, (root) =>
    harness({ capabilities, handle: LISTS, memory: { capabilities, cwd: path.join(root, "workspace") } })(root),
  );

  const { entries } = await plugin.client.fetchRecentProviderSessions({ cwd: plugin.workspace, providers: [ID] });
  expect(entries).toMatchObject([{ providerId: ID, cwd: plugin.workspace, title: "Listed session" }]);
  const { providerHandleId } = entries[0]!;
  const agent = await plugin.client.importAgent({ providerId: ID, providerHandleId, cwd: plugin.workspace });

  expect(await plugin.messages(agent.id)).toEqual(["go", "Done"]);
  const { entries: rows } = await plugin.client.fetchAgentTimeline(agent.id, { direction: "tail", limit: 0, projection: "canonical" });
  expect(rows.at(-1)).toMatchObject({ turnMetrics: [{ label: "Model", value: "plugin-model" }] });
  expect((await plugin.agent(agent.id)).sessionMetrics).toEqual([{ label: "Cost", value: "$1.23" }]);
});

test("listing asks a provider only if it is available and can list", async () => {
  const cannot = await start();
  expect((await cannot.client.fetchRecentProviderSessions({ providers: [ID] })).entries).toEqual([]);
  expect(cannot.inputs("sessions")).toEqual([]);

  const capabilities = [...CAPABILITIES, "session.list"];
  const away = await start({
    capabilities,
    registration: `async status() { return { available: false, diagnostic: "Sign in first" }; }`,
  });
  expect((await away.client.fetchRecentProviderSessions({ providers: [ID] })).entries).toEqual([]);
  expect(away.inputs()).toEqual([]);
});

test("a check that throws is the error of the listing", async () => {
  const plugin = await start({
    capabilities: [...CAPABILITIES, "session.list"],
    registration: `async status() { throw new Error("Plugin check broke"); }`,
  });
  const listed = await plugin.client.fetchRecentProviderSessions({ providers: [ID] });
  expect(listed.entries).toEqual([]);
  expect(listed.providerErrors).toMatchObject([{ provider: ID, message: expect.stringContaining("Plugin check broke") }]);
});

const GRANTS = { preapproved: [{ kind: "mcp" as const, server: "hub", tool: "reply" }] };

test.each([
  { capabilities: CAPABILITIES, told: undefined },
  { capabilities: [...CAPABILITIES, "permission.tool_policy"], told: GRANTS },
])("a plugin is told only the MCP tools that are allowed, if it wants to know: $told", async ({ capabilities, told }) => {
  const plugin = await start({ capabilities });
  await plugin.create({
    mcpServers: { hub: { type: "http", url: "http://127.0.0.1:9/mcp" } },
    toolPolicy: { preapproved: [...GRANTS.preapproved, { kind: "tool", name: "Bash" }], unmatched: "deny" },
  });
  const [opened] = plugin.inputs("session.open");
  expect((opened as { config: { toolPolicy?: object } }).config.toolPolicy).toEqual(told);
});

test("events of a kind that the daemon does not know are dropped, and the connection stays", async () => {
  const plugin = await start();
  const agent = await plugin.create();
  expect(await plugin.say(agent.id, emit({ type: "invented.event", more: 1 }))).toBe("idle");
  expect(await plugin.say(agent.id, "still there?")).toBe("idle");
  expect((await plugin.messages(agent.id)).at(-1)).toBe("Hello");
});

test("a provider that answers with a version nobody offered is closed", async () => {
  const plugin = await start({
    registration: `async connect() {
      return { version: 2, capabilities: [], async send() {}, onEvent() { return () => {}; }, async close() { note({ type: "close" }); } };
    }`,
  });
  await expect(plugin.create()).rejects.toThrow();
  await expect.poll(() => plugin.inputs("close").length).toBeGreaterThan(0);
  expect(plugin.inputs("session.open")).toEqual([]);
});

test("a connection that is there only when the plugin stops is closed again", async () => {
  const plugin = await start({
    registration: `async connect() {
      note({ type: "connecting" });
      await new Promise((resolve) => setTimeout(resolve, 500));
      return { version: 1, capabilities: [], async send() {}, onEvent() { return () => {}; }, async close() { note({ type: "close" }); } };
    }`,
  });
  const created = plugin.create().catch((error: Error) => error);
  await expect.poll(() => plugin.inputs("connecting").length).toBeGreaterThan(0);

  await plugin.client.disablePlugin(PLUGIN_ID);

  expect(await created).toBeInstanceOf(Error);
  await expect.poll(() => plugin.inputs("close").length).toBeGreaterThan(0);
});

test("reloading a plugin waits for its provider's slow close and its own cleanup", async () => {
  const release = (root: string) => path.join(root, "close-release");
  const plugin = await PluginProvider.start(ID, (root) => {
    const source = harness()(root);
    const slow = `async close() {
      note({ type: "close" });
      while (!existsSync(${JSON.stringify(release(root))})) await new Promise((resolve) => setTimeout(resolve, 10));
      console.log("provider close completed");
    },`;
    const changed = source
      .replace("import { appendFileSync }", "import { appendFileSync, existsSync }")
      .replace('async close() { note({ type: "close" }); },', slow)
      .replace("return () => {};\n}", 'return () => { note({ type: "cleanup" }); console.log("plugin cleanup completed"); };\n}');
    expect(changed).toContain("close-release");
    expect(changed).toContain("cleanup completed");
    return changed;
  });
  const agent = await plugin.create();
  const turn = plugin.client.sendMessage(agent.id, "Say hello").catch(() => undefined);

  const reload = plugin.client.reloadPlugin(PLUGIN_ID);
  await expect.poll(() => plugin.inputs("close").length, { timeout: 20_000 }).toBe(1);
  await expect.poll(() => plugin.inputs("cleanup").length, { timeout: 20_000 }).toBe(1);
  await writeFile(release(plugin.root), "release");

  expect((await reload).status).toBe("running");
  const messages = (await plugin.client.getPluginLogs(PLUGIN_ID)).map(({ message }) => message);
  expect(messages.join("\n")).not.toContain("CHANNEL_CLOSED");
  expect(messages.filter((message) => message === "plugin cleanup completed")).toHaveLength(1);
  expect(messages.filter((message) => message === "provider close completed")).toHaveLength(1);
  await turn;
});
