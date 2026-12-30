// Items that plugins put in the conversations of agents. The first test is from Paseo 0.22.4,
// packages/server/src/server/plugins/plugin-paseo-api.e2e.test.ts, with the stand-in for `codex` in place of Paseo's fake
// provider. The others are ours.
import { expect, test } from "vitest";
import type { DaemonClient } from "../support/daemon-client.ts";
import { PluginAgents } from "../support/plugin-agents.ts";

const IMPORTS = `import { defineRpc } from "@getpaseo/plugin";
import { type PluginServerContext } from "@getpaseo/plugin/server";
import { z } from "zod";
`;

/** Adds what the caller gives it. */
const APPENDS = `${IMPORTS}
const append = defineRpc({
  name: "append",
  input: z.object({ agentId: z.string(), item: z.any() }),
  output: z.object({ seq: z.number(), epoch: z.string() }),
});
export default function contribute(server: PluginServerContext) {
  server.handle(append, ({ agentId, item }, { paseo }) => paseo.agents.ref(agentId).timeline.append(item));
  return () => undefined;
}`;

function withPlugin(name: string, source: string, work: (h: PluginAgents) => Promise<void>): void {
  test(name, async () => {
    const h = await PluginAgents.start(source);
    try {
      await work(h);
    } finally {
      await h.close();
    }
  }, 60_000);
}

const item = (data: unknown, more = {}) => ({ type: "plugin", id: "review-1", kind: "review", version: 1, data, ...more });

async function append(h: PluginAgents, agentId: string, given: unknown, plugin = "tools-test") {
  return (await h.client.invokePluginRpc(plugin, "append", { agentId, item: given })) as { seq: number; epoch: string };
}

async function shown(client: DaemonClient, agentId: string, projection: "canonical" | "projected" = "projected") {
  const { entries } = await client.fetchAgentTimeline(agentId, { direction: "tail", projection });
  return entries.filter((entry) => entry.item.type === "plugin");
}

withPlugin(
  "plugin handlers create workspaces and agents through their Paseo API",
  `${IMPORTS}
const create = defineRpc({
  name: "create",
  input: z.object({ path: z.string() }),
  output: z.object({ workspaceId: z.string(), agentId: z.string() }),
});
const list = defineRpc({ name: "list", input: z.object({}), output: z.object({ agentIds: z.array(z.string()) }) });
const append = defineRpc({
  name: "append",
  input: z.object({ agentId: z.string(), status: z.string() }),
  output: z.object({ seq: z.number(), epoch: z.string() }),
});
const patchWorkspaceMetadata = defineRpc({
  name: "patch-workspace-metadata",
  input: z.object({ workspaceId: z.string() }),
  output: z.object({
    before: z.record(z.string(), z.unknown()).nullable(),
    after: z.record(z.string(), z.unknown()).nullable(),
  }),
});
export default function contribute(server: PluginServerContext) {
  server.handle(create, async ({ path }, { paseo }) => {
    const workspace = await paseo.workspaces.create({
      source: { kind: "directory", path },
      title: "Plugin workspace",
      metadata: { issues: ["https://github.com/getpaseo/paseo/issues/1"], draft: true },
    });
    const agent = await workspace.agents.create({ config: { provider: "codex/gpt-5.4-mini" }, prompt: "Created by a plugin handler" });
    return { workspaceId: workspace.id, agentId: agent.id };
  });
  server.handle(list, async (_input, { paseo }) => {
    const result = await paseo.agents.list({ page: { limit: 100 } });
    return { agentIds: result.entries.map((entry) => entry.agent.id) };
  });
  server.handle(append, ({ agentId, status }, { paseo }) =>
    paseo.agents.ref(agentId).timeline.append({ type: "plugin", id: "review-1", kind: "review", version: 1, data: { status } }),
  );
  server.handle(patchWorkspaceMetadata, async ({ workspaceId }, { paseo }) => {
    const handle = paseo.workspaces.ref(workspaceId);
    await handle.refresh();
    const before = handle.metadata;
    await handle.setMetadata({
      issues: ["https://github.com/getpaseo/paseo/issues/1", "https://github.com/getpaseo/paseo/issues/2"],
      body: "Updated via plugin handle",
      draft: null,
    });
    return { before, after: handle.metadata };
  });
  return () => undefined;
}`,
  async ({ client, directory }) => {
    const created = (await client.invokePluginRpc("tools-test", "create", { path: directory })) as Record<string, string>;
    expect(created).toEqual({
      workspaceId: expect.stringMatching(/^wks_/),
      agentId: expect.stringMatching(/^[0-9a-f-]{36}$/),
    });
    const { workspaceId, agentId } = created as { workspaceId: string; agentId: string };
    await expect(client.invokePluginRpc("tools-test", "list", {})).resolves.toEqual({
      agentIds: expect.arrayContaining([agentId]),
    });
    await expect(client.invokePluginRpc("tools-test", "append", { agentId, status: "running" })).resolves.toEqual({
      seq: expect.any(Number),
      epoch: expect.any(String),
    });
    await client.invokePluginRpc("tools-test", "append", { agentId, status: "complete" });
    expect(await shown(client, agentId)).toEqual([
      expect.objectContaining({
        item: expect.objectContaining({
          type: "plugin",
          id: "review-1",
          pluginId: "tools-test",
          data: { status: "complete" },
        }),
      }),
    ]);
    const issues = ["https://github.com/getpaseo/paseo/issues/1", "https://github.com/getpaseo/paseo/issues/2"];
    const metadata = { issues, body: "Updated via plugin handle" };
    await expect(client.invokePluginRpc("tools-test", "patch-workspace-metadata", { workspaceId })).resolves.toEqual({
      before: { issues: issues.slice(0, 1), draft: true },
      after: metadata,
    });
    await client.removePlugin("tools-test");
    expect((await client.fetchWorkspaces()).entries).toContainEqual(expect.objectContaining({ id: workspaceId, metadata }));
    expect((await client.fetchAgents()).entries.map((entry) => entry.agent.id)).toContain(agentId);
  },
);

