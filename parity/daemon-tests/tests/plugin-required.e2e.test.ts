// From Paseo 0.22.4, packages/server/src/server/plugins/required.e2e.test.ts. Paseo looks at what its daemon wants to do
// when a plugin fails that it must not work without. Here the daemon is a program, which has to end.
import { mkdir, readFile, writeFile } from "node:fs/promises";
import path from "node:path";
import { afterEach, beforeEach, expect, test } from "vitest";
import { createDaemonTestContext, type DaemonTestContext } from "../support/daemon-test-context.ts";
import { TestDaemon } from "../support/daemon-program.ts";
import { PLUGIN, PluginRepository, testFolder } from "../support/plugin-repository.ts";

const clean: (() => Promise<unknown>)[] = [];
let root: string;
beforeEach(async () => {
  root = await testFolder(clean);
});
afterEach(async () => {
  for (const undo of clean.splice(0).reverse()) await undo();
});

async function writePlugin(id: string, server: string): Promise<string> {
  const folder = path.join(root, id);
  await mkdir(folder, { recursive: true });
  await writeFile(path.join(folder, "paseo-plugin.json"), JSON.stringify({ id, requirements: { paseo: ">=0.8.0" } }));
  await writeFile(path.join(folder, "index.server.ts"), server);
  return folder;
}
const HEALTHY = `
import { defineRpc } from "@getpaseo/plugin";
import { z } from "zod";

const pingRpc = defineRpc({ name: "ping", input: z.object({}), output: z.object({ ok: z.boolean(), pid: z.number() }) });
const crashRpc = defineRpc({ name: "crash", input: z.object({}), output: z.object({ ok: z.boolean() }) });

export default function contribute(server) {
  server.handle(pingRpc, async () => ({ ok: true, pid: process.pid }));
  server.handle(crashRpc, async () => {
    setTimeout(() => process.exit(42), 20);
    return { ok: true };
  });
  return () => {};
}
`;
const failing = (why: string) => `export default function contribute() { throw new Error("${why}"); }`;
const required = (folder: string, enabled = true) => ({ source: "directory", path: folder, enabled, required: true });

async function start(plugins = {}, pluginsEnabled = true): Promise<DaemonTestContext> {
  const ctx = await createDaemonTestContext({ config: { pluginsEnabled, plugins } });
  clean.push(() => ctx.cleanup());
  return ctx;
}
/** What the daemon said when it did not start. */
const refusal = (plugins: object, pluginsEnabled = true) =>
  TestDaemon.start({ config: { pluginsEnabled, plugins } }).then(
    async (daemon) => {
      await daemon.close();
      return "It started";
    },
    (error: Error) => error.message,
  );
/** A daemon with a plugin that it needs. */
async function guarded(): Promise<DaemonTestContext & { folder: string }> {
  const ctx = await start();
  const folder = await writePlugin("guard", HEALTHY);
  await ctx.client.installDirectoryPlugin(folder);
  await ctx.client.setPluginRequired("guard", true);
  return { ...ctx, folder };
}
const stoppedBy = (why: string) =>
  `Required plugin \\"guard\\" stopped unexpectedly (${why}). Stopping daemon to fail closed. Fix the plugin, or clear the required flag with \\"paseo plugin unrequire guard --offline\\" or in config.json.`;

/** The daemon ends for good, and says why. */
async function expectEnd({ daemon }: DaemonTestContext, why: string): Promise<void> {
  expect(await daemon.ended()).toBe(1);
  const log = await readFile(path.join(daemon.paseoHome, "daemon.log"), "utf8");
  expect(log).toContain(stoppedBy(why));
  expect(log).not.toContain("Restarting worker");
}

test("the daemon does not start while plugins are off and it needs one", async () => {
  const folder = await writePlugin("guard", HEALTHY);
  const said = await refusal({ guard: required(folder) }, false);
  expect(said).toContain("with code 1");
  expect(said).toContain("Required plugin failed to start because plugins are disabled: guard. Enable plugins with");
  expect(said).not.toContain("Restarting worker");
});

