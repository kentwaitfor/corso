// From Paseo 0.22.4, packages/server/src/server/plugins/lifecycle-archive.e2e.test.ts. Changed: the daemon is a program,
// the plugin that logs is written here, and a tool of the daemon closes the agent.
import { mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { expect, test } from "vitest";
import { owner } from "../support/agent-tools.ts";
import { DaemonClient } from "../support/daemon-client.ts";
import { TestDaemon } from "../support/daemon-program.ts";

const LOGGER = `
export default function contribute(server) {
  for (const hook of ["agent.close.after", "agent.archive.after"]) {
    server.addHook(hook, async (data) => console.log(JSON.stringify({ hook, data })));
  }
  return () => {};
}`;

test("closing and archiving agents publish their distinct lifecycle hooks once", async () => {
  const directory = await mkdtemp(path.join(tmpdir(), "paseo-archive-hooks-"));
  const daemon = await TestDaemon.start({ claude: true });
  const client = new DaemonClient({
    url: `ws://127.0.0.1:${daemon.port}/ws`,
    appVersion: "0.14.0-beta.1",
  });
  try {
    await client.connect();
    await client.fetchAgents({ subscribe: {} });
    await client.patchDaemonConfig({ pluginsEnabled: true });
    const plugin = path.join(directory, "plugin");
    await mkdir(plugin);
    await writeFile(
      path.join(plugin, "paseo-plugin.json"),
      JSON.stringify({ id: "lifecycle-logger", requirements: { paseo: ">=0.14.0" } }),
    );
    await writeFile(path.join(plugin, "index.server.ts"), LOGGER);
    await client.installDirectoryPlugin(plugin);
    const created = await client.createWorkspace({
      source: { kind: "directory", path: directory },
    });
    expect(created.error).toBeNull();
    const workspace = created.workspace!;
    const live = await client.createAgent({
      provider: "claude",
      cwd: directory,
      workspaceId: workspace.id,
    });
    const closed = await client.createAgent({
      provider: "claude",
      cwd: directory,
      workspaceId: workspace.id,
    });
    const tools = await owner(daemon);
    await tools.use("kill_agent", { agentId: closed.id });
    await tools.call("kill_agent", { agentId: closed.id });
    await expect
      .poll(async () => {
        const logs = await client.getPluginLogs("lifecycle-logger");
        return logs
          .filter((entry) => entry.message.startsWith('{"hook":"agent.close.after"'))
          .map((entry) => JSON.parse(entry.message).data.agent.id);
      })
      .toEqual([closed.id]);
    await client.archiveWorkspace(workspace.id);
    await expect
      .poll(async () => {
        const logs = await client.getPluginLogs("lifecycle-logger");
        return logs
          .filter((entry) => {
            return entry.message.startsWith('{"hook":"agent.archive.after"');
          })
          .map((entry) => {
            return JSON.parse(entry.message).data.agent.id;
          })
          .sort();
      })
      .toEqual([live.id, closed.id].sort());
    await expect
      .poll(async () => {
        const logs = await client.getPluginLogs("lifecycle-logger");
        return logs
          .filter((entry) => entry.message.startsWith('{"hook":"agent.close.after"'))
          .map((entry) => JSON.parse(entry.message).data.agent.id)
          .sort();
      })
      .toEqual([live.id, closed.id].sort());
  } finally {
    await client.close();
    await daemon.close();
    await rm(directory, { recursive: true, force: true });
  }
}, 60_000);

test("daemon shutdown lets agent close hooks finish before stopping plugins", async () => {
  const directory = await mkdtemp(path.join(tmpdir(), "paseo-close-hook-shutdown-"));
  const daemon = await TestDaemon.start({ claude: true });
  const client = new DaemonClient({
    url: `ws://127.0.0.1:${daemon.port}/ws`,
    appVersion: "0.14.0-beta.1",
  });
  let ended = false;
  const completedFile = path.join(directory, "closed.txt");
  try {
    await writeFile(
      path.join(directory, "paseo-plugin.json"),
      JSON.stringify({ id: "close-hook-shutdown", requirements: { paseo: ">=0.14.0-beta.1" } }),
    );
    await writeFile(
      path.join(directory, "index.server.ts"),
      `import { writeFile } from "node:fs/promises";
import { setTimeout } from "node:timers/promises";
export default function contribute(server) {
  server.addHook("agent.close.after", async (event, context) => {
    await setTimeout(200, undefined, { signal: context.signal });
    await writeFile(${JSON.stringify(completedFile)}, event.agent.id);
  });
  return () => {};
}`,
    );
    await client.connect();
    await client.patchDaemonConfig({ pluginsEnabled: true });
    await client.installDirectoryPlugin(directory);
    const agent = await client.createAgent({ provider: "claude", cwd: directory });
    ended = true;
    await daemon.close();
    expect(await readFile(completedFile, "utf8")).toBe(agent.id);
  } finally {
    await client.close();
    if (!ended) await daemon.close();
    await rm(directory, { recursive: true, force: true });
  }
}, 60_000);