withPlugin("a later item with the same id replaces the earlier one in its place, for each plugin by itself", APPENDS, async (h) => {
  await h.install("other", APPENDS);
  const agent = await h.create();
  await h.sendAndFinish(agent.id, "first");
  const news: unknown[] = [];
  const stop = h.client.subscribeAgentTimeline(agent.id, (message: unknown) => void news.push(message));
  const before = (await h.client.fetchAgent(agent.id))!.agent.updatedAt;
  const first = await append(h, agent.id, item({ state: "runs" }));
  await append(h, agent.id, item({ state: "of another" }), "other");
  await h.sendAndFinish(agent.id, "second");
  const last = await append(h, agent.id, item({ state: "done" }, { version: 2, kind: "result" }));
  expect(last.epoch).toBe(first.epoch);
  await expect.poll(() => JSON.stringify(news)).toContain('"done"');
  stop();
  expect((await h.client.fetchAgent(agent.id))!.agent.updatedAt > before).toBe(true);

  const replaced = {
    item: { ...item({ state: "done" }), pluginId: "tools-test", version: 2, kind: "result" },
    seqStart: first.seq,
    seqEnd: last.seq,
    sourceSeqRanges: [
      { startSeq: first.seq, endSeq: first.seq },
      { startSeq: last.seq, endSeq: last.seq },
    ],
    collapsed: ["identity"],
  };
  const other = { item: { ...item({ state: "of another" }), pluginId: "other" }, seqStart: first.seq + 1, collapsed: [] };
  const expected = [expect.objectContaining(replaced), expect.objectContaining(other)];
  expect(await shown(h.client, agent.id)).toEqual(expected);
  expect((await shown(h.client, agent.id))[0]).not.toHaveProperty("turnId");
  expect((await shown(h.client, agent.id, "canonical")).length).toBeGreaterThanOrEqual(2);

  await h.daemon.restart();
  await h.client.connect();
  expect(await shown(h.client, agent.id)).toEqual(expected);
  await expect.poll(async () => (await h.client.listPlugins()).every(({ status }) => status === "running")).toBe(true);
  const again = await append(h, agent.id, item({ state: "again" }));
  const [entry] = await shown(h.client, agent.id);
  expect(entry).toMatchObject({ item: { data: { state: "again" } }, seqStart: first.seq, seqEnd: again.seq });
});

withPlugin("an item reaches an agent at work and one that is not open, but not one that is archived", APPENDS, async (h) => {
  const agent = await h.create();
  const release = await h.holdTurn(agent.id, "wait");
  await append(h, agent.id, item("during the turn"));
  expect((await h.client.fetchAgent(agent.id))?.agent.status).toBe("running");
  await release();
  await h.idle(agent.id);
  const launches = h.launches().length;

  await h.daemon.restart();
  await h.client.connect();
  await expect.poll(async () => (await h.client.listPlugins()).every(({ status }) => status === "running")).toBe(true);
  await append(h, agent.id, item("while closed"));
  expect((await shown(h.client, agent.id)).map((entry) => entry.item)).toEqual([
    { ...item("while closed"), pluginId: "tools-test" },
  ]);
  expect((await h.client.fetchAgent(agent.id))?.agent.status).toBe("closed");
  expect(h.launches()).toHaveLength(launches);

  await h.client.archiveAgent(agent.id);
  await expect(append(h, agent.id, item("too late"))).rejects.toThrow(`Unknown agent '${agent.id}'`);
});

withPlugin("items that are not right are refused with the reason", APPENDS, async (h) => {
  const agent = await h.create();
  const refused = async (given: unknown, why: string, id = agent.id) => {
    const error = await append(h, id, given).then(
      () => "",
      (error: Error) => error.message,
    );
    expect(error).toContain(why);
  };
  await refused(item({}, { kind: "Not Good" }), 'only lowercase letters, digits, and dashes: "Not Good"');
  await refused(item("x".repeat(64 * 1024 - 1)), "Plugin timeline item data exceeds 65536 bytes");
  await append(h, agent.id, item("x".repeat(64 * 1024 - 2)));
  const nobody = "00000000-0000-4000-8000-000000000000";
  await refused(item({}), `Unknown agent '${nobody}'`, nobody);
  await refused(item({}), "appendTimelineItem: agentId must be a UUID", "nobody");
  await expect(h.client.appendAgentTimelineItem(agent.id, item({}) as never)).rejects.toThrow(
    "Only plugin sessions can append plugin timeline items",
  );
  // The plugin's name comes from the daemon, whatever the item says.
  await append(h, agent.id, item("mine", { pluginId: "other" }));
  expect((await shown(h.client, agent.id)).map(({ item }) => item)).toEqual([{ ...item("mine"), pluginId: "tools-test" }]);
});