test("the daemon does not start without a plugin that it needs, unless that one is off", async () => {
  const folder = await writePlugin("broken-guard", failing("missing sandbox binary"));
  const said = await refusal({ "broken-guard": required(folder) });
  expect(said).toContain("with code 1");
  expect(said).toMatch(/Required plugin failed to start: broken-guard.*missing sandbox binary/);
  expect(said).toContain("paseo plugin unrequire broken-guard --offline");
  expect(said).not.toContain("Restarting worker");
  const more = { "other-guard": required(await writePlugin("other-guard", failing("no"))), "broken-guard": required(folder) };
  expect(await refusal(more)).toMatch(/Required plugins failed to start: broken-guard \(.*\); other-guard \(.*unrequire <id> --offline/);
  await start({ "broken-guard": required(folder, false) }, false);
});

test("a plugin can only be needed while it runs, and then only its own commands change that", async () => {
  const { client, daemon } = await start();
  const guardDir = await writePlugin("guard", HEALTHY);
  const optionalDir = await writePlugin("optional", HEALTHY);
  await client.installDirectoryPlugin(guardDir);
  await client.installDirectoryPlugin(optionalDir);
  await client.invokePluginRpc("optional", "crash", {});
  await expect.poll(async () => (await client.listPlugins()).find((one) => one.id === "optional")?.status).toBe("failed");
  await expect(client.setPluginRequired("optional", true)).rejects.toThrow('Cannot mark failed plugin "optional" as required');
  const own = (folder: string, more = {}) => ({ source: "directory" as const, path: folder, enabled: true, ...more });
  await expect(
    client.patchDaemonConfig({ plugins: { guard: own(guardDir), optional: own(optionalDir, { required: true }) } }),
  ).rejects.toThrow('Cannot change required flag for plugin "optional" via daemon config patch');
  expect((await client.setPluginRequired("guard", true)).required).toBe(true);
  await expect(client.patchDaemonConfig({ plugins: { guard: own(guardDir), optional: own(optionalDir) } })).rejects.toThrow(
    'Cannot change required flag for plugin "guard" via daemon config patch',
  );
  await expect(client.patchDaemonConfig({ pluginsEnabled: false })).rejects.toThrow(
    "Cannot disable plugins while required plugins are enabled: guard",
  );
  // The one that runs stays if the new one cannot be compiled.
  const before = await client.invokePluginRpc("guard", "ping", {});
  await writeFile(path.join(guardDir, "index.server.ts"), "export default function ( { broken");
  await expect(client.reloadPlugin("guard")).rejects.toThrow();
  expect(await client.invokePluginRpc("guard", "ping", {})).toEqual(before);
  await writeFile(path.join(guardDir, "index.server.ts"), HEALTHY);
  expect(await client.reloadPlugin("guard")).toMatchObject({ required: true, status: "running" });
  expect(await client.disablePlugin("guard")).toMatchObject({ enabled: false, required: false });
  await expect(client.setPluginRequired("guard", true)).rejects.toThrow('Cannot mark disabled plugin "guard" as required');
  await client.enablePlugin("guard");
  await client.setPluginRequired("guard", true);
  expect((await client.setPluginRequired("guard", false)).required).toBe(false);
  // Now it may fail.
  await client.invokePluginRpc("guard", "crash", {});
  await expect.poll(async () => (await client.listPlugins()).find((one) => one.id === "guard")?.status).toBe("failed");
  expect(daemon.log()).not.toContain("fail closed");
});

test("the daemon ends when a plugin that it needs crashes, and does not start again", async () => {
  const ctx = await guarded();
  await ctx.client.invokePluginRpc("guard", "crash", {});
  await expectEnd(ctx, "Plugin process exited: guard");
});

test("the daemon ends when a plugin that it needs does not start again", async () => {
  const ctx = await guarded();
  await writeFile(path.join(ctx.folder, "index.server.ts"), failing("init failed after stop"));
  await ctx.client.reloadPlugin("guard").catch(() => undefined);
  await expectEnd(ctx, "init failed after stop");
});

test("a plugin that the daemon needs can be removed", async () => {
  const { client } = await guarded();
  await client.removePlugin("guard");
  expect(await client.listPlugins()).toEqual([]);
});

test("schedules do not dispatch before required plugins finish starting", async () => {
  const home = path.join(root, "home");
  const schedules = path.join(home, ".paseo", "schedules");
  const marker = path.join(root, "events.txt");
  await mkdir(schedules, { recursive: true });
  const now = new Date().toISOString();
  const schedule = {
    id: "sch_boot_order",
    name: "Boot order check",
    prompt: "run after plugins",
    cadence: { type: "every", everyMs: 1_500 },
    target: { type: "new-agent", config: { provider: "codex", cwd: root } },
    status: "active",
    createdAt: now,
    updatedAt: now,
    nextRunAt: new Date(Date.now() + 600).toISOString(),
    lastRunAt: null,
    pausedAt: null,
    expiresAt: null,
    maxRuns: 1,
    runs: [],
  };
  await writeFile(path.join(schedules, "sch_boot_order.json"), JSON.stringify(schedule));
  const slow = await writePlugin(
    "slow-guard",
    `
import { appendFileSync } from "node:fs";
const deadline = Date.now() + 1_000;
while (Date.now() < deadline) {}
const note = (event) => appendFileSync(${JSON.stringify(marker)}, event + "\\n");
export default function contribute(server) {
  note("plugin_ready");
  server.addHook("agent.create.before", async () => {
    note("hook_agent_create");
    throw new Error("test guard intercepted schedule launch");
  });
  return () => {};
}
`,
  );
  const plugins = { "slow-guard": required(slow) };
  const daemon = await TestDaemon.start({ paseoHomeRoot: home, config: { pluginsEnabled: true, plugins } });
  clean.push(() => daemon.close());
  const events = async () => (await readFile(marker, "utf8").catch(() => "")).split("\n").filter(Boolean);
  await expect.poll(events, { timeout: 15_000, interval: 100 }).toContain("hook_agent_create");
  expect((await events())[0]).toBe("plugin_ready");
});

test("turning on a plugin that runs changes nothing, and the daemon still needs it", async () => {
  const ctx = await guarded();
  const { client, daemon } = ctx;
  const before = await client.invokePluginRpc("guard", "ping", {});
  const enabled = await client.enablePlugin("guard");
  expect(enabled).toMatchObject({ id: "guard", enabled: true, required: true, status: "running" });
  expect(enabled.error).toBeUndefined();
  const saved = JSON.parse(await readFile(path.join(daemon.paseoHome, "config.json"), "utf8"));
  expect(saved.plugins.guard).toMatchObject({ enabled: true, required: true });
  expect(await client.invokePluginRpc("guard", "ping", {})).toEqual(before);
  await client.invokePluginRpc("guard", "crash", {});
  await expectEnd(ctx, "Plugin process exited: guard");
});

test("a new agent waits for a plugin that the daemon needs and that starts again", async () => {
  const { client } = await start();
  const slow = `
const deadline = Date.now() + 1_000;
while (Date.now() < deadline) {}
export default function contribute(server) {
  server.addHook("agent.create.before", async () => { throw new Error("not on my watch"); });
  return () => {};
}`;
  await client.installDirectoryPlugin(await writePlugin("guard", slow));
  await client.setPluginRequired("guard", true);
  const reloading = client.reloadPlugin("guard");
  // The old one is gone and the new one is not there yet.
  await expect.poll(async () => (await client.listPlugins())[0]!.status, { interval: 20 }).not.toBe("running");
  await expect(client.createAgent({ provider: "codex", cwd: root })).rejects.toThrow("not on my watch");
  expect(await reloading).toMatchObject({ status: "running" });
});

test("the daemon goes on with the old version if an update of a plugin that it needs does not start", async () => {
  const { client } = await start();
  const repository = await PluginRepository.create(path.join(root, "repository"));
  await client.installPluginSource({ source: repository.url });
  await client.setPluginRequired(PLUGIN, true);
  await repository.commit({ "index.server.ts": failing("not today") });
  const [found] = await client.previewPluginUpdates({ pluginId: PLUGIN });
  expect(await client.applyPluginUpdates([found!.proposal!])).toMatchObject([
    { outcome: "error", error: expect.stringContaining("not today") },
  ]);
  expect(await client.listPlugins()).toMatchObject([{ id: PLUGIN, required: true, status: "running" }]);
});
