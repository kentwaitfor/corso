// From Paseo 0.22.4, packages/server/src/server/plugins/lifecycle.e2e.test.ts, those about hooks that only tell.
// Changed: the daemon is a program, and Paseo's fake provider is the real `claude` with a scripted model.
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { expect, test } from "vitest";
import { DaemonClient } from "../support/daemon-client.ts";
import { TestDaemon } from "../support/daemon-program.ts";

test("plugins observe turns, answer permissions, and observe archive without blocking the agent", async () => {
  const directory = await mkdtemp(path.join(tmpdir(), "paseo-turn-hooks-"));
  const daemon = await TestDaemon.start({ claude: true });
  const client = new DaemonClient({ url: `ws://127.0.0.1:${daemon.port}/ws` });
  try {
    await writeFile(
      path.join(directory, "paseo-plugin.json"),
      JSON.stringify({ id: "turn-hooks", requirements: { paseo: ">=0.8.0" } }),
    );
    await writeFile(
      path.join(directory, "index.server.ts"),
      `
export default function contribute(server) {
  server.addHook("agent.turn.before", async (event) => {
    console.log(JSON.stringify({ hook: "agent.turn.before", event }));
  });
  server.addHook("agent.turn.after", async (event, context) => {
    const page = await context.paseo.agents
      .ref(event.agent.id)
      .timeline.refetch({ direction: "tail", limit: 1, wholeTurns: true });
    const turn = page.entries
      .filter((entry) => entry.turnId === event.turnId)
      .map(({ item }) => item.type);
    console.log(JSON.stringify({ hook: "agent.turn.after", event, turn }));
  });
  server.addHook("agent.permission.before", async (event, context) => {
    console.log(JSON.stringify({ hook: "agent.permission.before", event }));
    await context.paseo.agents.ref(event.agent.id).respondToPermission({
      requestId: event.request.id,
      response: { behavior: "deny", message: "Declined by plugin" },
    });
  });
  server.addHook("agent.permission.after", async (event) => {
    console.log(JSON.stringify({ hook: "agent.permission.after", event }));
  });
  server.addHook("agent.archive.after", async (event) => {
    console.log(JSON.stringify({ hook: "agent.archive.after", event }));
  });
  return () => {};
}
`,
    );
    await client.connect();
    await client.fetchAgents({ subscribe: {} });
    await client.patchDaemonConfig({ pluginsEnabled: true });
    await client.installDirectoryPlugin(directory);
    const agent = await client.createAgent({
      provider: "claude",
      cwd: directory,
      title: "Turn hooks",
      modeId: "default",
    });
    await client.sendMessage(agent.id, "You must call the Bash command tool with the exact command `rm -f permission.txt`.");
    await expect
      .poll(
        async () => {
          const logs = await client.getPluginLogs("turn-hooks");
          return logs
            .filter((entry) => {
              return entry.message.startsWith('{"hook":');
            })
            .map((entry) => {
              return JSON.parse(entry.message);
            })
            .sort((left, right) => {
              return left.hook.localeCompare(right.hook);
            });
        },
        { timeout: 10_000 },
      )
      .toMatchObject([
        { hook: "agent.permission.after", event: { resolution: { behavior: "deny" } } },
        {
          hook: "agent.permission.before",
          event: { request: { input: { command: "rm -f permission.txt" } } },
        },
        {
          hook: "agent.turn.after",
          event: { outcome: { kind: "completed" }, timeline: [] },
          turn: ["user_message", "tool_call", "assistant_message"],
        },
        { hook: "agent.turn.before", event: { agent: { id: agent.id } } },
      ]);
    const page = await client.fetchAgentTimeline(agent.id, { direction: "tail", limit: 20 });
    expect(page.entries.length).toBeGreaterThan(0);
    await client.archiveAgent(agent.id);
    await expect
      .poll(async () => {
        const logs = await client.getPluginLogs("turn-hooks");
        return logs.filter((entry) => {
          return entry.message.startsWith('{"hook":"agent.archive.after"');
        }).length;
      })
      .toBe(1);
  } finally {
    await client.close();
    await daemon.close();
    await rm(directory, { recursive: true, force: true });
  }
}, 60_000);

