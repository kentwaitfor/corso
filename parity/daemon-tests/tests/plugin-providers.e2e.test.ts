// From Paseo 0.22.4, packages/server/src/server/plugins/closed-provider-session.e2e.test.ts, and the parts of
// lifecycle.e2e.test.ts about plugins that are AI providers.
// Changed: the daemon is a program, so what Paseo's tests ask of the agent manager goes through a client here.
import { mkdir, readFile, writeFile } from "node:fs/promises";
import path from "node:path";
import { expect, test } from "vitest";
import { PLUGIN_ID, PluginProvider } from "../support/plugin-provider.ts";
import { closingProvider, flakyProvider, shutdownProvider, type CloseMode } from "../support/provider-plugins.ts";
import { readSavedAgent } from "../support/saved-state.ts";

test.each<CloseMode>(["after-turn", "after-failed-turn", "on-next-prompt"])(
  "an agent whose provider session closed (%s) runs its next prompt",
  async (mode) => {
    const plugin = await PluginProvider.start("closing-provider", () => closingProvider(mode));
    const agent = await plugin.create({ model: "closing-model" });
    await plugin.say(agent.id, "first");

    expect(await plugin.say(agent.id, "second")).toBe("idle");

    const text = JSON.stringify(await plugin.items(agent.id));
    // With on-next-prompt the provider closed the session on prompt 2, so the reopened session answers the retried
    // prompt as its third.
    expect(text).toContain(mode === "on-next-prompt" ? "Done 3" : "Done 2");
    expect(text).not.toMatch(/Provider session \S+ (closed|is stale)/);
  },
  60_000,
);

async function startFlakyCloseAgent() {
  const plugin = await PluginProvider.start("closing-provider", async (root) => {
    const files = { calls: path.join(root, "calls.log"), control: path.join(root, "close-behavior") };
    await writeFile(files.calls, "");
    await writeFile(files.control, "ok");
    return flakyProvider(files);
  });
  const agent = await plugin.create({ model: "closing-model" });
  await plugin.say(agent.id, "first");
  return {
    plugin,
    agent,
    setCloseBehavior: (behavior: "ok" | "fail" | "fail-and-crash") =>
      writeFile(path.join(plugin.root, "close-behavior"), behavior),
    calls: async () => (await readFile(path.join(plugin.root, "calls.log"), "utf8")).split("\n").filter(Boolean),
  };
}

test("a prompt after a failed close that later succeeds reopens the session instead of wedging", async () => {
  const { plugin, agent, setCloseBehavior, calls } = await startFlakyCloseAgent();
  await setCloseBehavior("fail");
  await expect(plugin.client.refreshAgent(agent.id)).rejects.toThrow("Simulated close failure");

  // The old process has since gone, so the retried close now succeeds.
  await setCloseBehavior("ok");
  expect(await plugin.say(agent.id, "second")).toBe("idle");

  expect(await calls()).toEqual(["open", "prompt", "close", "close", "open", "prompt"]);
  const text = JSON.stringify(await plugin.items(agent.id));
  expect(text).toContain("Done 2");
  expect(text).not.toContain("Unknown provider session");
}, 60_000);

test("a close that keeps failing is retried by reload and never opens a second session", async () => {
  const { plugin, agent, setCloseBehavior, calls } = await startFlakyCloseAgent();
  await setCloseBehavior("fail");
  await expect(plugin.client.refreshAgent(agent.id)).rejects.toThrow("Simulated close failure");
  await expect(plugin.client.refreshAgent(agent.id)).rejects.toThrow("Simulated close failure");
  expect(await calls()).toEqual(["open", "prompt", "close", "close"]);

  await setCloseBehavior("ok");
  await plugin.client.refreshAgent(agent.id);
  expect(await calls()).toEqual(["open", "prompt", "close", "close", "close", "open"]);
}, 60_000);

test("an agent whose close failed recovers when its plugin crashes and reloads", async () => {
  const { plugin, agent, setCloseBehavior } = await startFlakyCloseAgent();
  await setCloseBehavior("fail-and-crash");
  await expect(plugin.client.refreshAgent(agent.id)).rejects.toThrow("Simulated close failure");

  await setCloseBehavior("ok");
  await plugin.client.reloadPlugin(PLUGIN_ID);
  expect(await plugin.say(agent.id, "second")).toBe("idle");

  const text = JSON.stringify(await plugin.items(agent.id));
  expect(text).toContain("Done 2");
  expect(text).not.toContain("Unknown provider session");
}, 60_000);

test("a clean daemon shutdown leaves a completed plugin-provider agent without an error", async () => {
  const plugin = await PluginProvider.start("shutdown-provider", () => shutdownProvider());
  const agent = await plugin.create({ model: "shutdown-model" });
  expect(await plugin.say(agent.id, "hello")).toBe("idle");
  await plugin.client.close();

  await plugin.daemon.restart();

  const saved = readSavedAgent(plugin.daemon.paseoHome, agent.id)!;
  expect(saved.lastError ?? null).toBeNull();
  expect(saved.attentionReason ?? null).not.toBe("error");
}, 60_000);

test("reloading a plugin leaves a completed plugin-provider agent without an error", async () => {
  const plugin = await PluginProvider.start("shutdown-provider", () => shutdownProvider());
  const agent = await plugin.create({ model: "shutdown-model" });
  expect(await plugin.say(agent.id, "hello")).toBe("idle");

  expect((await plugin.client.reloadPlugin(PLUGIN_ID)).status).toBe("running");

  const saved = readSavedAgent(plugin.daemon.paseoHome, agent.id)!;
  expect(saved.lastError ?? null).toBeNull();
  expect(saved.attentionReason ?? null).not.toBe("error");
  expect(JSON.stringify(await plugin.items(agent.id))).not.toContain("Provider connection closed");
  expect(await plugin.say(agent.id, "after reload")).toBe("idle");
}, 60_000);

test("a timed-out catalogue refresh cancels its plugin request and keeps the provider's agent running", async () => {
  const files = (root: string) => ({ cwd: path.join(root, "hanging-workspace"), marker: path.join(root, "canceled") });
  const plugin = await PluginProvider.start(
    "shutdown-provider",
    async (root) => {
      await mkdir(files(root).cwd);
      return shutdownProvider({ hangingCatalog: files(root) });
    },
    { env: { PASEO_PROVIDER_REFRESH_TIMEOUT_MS: "1000" } },
  );
  const agent = await plugin.create({ model: "shutdown-model" });
  await plugin.say(agent.id, "first");

  const { cwd, marker } = files(plugin.root);
  await plugin.client.refreshProvidersSnapshot({ cwd, providers: ["shutdown-provider"] });
  await expect.poll(() => readFile(marker, "utf8").catch(() => ""), { timeout: 10_000 }).not.toBe("");

  expect(await plugin.say(agent.id, "second")).toBe("idle");
}, 60_000);

test("a provider that never acknowledges session.close does not hold the daemon open", async () => {
  const plugin = await PluginProvider.start("shutdown-provider", () => shutdownProvider({ acknowledgeClose: false }));
  const agent = await plugin.create({ model: "shutdown-model" });
  await plugin.say(agent.id, "hello");
  await plugin.client.close();

  await plugin.daemon.restart();
}, 90_000);
