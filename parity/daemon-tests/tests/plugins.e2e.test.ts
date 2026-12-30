// What clients see of plugins from folders. Paseo tests this inside its daemon, where no other program can take part.
import { mkdir, writeFile } from "node:fs/promises";
import path from "node:path";
import { afterEach, beforeEach, expect, test } from "vitest";
import { createDaemonTestContext, type DaemonTestContext } from "../support/daemon-test-context.ts";

const GOOD = `export default () => { console.log("Hello"); console.error("Careful"); return () => console.log("Bye"); };`;
let ctx: DaemonTestContext;

beforeEach(async () => {
  ctx = await createDaemonTestContext();
  await ctx.client.patchDaemonConfig({ pluginsEnabled: true });
});
afterEach(() => ctx.cleanup());

async function write(id: string, files: Record<string, string>, more = {}): Promise<string> {
  const folder = path.join(ctx.daemon.paseoHome, "own-plugins", id);
  await mkdir(folder, { recursive: true });
  const manifest = { id, name: "Mine", description: "Says hello", requirements: { paseo: ">=0.14.0" }, ...more };
  await writeFile(path.join(folder, "paseo-plugin.json"), JSON.stringify(manifest));
  for (const [name, text] of Object.entries(files)) await writeFile(path.join(folder, name), text);
  return folder;
}
const messages = async (id: string) => (await ctx.client.getPluginLogs(id)).map(({ stream, message }) => [stream, message]);
const own = async () => (await ctx.client.getPluginCatalog()).filter(({ id }) => id === "mine");

test("a plugin is listed with what it says about itself, and prints into its log", async () => {
  const folder = await write("mine", { "index.server.ts": GOOD });
  const plugin = await ctx.client.installDirectoryPlugin(folder);
  expect(plugin).toEqual({
    id: "mine",
    path: folder,
    enabled: true,
    required: false,
    status: "running",
    name: "Mine",
    description: "Says hello",
    installation: { identity: { kind: "directory", path: folder } },
  });
  expect(await ctx.client.listPlugins()).toEqual([plugin]);
  const { plugins } = (await ctx.client.getDaemonConfig()).config;
  expect(plugins).toEqual({ mine: { source: "directory", path: folder, enabled: true } });
  await ctx.client.disablePlugin("mine");
  const lines = await messages("mine");
  expect(lines.filter(([stream]) => stream === "stderr")).toEqual([["stderr", "Careful"]]);
  // The plugin's own output comes another way than the news that it is ready, so either can be first.
  const printed = lines.filter(([stream]) => stream === "stdout").map(([, text]) => text!);
  const isDaemons = (text: string) => text.startsWith("[paseo]");
  expect(printed.filter((text) => !isDaemons(text))).toEqual(["Hello", "Bye"]);
  expect(printed.filter(isDaemons)).toEqual([
    "[paseo] Loading plugin",
    "[paseo] Plugin ready",
    "[paseo] Stopping plugin",
    "[paseo] Plugin stopped",
  ]);
  await ctx.client.removePlugin("mine");
  await expect(messages("mine")).rejects.toThrow("Plugin is not configured: mine");
});

test("the app gets the code of a plugin, and is told when that changes", async () => {
  const told: unknown[] = [];
  ctx.client.on("status", ({ payload }) => {
    if (payload.status === "plugin_catalog_changed") told.push(payload.pluginId);
  });
  ctx.client.observeEvents(["status.plugin_catalog_changed"]);
  const folder = await write("mine", { "index.client.ts": "export default () => () => undefined;" });
  await ctx.client.installDirectoryPlugin(folder);
  await expect.poll(() => told).toContain("mine");
  const [first] = await own();
  expect(first).toMatchObject({ requirements: { paseo: ">=0.14.0" }, clientBundleHash: expect.stringMatching(/^[0-9a-f]{64}$/) });
  expect(first!.clientBundle).not.toBe("");
  await ctx.client.patchDaemonConfig({ pluginsEnabled: false });
  await expect.poll(own).toEqual([]);
  expect(await ctx.client.listPlugins()).toMatchObject([{ id: "mine", enabled: true, status: "disabled" }]);
});

test("a plugin that fails stays, with the reason", async () => {
  const folder = await write("mine", { "index.server.ts": `export default () => { throw new Error("Not today"); };` });
  await expect(ctx.client.installDirectoryPlugin(folder)).rejects.toThrow("Not today");
  expect(await ctx.client.listPlugins()).toMatchObject([{ id: "mine", status: "failed", error: "Not today" }]);
  expect((await messages("mine")).at(-1)).toEqual(["stderr", "[paseo] Plugin failed to load: Not today"]);
  await writeFile(path.join(folder, "index.server.ts"), `export default () => { setTimeout(() => process.exit(3), 200); return () => {}; };`);
  expect(await ctx.client.reloadPlugin("mine")).toMatchObject({ status: "running" });
  await expect.poll(async () => (await ctx.client.listPlugins())[0]).toMatchObject({
    status: "failed",
    error: "Plugin process exited: mine",
  });
});

test("wrong requests say what is wrong", async () => {
  const folder = await write("paseo", { "index.server.ts": GOOD });
  const install = (id?: string) => ctx.client.installDirectoryPlugin(folder, id);
  await expect(install()).rejects.toThrow('Plugin ID "paseo" is reserved for Paseo');
  await expect(install("goose-provider")).rejects.toThrow('Plugin ID "goose-provider" is reserved for a built-in plugin');
  await install("mine");
  await expect(install("mine")).rejects.toThrow('Plugin ID "mine" is already configured; choose another ID with --id');
  await ctx.client.disablePlugin("mine");
  await expect(ctx.client.reloadPlugin("mine")).rejects.toThrow("Plugin is disabled: mine");
  await expect(ctx.client.enablePlugin("none")).rejects.toThrow("Plugin is not configured: none");
  const required = { mine: { source: "directory" as const, path: folder, enabled: true, required: true } };
  await expect(ctx.client.patchDaemonConfig({ plugins: required })).rejects.toThrow("use plugin.set_required instead");
});