test("hooks tell a background agent from a normal one", async () => {
  const directory = await mkdtemp(path.join(tmpdir(), "paseo-background-hooks-"));
  const daemon = await TestDaemon.start({ claude: true });
  const client = new DaemonClient({ url: `ws://127.0.0.1:${daemon.port}/ws` });
  try {
    await writeFile(
      path.join(directory, "paseo-plugin.json"),
      JSON.stringify({
        id: "background-hooks",
        requirements: { paseo: `>=${"0.22.4"}` },
      }),
    );
    await writeFile(
      path.join(directory, "index.server.ts"),
      `
export default function contribute(server) {
  const log = (hook, agentId, background) =>
    console.log(JSON.stringify({ hook, agentId, background }));
  for (const hook of ["agent.create.after", "agent.turn.before", "agent.turn.after", "agent.archive.after"]) {
    server.addHook(hook, async ({ agent }) => log(hook, agent.id, agent.background));
  }
  return () => {};
}
`,
    );
    await client.connect();
    await client.fetchAgents({ subscribe: {} });
    await client.patchDaemonConfig({ pluginsEnabled: true });
    await client.installDirectoryPlugin(directory);
    const workspace = await client.createWorkspace({
      source: { kind: "directory", path: directory },
    });
    const workspaceId = workspace.workspace!.id;
    const helper = await client.createAgent({
      provider: "claude",
      cwd: directory,
      workspaceId,
      background: true,
    });
    const visible = await client.createAgent({ provider: "claude", cwd: directory, workspaceId });
    expect(helper.background).toBe(true);
    for (const agent of [helper, visible]) {
      await client.sendMessage(agent.id, "hello");
      await client.waitForFinish(agent.id, 10_000);
      await client.archiveAgent(agent.id);
    }
    const hooks = [
      "agent.create.after",
      "agent.turn.before",
      "agent.turn.after",
      "agent.archive.after",
    ];
    const seen = (logs: { message: string }[], agentId: string) =>
      logs
        .filter((entry) => entry.message.startsWith('{"hook":'))
        .map((entry) => JSON.parse(entry.message))
        .filter((entry) => entry.agentId === agentId)
        .map(({ hook, background }) => ({ hook, background }));
    await expect
      .poll(async () => {
        const logs = await client.getPluginLogs("background-hooks");
        return {
          helper: new Set(seen(logs, helper.id).map((entry) => JSON.stringify(entry))),
          visible: new Set(seen(logs, visible.id).map((entry) => JSON.stringify(entry))),
        };
      })
      .toEqual({
        helper: new Set(hooks.map((hook) => JSON.stringify({ hook, background: true }))),
        visible: new Set(hooks.map((hook) => JSON.stringify({ hook, background: false }))),
      });
  } finally {
    await client.close();
    await daemon.close();
    await rm(directory, { recursive: true, force: true });
  }
}, 60_000);

test("one failing hook does not keep the others from hearing of a new workspace", async () => {
  const directory = await mkdtemp(path.join(tmpdir(), "paseo-hook-failures-"));
  const daemon = await TestDaemon.start();
  const client = new DaemonClient({ url: `ws://127.0.0.1:${daemon.port}/ws` });
  try {
    await writeFile(
      path.join(directory, "paseo-plugin.json"),
      JSON.stringify({ id: "hook-failures", requirements: { paseo: ">=0.14.0" } }),
    );
    await writeFile(
      path.join(directory, "index.server.ts"),
      `
export default function contribute(server) {
  server.addHook("workspace.create.after", async () => {
    throw new Error("notification rejected");
  });
  server.addHook("workspace.create.after", async ({ workspace }) => {
    console.log(JSON.stringify(workspace));
  });
  return () => {};
}`,
    );
    await client.connect();
    await client.patchDaemonConfig({ pluginsEnabled: true });
    await client.installDirectoryPlugin(directory);
    const created = await client.createWorkspace({ source: { kind: "directory", path: directory } });
    expect(created.error).toBeNull();
    const messages = async () => (await client.getPluginLogs("hook-failures")).map(({ message }) => message);
    const { id, projectId } = created.workspace!;
    const shown = { id, projectId, cwd: directory, name: null, archivedAt: null, untrusted: false, metadata: {} };
    await expect.poll(async () => (await messages()).filter((line) => line.startsWith("{"))).toHaveLength(1);
    expect(JSON.parse((await messages()).find((line) => line.startsWith("{"))!)).toEqual(shown);
    expect((await messages()).join("\n")).toContain("Lifecycle hook workspace.create.after failed");
    expect((await messages()).join("\n")).toContain("notification rejected");
  } finally {
    await client.close();
    await daemon.close();
    await rm(directory, { recursive: true, force: true });
  }
}, 60_000);
