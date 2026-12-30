// From Paseo 0.22.4, packages/server/src/server/plugins: what a plugin hears from the daemon and what stays when a
// connection or the daemon starts again. The tests are from plugin-paseo-api.e2e.test.ts, connection-demand.e2e.test.ts,
// lifecycle.e2e.test.ts and agent-configuration.e2e.test.ts.
// Changed: the daemon is a program, and the agents are those of the stand-in for `codex`.
import { EventEmitter, once } from "node:events";
import { mkdtemp, readFile, realpath, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { createPaseoApi } from "@getpaseo/client";
import { afterEach, expect, test } from "vitest";
import { z } from "zod";
import { DaemonClient } from "../support/daemon-client.ts";
import { TestDaemon } from "../support/daemon-program.ts";

const roots: string[] = [];
afterEach(async () => {
  await Promise.all(roots.splice(0).map((root) => rm(root, { recursive: true, force: true })));
});

async function folder(name: string): Promise<string> {
  const root = await realpath(await mkdtemp(path.join(tmpdir(), `paseo-${name}-`)));
  roots.push(root);
  return root;
}
async function plugin(id: string, server: string): Promise<string> {
  const directory = await folder(id);
  await writeFile(path.join(directory, "paseo-plugin.json"), JSON.stringify({ id, requirements: { paseo: ">=0.14.0" } }));
  await writeFile(path.join(directory, "index.server.ts"), server);
  return directory;
}

test("an RPC-only plugin receives no agent, project or provider data", async () => {
  const directory = await plugin(
    "quiet",
    `
import { defineRpc } from "@getpaseo/plugin";
import { z } from "zod";
export default function contribute(server) {
  const counts = {};
  const observe = message => {
    if (message.type !== "paseo_frame" || typeof message.data !== "string") return;
    const frame = JSON.parse(message.data);
    const type = frame.message?.type;
    if (type) counts[type] = (counts[type] ?? 0) + 1;
  };
  process.on("message", observe);
  server.handle(defineRpc({name:"counts", input:z.object({}), output:z.record(z.string(),z.number())}), () => counts);
  return () => process.off("message", observe);
}`,
  );
  const daemon = await TestDaemon.start();
  const client = new DaemonClient({ url: daemon.url });
  const idle = new DaemonClient({ url: daemon.url });
  const legacy = new DaemonClient({
    url: daemon.url,
    capabilities: {
      owned_subscriptions: false,
      selective_agent_timeline: false,
      explicit_event_subscriptions: false,
      provider_snapshot_references: false,
    },
  });
  const legacyTypes: string[] = [];
  legacy.subscribeRawMessages((message) => legacyTypes.push(message.type));
  const idleTypes: string[] = [];
  idle.subscribeRawMessages((message) => idleTypes.push(message.type));
  try {
    await client.connect();
    await idle.connect();
    await legacy.connect();
    await client.patchDaemonConfig({ pluginsEnabled: true });
    await client.installDirectoryPlugin(directory);
    const agent = await client.createAgent({ provider: "codex", cwd: directory });
    const api = createPaseoApi(client);
    const received: string[] = [];
    const release = api.agents.ref(agent.id).timeline.subscribe((event) => received.push(event.event.type));
    await release.ready;
    await client.sendMessage(agent.id, "Say hello");
    await client.waitForFinish(agent.id);
    await expect.poll(() => received).toContain("timeline");
    await client.refreshProvidersSnapshot({ cwd: directory });
    // The first message says what the daemon is. It can come before the plugin counts.
    const { status: _, ...others } = (await client.invokePluginRpc("quiet", "counts", {})) as Record<string, number>;
    expect(others).toEqual({});
    await legacy.getDaemonConfig();
    expect(legacyTypes).toEqual(expect.arrayContaining(["project.update", "providers_snapshot_update", "agent_stream"]));
    expect(idleTypes.filter((type) => type !== "status")).toEqual([]);
    release();
    await client.getDaemonConfig();
    const deliveredBeforeRelease = received.length;
    await client.sendMessage(agent.id, "Say hello again");
    await client.waitForFinish(agent.id);
    await client.getDaemonConfig();
    expect(received).toHaveLength(deliveredBeforeRelease);
  } finally {
    await legacy.close();
    await idle.close();
    await client.close();
    await daemon.close();
  }
}, 60_000);

test("metadata set at creation and through setMetadata survives a daemon restart", async () => {
  const cwd = await folder("metadata-cwd");
  // Returns an explicit object without `metadata`, as a plugin written before metadata existed.
  const directory = await plugin(
    "metadata-restart",
    `
export default function contribute(server) {
  server.addHook("agent.open.before", async ({ request }) => {
    console.log(JSON.stringify({ hook: "agent.open.before", metadata: request.metadata }));
    const { metadata, ...old } = request;
    return { ...old, env: { ...old.env, HOOK_OPEN: "opened" } };
  });
  return () => {};
}`,
  );
  const daemon = await TestDaemon.start();
  const client = new DaemonClient({ url: daemon.url });
  const after = new DaemonClient({ url: daemon.url });
  try {
    await client.connect();
    await client.fetchAgents({ subscribe: {} });
    await client.patchDaemonConfig({ pluginsEnabled: true });
    await client.installDirectoryPlugin(directory);
    const { workspace } = await client.createWorkspace({
      source: { kind: "directory", path: cwd },
      metadata: { "a.workspace": 1, "b.workspace": "to remove" },
    });
    const workspaceId = workspace!.id;
    const { id: agentId } = await client.createAgent({
      provider: "codex",
      cwd,
      workspaceId,
      metadata: { "a.agent": { nested: [1, 2] }, "b.agent": "to remove" },
    });
    const api = createPaseoApi(client);
    await api.agents.ref(agentId).setMetadata({ "b.agent": null, "c.agent": true });
    await api.workspaces.ref(workspaceId).setMetadata({ "b.workspace": null, "c.workspace": [] });
    const metadata = { "a.agent": { nested: [1, 2] }, "c.agent": true };
    expect((await client.fetchAgent({ agentId }))?.agent.metadata).toEqual(metadata);
    await api.dispose();
    await client.close();

    await daemon.restart();
    await after.connect();
    expect((await after.fetchAgent({ agentId }))?.agent.metadata).toEqual(metadata);
    const { entries } = await after.fetchWorkspaces({});
    expect(entries.find((entry) => entry.id === workspaceId)?.metadata).toEqual({ "a.workspace": 1, "c.workspace": [] });
    await after.fetchAgents({ subscribe: {} });
    // The plugin hears of it when the agent opens again.
    await after.sendMessage(agentId, "Hello again");
    await after.waitForFinish(agentId);
    const heard = async () =>
      (await after.getPluginLogs("metadata-restart")).flatMap(({ message }) => (message.startsWith("{") ? [JSON.parse(message)] : []));
    await expect.poll(heard).toContainEqual({ hook: "agent.open.before", metadata });
    expect((await after.fetchAgent({ agentId }))?.agent.metadata).toEqual(metadata);
  } finally {
    await client.close();
    await after.close();
    await daemon.close();
  }
}, 60_000);

test("a create hook reads launch-wrap support for a plugin provider that never connected", async () => {
  // connect() always fails, so nothing negotiated over a connection can reach the snapshot.
  const directory = await plugin(
    "launch-wrap-snapshot",
    `import { runAcpProvider } from "@getpaseo/plugin/server/acp";
let connects = 0;
export default function contribute(server) {
  const acp = runAcpProvider({ id: "wrap-acp", label: "Wrap ACP", command: [process.execPath, "--version"] });
  server.registerProvider({ ...acp, connect() { connects += 1; throw new Error("not connected in this test"); } });
  return server.before("agent.create", async ({ request }, { paseo }) => {
    const snapshot = await paseo.providers.snapshot();
    const entry = snapshot.entries.find((candidate) => candidate.provider === "wrap-acp");
    return { ...request, metadata: { ...request.metadata, launchWrapProbe: { launchWrap: entry?.launchWrap ?? null, status: entry?.status ?? null, connects } } };
  });
}`,
  );
  const daemon = await TestDaemon.start({ mcpEnabled: false });
  const client = new DaemonClient({ url: daemon.url });
  try {
    await client.connect();
    await client.fetchAgents({ subscribe: {} });
    await client.patchDaemonConfig({ pluginsEnabled: true });
    await client.installDirectoryPlugin(directory);
    const agent = await client.createAgent({ provider: "codex", cwd: directory });
    const metadata = (await client.fetchAgent({ agentId: agent.id }))?.agent.metadata;
    expect(metadata?.launchWrapProbe).toMatchObject({ launchWrap: true, connects: 0 });
  } finally {
    await client.close();
    await daemon.close();
  }
}, 60_000);

test("daemon config reload enables and disables configured plugins without restarting", async () => {
  const pluginDirectory = await mkdtemp(path.join(tmpdir(), "paseo-reload-plugin-"));
  const paseoHomeRoot = await mkdtemp(path.join(tmpdir(), "paseo-reload-home-"));
  roots.push(pluginDirectory, paseoHomeRoot);
  await writeFile(
    path.join(pluginDirectory, "paseo-plugin.json"),
    JSON.stringify({
      id: "reloadable-plugin",
      requirements: { paseo: ">=0.8.0" },
    }),
  );
  await writeFile(
    path.join(pluginDirectory, "index.server.ts"),
    `export default function contribute(server: unknown) {
  void server;
  return () => undefined;
    }`,
  );

  const plugins = {
    "reloadable-plugin": { source: "directory" as const, path: pluginDirectory, enabled: true },
  };
  const daemon = await TestDaemon.start({ paseoHomeRoot, config: { pluginsEnabled: false, plugins } });
  const client = new DaemonClient({
    url: `ws://127.0.0.1:${daemon.port}/ws`,
    appVersion: "0.4.0",
  });
  const configPath = path.join(daemon.paseoHome, "config.json");
  const catalogChanges = new EventEmitter();

  async function setPluginsEnabled(enabled: boolean): Promise<void> {
    const config = JSON.parse(await readFile(configPath, "utf8"));
    await writeFile(
      configPath,
      `${JSON.stringify({ ...config, pluginsEnabled: enabled }, null, 2)}\n`,
    );
  }

  try {
    await client.connect();
    const catalog = client.observeEvents(["status.plugin_catalog_changed"]);
    catalog.subscribe({
      snapshot: () => undefined,
      update: (message) => {
        if (
          message.type === "status" &&
          message.payload.status === "plugin_catalog_changed" &&
          message.payload.pluginId === "reloadable-plugin"
        ) {
          catalogChanges.emit("changed");
        }
      },
    });
    await catalog.ready;
    await expect(client.listPlugins()).resolves.toEqual([
      expect.objectContaining({ id: "reloadable-plugin", status: "disabled" }),
    ]);

    const enabled = once(catalogChanges, "changed");
    await setPluginsEnabled(true);
    await expect(client.reloadDaemonConfig()).resolves.toMatchObject({
      requestId: expect.any(String),
      appliedPaths: expect.arrayContaining(["pluginsEnabled"]),
      restartRequiredPaths: [],
      overrideControlledPaths: [],
    });
    await enabled;
    expect((await client.listPlugins()).find(({ id }) => id === "reloadable-plugin")).toMatchObject(
      { enabled: true, status: "running" },
    );

    const disabled = once(catalogChanges, "changed");

    await setPluginsEnabled(false);
    await expect(client.reloadDaemonConfig()).resolves.toEqual({
      requestId: expect.any(String),
      appliedPaths: ["pluginsEnabled"],
      restartRequiredPaths: [],
      overrideControlledPaths: [],
    });
    await disabled;
    expect((await client.listPlugins()).find(({ id }) => id === "reloadable-plugin")).toMatchObject(
      { enabled: true, status: "disabled" },
    );
    await catalog.release();
  } finally {
    await client.close().catch(() => undefined);
    await daemon.close();
  }
}, 60_000);

const ReconnectingPluginStateSchema = z.object({
  snapshots: z.array(z.string()),
  names: z.array(z.string()),
});

async function readReconnectingPluginState(client: DaemonClient) {
  return ReconnectingPluginStateSchema.parse(
    await client.invokePluginRpc("reconnecting", "state", {}),
  );
}

test("plugin host APIs and observations recover after repeated daemon-side socket closes", async () => {
  const pluginDirectory = await mkdtemp(path.join(tmpdir(), "paseo-reconnecting-plugin-"));
  const workspaceDirectory = await mkdtemp(path.join(tmpdir(), "paseo-reconnecting-workspace-"));
  roots.push(pluginDirectory, workspaceDirectory);
  await writeFile(
    path.join(pluginDirectory, "paseo-plugin.json"),
    JSON.stringify({ id: "reconnecting", requirements: { paseo: ">=0.8.0" } }),
  );
  await writeFile(
    path.join(pluginDirectory, "index.server.ts"),
    `
import { defineRpc } from "@getpaseo/plugin";
import { type PluginServerContext } from "@getpaseo/plugin/server";
import { z } from "zod";

export default function contribute(server: PluginServerContext) {
  const snapshots: string[] = [];
  const names: string[] = [];
  const snapshotWaiters = new Map<number, (id: string) => void>();
  const nameWaiters = new Map<string, (name: string) => void>();
  let reconnected = Promise.resolve();
  let release: (() => Promise<void>) | undefined;
  server.handle(defineRpc({ name: "observe", input: z.object({}), output: z.string() }), async (_, { paseo }) => {
    const { subscription } = await paseo.workspaces.list({ subscribe: {} });
    subscription.subscribe({
      snapshot: (snapshot) => {
        const id = snapshot.subscriptionId!;
        snapshots.push(id);
        snapshotWaiters.get(snapshots.length)?.(id);
        snapshotWaiters.delete(snapshots.length);
      },
      update: (message) => {
        if (message.type === "workspace_update" && message.payload.kind === "upsert") {
          const name = message.payload.workspace.name;
          names.push(name);
          nameWaiters.get(name)?.(name);
          nameWaiters.delete(name);
        }
      },
    });
    release = () => subscription.release();
    return subscription.subscriptionId!;
  });
  server.handle(defineRpc({ name: "wait-snapshot", input: z.object({ count: z.number().int().positive() }), output: z.string() }), ({ count }) => {
    const id = snapshots[count - 1];
    return id ?? new Promise<string>((resolve) => snapshotWaiters.set(count, resolve));
  });
  server.handle(defineRpc({ name: "wait-name", input: z.object({ name: z.string() }), output: z.string() }), ({ name }) => {
    return names.includes(name) ? name : new Promise<string>((resolve) => nameWaiters.set(name, resolve));
  });
  server.handle(defineRpc({ name: "state", input: z.object({}), output: z.object({ snapshots: z.array(z.string()), names: z.array(z.string()) }) }), () => ({ snapshots, names }));
  server.handle(defineRpc({ name: "probe", input: z.object({}), output: z.object({ pid: z.number(), projectIds: z.array(z.string()) }) }), async (_, { paseo }) => {
    await reconnected;
    return { pid: process.pid, projectIds: (await paseo.projects.list()).projects.map((project) => project.projectId) };
  });
  server.handle(defineRpc({ name: "release", input: z.object({}), output: z.null() }), async () => {
    await release?.();
    return null;
  });
  server.handle(defineRpc({ name: "disconnect", input: z.object({}), output: z.null() }), () => new Promise((resolve) => {
    // Inject a protocol violation through real IPC. The real daemon closes the
    // active socket, and the worker's normal transport must observe that close.
    function closed(message: { type: string }) {
      if (message.type !== "paseo_close") return;
      process.off("message", closed);
      resolve(null);
    }
    process.on("message", closed);
    reconnected = new Promise<void>((connected) => {
      function ready(message: { type: string; data?: unknown }) {
        if (message.type !== "paseo_frame" || typeof message.data !== "string") return;
        const frame = JSON.parse(message.data);
        if (frame.type !== "session" || frame.message.type !== "status" || frame.message.payload.status !== "server_info") return;
        process.off("message", ready);
        connected();
      }
      process.on("message", ready);
    });
    process.send!({ type: "paseo_frame", isBinary: false, data: JSON.stringify({
      type: "hello", clientId: "plugin:reconnecting", clientType: "cli", protocolVersion: 1,
    }) });
  }));
  return async () => { await release?.(); };
}`,
  );
  const daemon = await TestDaemon.start();
  const client = new DaemonClient({ url: `ws://127.0.0.1:${daemon.port}/ws` });
  let projectId: string | undefined;
  try {
    await client.connect();
    const opened = await client.openProject(workspaceDirectory);
    if (!opened.workspace) throw new Error(opened.error ?? "Workspace did not open");
    projectId = opened.workspace.projectId ?? undefined;
    const workspaceId = opened.workspace.id;
    await client.patchDaemonConfig({ pluginsEnabled: true });
    await client.installDirectoryPlugin(pluginDirectory);
    const original = await client.invokePluginRpc("reconnecting", "probe", {});
    expect(original).toEqual({ pid: expect.any(Number), projectIds: [projectId] });
    const initialId = await client.invokePluginRpc("reconnecting", "observe", {});
    const app = await client.fetchWorkspaces({ subscribe: {} });
    const appUpdates = new EventEmitter();
    app.subscription.subscribe({
      snapshot: () => undefined,
      update: (message) => {
        if (message.type === "workspace_update" && message.payload.kind === "upsert") {
          appUpdates.emit(message.payload.workspace.name);
        }
      },
    });
    await client.setWorkspaceTitle(workspaceId, "Before disconnect");
    await expect(
      client.invokePluginRpc("reconnecting", "wait-name", { name: "Before disconnect" }),
    ).resolves.toBe("Before disconnect");
    const ids = [initialId];
    for (const name of ["First recovery", "Second recovery"]) {
      await client.invokePluginRpc("reconnecting", "disconnect", {});
      const id = await client.invokePluginRpc("reconnecting", "wait-snapshot", {
        count: ids.length + 1,
      });
      ids.push(id);
      expect((await readReconnectingPluginState(client)).snapshots).toEqual(ids);
      expect(new Set(ids).size).toBe(ids.length);
      expect(app.subscription.subscriptionId).toBe(app.subscriptionId);
      const appUpdate = once(appUpdates, name);
      await client.setWorkspaceTitle(workspaceId, name);
      await expect(client.invokePluginRpc("reconnecting", "wait-name", { name })).resolves.toBe(
        name,
      );
      await appUpdate;
      expect(await client.invokePluginRpc("reconnecting", "probe", {})).toEqual(original);
    }
    await client.invokePluginRpc("reconnecting", "release", {});
    const releasedState = await client.invokePluginRpc("reconnecting", "state", {});
    await client.invokePluginRpc("reconnecting", "disconnect", {});
    expect(await client.invokePluginRpc("reconnecting", "probe", {})).toEqual(original);
    const appUpdateAfterRelease = once(appUpdates, "After release");
    await client.setWorkspaceTitle(workspaceId, "After release");
    await appUpdateAfterRelease;
    await client.invokePluginRpc("reconnecting", "probe", {});
    expect(await client.invokePluginRpc("reconnecting", "state", {})).toEqual(releasedState);
    await app.subscription.release();
    // Removal while reconnect is scheduled must stop the child, not reload it.
    await client.invokePluginRpc("reconnecting", "disconnect", {});
    await client.removePlugin("reconnecting");
    expect(await client.listPlugins()).toEqual([]);
    await expect(client.invokePluginRpc("reconnecting", "probe", {})).rejects.toThrow(
      "Plugin is not available",
    );
  } finally {
    if (projectId) await client.removeProject(projectId);
    await client.close();
    await daemon.close();
  }
}, 60_000);
