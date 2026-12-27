// From Paseo 0.22.4, packages/server/src/server/connected-hosts/hosts.e2e.test.ts: agents that follow agents on another
// host. Changed: the agents are those of the stand-in for Codex instead of agents inside the daemon, so the modes have
// Codex's names, and a turn that has to wait runs a command that waits for a file. An agent is closed because its daemon
// starts again. The last test is our own.
import { readdir, readFile, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { afterEach, expect, test } from "vitest";
import { owner } from "../../support/agent-tools.ts";
import { runPaseoCli } from "../../support/cli.ts";
import { api, cleanup, daemon, hostWire, online, undo } from "../../support/connected-hosts.ts";
import type { TestDaemon } from "../../support/daemon-program.ts";
import { readSavedSubscriptions } from "../../support/saved-state.ts";

const MODEL = "codex/gpt-5.4-mini";

afterEach(undo);

/** A prompt whose turn goes on until `finish`. With `file` it writes that one then, for which it has to ask first. */
function heldTurn(host: TestDaemon, file?: string) {
  const signal = join(host.workDir, "finish");
  const write = file ? ` echo done > ${file}` : "";
  const finish = () => writeFile(signal, "");
  cleanup.push(finish);
  return { prompt: `Run the command \`until [ -e finish ]; do sleep 0.05; done;${write}\``, finish };
}

/** The news that the only agent of this host got about others. */
const newsOf = (host: TestDaemon) =>
  host.codex.prompts().filter((prompt) => prompt.includes('kind="agent-notification"'));

const lastTurn = (host: TestDaemon) => readSavedSubscriptions(host.paseoHome)[0]?.lastNotifiedTurnId;

/** An agent on A, with its tools, and a place for others on B. */
async function parentAndPlace(a: TestDaemon, b: TestDaemon, title: string, connection = `127.0.0.1:${b.port}`) {
  const origin = await api(a);
  const destination = await api(b);
  const saved = await origin.paseo.hosts.add({ connection });
  const directory = await online(origin.paseo);
  const workspace = await origin.paseo.workspaces.create({ source: { kind: "directory", path: a.workDir } });
  const remoteWorkspace = await destination.paseo.workspaces.create({
    source: { kind: "directory", path: b.workDir },
  });
  const parent = await workspace.agents.create({ config: { provider: MODEL, modeId: "full-access" }, title });
  const tools = await owner(a, parent.id);
  const serverId = directory.hosts[0]!.serverId!;
  return { origin, destination, saved, directory, serverId, workspace, remoteWorkspace, parent, tools };
}

test("agent MCP discovers hosts, creates children on self and B, and notifies their parent", { timeout: 30000 }, async () => {
  const a = await daemon();
  const b = await daemon();
  const { paseo, client: aClient } = await api(a);
  await paseo.hosts.add({ connection: `127.0.0.1:${b.port}`, label: "Fleet B" });
  const directory = await online(paseo);
  const workspace = await paseo.workspaces.create({ source: { kind: "directory", path: a.workDir } });
  const parent = await workspace.agents.create({
    config: { provider: MODEL, modeId: "full-access" },
    title: "Fleet parent",
  });
  const tools = await owner(a, parent.id);
  // Only the parent hears about other agents.
  const parentPrompts = (agentId: unknown) =>
    a.codex.prompts().filter((prompt) => prompt.includes(`Agent ${agentId}`));
  expect(await tools.use("list_hosts")).toMatchObject({
    self: { serverId: directory.self.serverId },
    hosts: [expect.objectContaining({ serverId: directory.hosts[0]!.serverId, label: "Fleet B" })],
  });
  const serverId = directory.hosts[0]!.serverId!;
  const destination = await tools.use("create_workspace", {
    serverId,
    isolation: "local",
    path: b.workDir,
    title: "Destination workspace",
  });
  expect(await tools.use("list_workspaces", { serverId })).toMatchObject({
    serverId,
    workspaces: [expect.objectContaining({ workspaceId: destination.workspaceId })],
  });
  expect(await tools.use("inspect_workspace", { serverId, workspaceId: destination.workspaceId })).toMatchObject({
    serverId,
    workspaceId: destination.workspaceId,
    cwd: b.workDir,
  });
  expect(await tools.use("inspect_workspace", {})).toMatchObject({
    serverId: directory.self.serverId,
    workspaceId: workspace.id,
    cwd: a.workDir,
  });
  const self = await tools.use("create_agent", {
    title: "Self child",
    provider: MODEL,
    initialPrompt: "Finish local delegation",
  });
  const remote = await tools.use("create_agent", {
    serverId,
    workspaceId: destination.workspaceId,
    title: "B child",
    provider: MODEL,
    initialPrompt: "Finish destination delegation",
  });
  expect(self.serverId).toBe(directory.self.serverId);
  expect(remote.serverId).toBe(serverId);
  const bApi = await api(b);
  expect((await bApi.paseo.agents.ref(String(remote.agentId)).refresh())?.agent.labels).toMatchObject({
    "paseo.parent-agent-id": parent.id,
    "paseo.parent-server-id": directory.self.serverId,
  });
  await expect.poll(() => parentPrompts(self.agentId), { timeout: 10000 }).not.toEqual([]);
  await expect.poll(() => parentPrompts(remote.agentId), { timeout: 10000 }).not.toEqual([]);
  expect(a.codex.prompts().join("\n")).toContain(`Server: ${serverId}`);
  expect(a.codex.prompts().join("\n")).toContain(`Server: ${directory.self.serverId}`);

  await aClient.createAgent({
    agentId: String(remote.agentId),
    provider: "codex",
    model: "gpt-5.4-mini",
    cwd: a.workDir,
    workspaceId: workspace.id,
    title: "Unrelated equal ID on A",
  });
  expect(await tools.use("get_agent_status", { serverId, agentId: remote.agentId })).toMatchObject({
    serverId,
    snapshot: { id: remote.agentId, title: "B child", cwd: b.workDir },
  });
  expect(await tools.use("get_agent_status", { agentId: remote.agentId })).toMatchObject({
    serverId: directory.self.serverId,
    snapshot: { title: "Unrelated equal ID on A" },
  });
  expect(parentPrompts(remote.agentId)).toHaveLength(1);
  expect(
    await tools.use("send_agent_prompt", {
      serverId,
      agentId: remote.agentId,
      prompt: "REMOTE_FOLLOWUP_MARKER",
      sessionMode: "full-access",
    }),
  ).toMatchObject({
    success: true,
    serverId,
    subscribed: true,
    guidance: expect.stringContaining("notified"),
  });
  await bApi.client.waitForFinish(String(remote.agentId), 10000);
  expect(await tools.use("get_agent_activity", { serverId, agentId: remote.agentId })).toMatchObject({
    serverId,
    agentId: remote.agentId,
    currentModeId: "full-access",
    content: expect.stringContaining("REMOTE_FOLLOWUP_MARKER"),
  });
  expect(await tools.use("list_agents", { serverId })).toMatchObject({
    serverId,
    agents: expect.arrayContaining([
      expect.objectContaining({ agentId: remote.agentId, title: "B child", cwd: b.workDir }),
    ]),
  });
  expect(await tools.use("list_agents", {})).toMatchObject({
    serverId: directory.self.serverId,
    agents: expect.arrayContaining([
      expect.objectContaining({ agentId: remote.agentId, title: "Unrelated equal ID on A", cwd: a.workDir }),
    ]),
  });
  await expect.poll(() => parentPrompts(remote.agentId).length, { timeout: 10000 }).toBe(2);
  expect(parentPrompts(remote.agentId).at(-1)).toContain(`Server: ${serverId}`);
  expect((await aClient.fetchAgent(String(remote.agentId)))?.agent.lastUserMessageAt).toBeNull();
  expect(JSON.stringify(await aClient.fetchAgentTimeline(String(remote.agentId)))).not.toContain(
    "REMOTE_FOLLOWUP_MARKER",
  );

  for (const selector of [{}, { serverId: directory.self.serverId }]) {
    expect(await tools.use("get_agent_status", { ...selector, agentId: self.agentId })).toMatchObject({
      serverId: directory.self.serverId,
      snapshot: { title: "Self child" },
    });
    const previous = parentPrompts(self.agentId).length;
    expect(
      await tools.use("send_agent_prompt", { ...selector, agentId: self.agentId, prompt: "SELF_FOLLOWUP_MARKER" }),
    ).toMatchObject({
      success: true,
      serverId: directory.self.serverId,
      deliveryStatus: "queued",
    });
    await aClient.waitForFinish(String(self.agentId), 10000);
    expect(await tools.use("get_agent_activity", { ...selector, agentId: self.agentId })).toMatchObject({
      serverId: directory.self.serverId,
      content: expect.stringContaining("SELF_FOLLOWUP_MARKER"),
    });
    expect(await tools.use("list_agents", selector)).toMatchObject({
      serverId: directory.self.serverId,
      agents: expect.arrayContaining([expect.objectContaining({ agentId: self.agentId, title: "Self child" })]),
    });
    await expect.poll(() => parentPrompts(self.agentId).length, { timeout: 10000 }).toBe(previous + 1);
  }
});

test("remote agent reports, local CLI sends and automatic completion reach the same recipient", { timeout: 30000 }, async () => {
  const a = await daemon();
  const b = await daemon();
  const { prompt, finish } = heldTurn(b);
  const { origin, destination, directory, serverId: bId, workspace, remoteWorkspace, parent, tools } =
    await parentAndPlace(a, b, "Batch parent");
  await destination.paseo.hosts.add({ connection: `127.0.0.1:${a.port}` });
  await online(destination.paseo);
  const aId = directory.self.serverId;
  const child = await remoteWorkspace.agents.create({
    config: { provider: MODEL, modeId: "full-access" },
    title: "Batch child",
    labels: { "paseo.parent-agent-id": parent.id, "paseo.parent-server-id": aId },
  });
  const childTools = await owner(b, child.id);
  await tools.use("subscribe_agent", { serverId: bId, agentId: child.id });
  const task = await tools.call("send_agent_prompt", { serverId: bId, agentId: child.id, prompt });
  expect(task.isError).not.toBe(true);
  expect(task.content).toEqual([
    expect.objectContaining({
      type: "text",
      text: expect.stringContaining('"deliveryStatus":"queued"'),
    }),
  ]);
  expect(task.structuredContent).toMatchObject({
    success: true,
    deliveryStatus: "queued",
    serverId: bId,
  });
  // An idle recipient must not report old idle as completion of its queued task.
  expect((await destination.client.waitForFinish(child.id, 50)).status).toBe("timeout");
  await b.codex.arrived("turn/start");
  const report = await childTools.use("send_agent_prompt", {
    serverId: aId,
    agentId: parent.id,
    prompt: "REMOTE_REPORT <ready>",
  });
  expect(report).toMatchObject({ deliveryStatus: "queued", serverId: aId });
  // A CLI process can take longer than the two-second quiet window to start.
  // Exercise each delivery across windows; delivery.test.ts owns batching with a clock.
  const parentPrompts = () => a.codex.prompts();
  await expect.poll(parentPrompts, { timeout: 10000 }).toHaveLength(1);
  expect(parentPrompts()[0]).toMatch(/^REMOTE_REPORT <ready>\n\n<paseo-message /);

  const cli = await runPaseoCli({
    daemon: a,
    args: ["send", parent.id, "LOCAL_CLI_REPORT", "--no-wait", "--json"],
    agentId: parent.id,
  });
  expect(JSON.parse(cli.stdout)).toMatchObject({ status: "queued" });
  await expect.poll(parentPrompts, { timeout: 10000 }).toHaveLength(2);
  expect(parentPrompts()[1]).toContain("LOCAL_CLI_REPORT");
  const receiptStates = async () => {
    const receipts = join(a.paseoHome, "agent-requests");
    const files = (await readdir(receipts)).filter((file) => file.endsWith(".json"));
    const all = await Promise.all(files.map(async (file) => JSON.parse(await readFile(join(receipts, file), "utf8"))));
    return all
      .filter((receipt) => receipt.agentId === parent.id && typeof receipt.fingerprint === "string")
      .map((receipt) => receipt.state)
      .sort();
  };
  await finish();
  // The child already reported to the parent during turn 1, so finishing that turn does not
  // queue a duplicate `finished` notice.
  await expect
    .poll(async () => (await destination.client.fetchAgent(child.id))?.agent?.status, { timeout: 10000 })
    .toBe("idle");
  await expect
    .poll(receiptStates, {
      timeout: 10000,
      message: "Parent accepted the batch; waiting for durable receipt commits",
    })
    .toEqual(["completed", "completed"]);
  expect(parentPrompts()).toHaveLength(2);

  // A follow-up turn that finishes without calling send_agent_prompt still sends automatic completion.
  await tools.use("send_agent_prompt", { serverId: bId, agentId: child.id, prompt: "Finish without reporting" });
  await expect.poll(parentPrompts, { timeout: 10000 }).toHaveLength(3);
  expect(parentPrompts()[2]).toContain('event="finished"');
  expect(parentPrompts()[2]).toContain(`source-agent-id="${child.id}"`);
  const timeline = await origin.client.fetchAgentTimeline(parent.id);
  const delivered = timeline.entries.flatMap((row) =>
    row.item.type === "tool_call" && row.item.callId.startsWith("paseo-agent-message:") ? [row.item] : [],
  );
  expect(
    delivered.map(({ name, agentMessage, detail }) => [
      name,
      agentMessage?.sender.id,
      agentMessage?.sender.serverId,
      detail.type === "plain_text" ? detail.label : undefined,
    ]),
  ).toEqual([
    ["agent_message", child.id, bId, undefined],
    ["agent_message", parent.id, undefined, undefined],
    ["agent_finished", undefined, undefined, "Batch child"],
  ]);
  expect(delivered[0]!.agentMessage!.text).toBe("REMOTE_REPORT <ready>");
  expect(timeline.entries.filter((row) => row.item.type === "user_message")).toEqual([]);

  const human = await workspace.agents.create({
    config: { provider: MODEL, modeId: "full-access" },
    title: "Human recipient",
  });
  expect(await origin.client.sendAgentMessage(human.id, "HUMAN_PROMPT")).toEqual({});
  expect(
    (await origin.client.fetchAgentTimeline(human.id)).entries.some(
      (row) => row.item.type === "user_message" && row.item.text === "HUMAN_PROMPT",
    ),
  ).toBe(true);
});

test("durable remote finish intent survives origin restart and unavailable-host recovery", { timeout: 60000 }, async () => {
  const b = await daemon();
  const { prompt, finish } = heldTurn(b);
  const a = await daemon({ mcpEnabled: true });
  const { origin, destination, saved, serverId: remoteId, remoteWorkspace, tools } = await parentAndPlace(
    a,
    b,
    "Remote parent",
  );
  const response = await tools.use("create_agent", {
    serverId: remoteId,
    workspaceId: remoteWorkspace.id,
    provider: MODEL,
    title: "Remote child",
    initialPrompt: prompt,
    settings: { modeId: "full-access" },
  });
  const childId = String(response.agentId);
  expect((await destination.client.fetchAgent(childId))?.agent.status).toBe("running");
  const records = () => readSavedSubscriptions(a.paseoHome);
  expect(records()).toHaveLength(1);
  // An unavailable saved route must retain intent, including through a restart.
  await origin.paseo.hosts.update(saved.registrationId, { enabled: false });
  await a.restart();
  const recovered = await api(a);
  expect(records()).toHaveLength(1);
  expect(newsOf(a)).toEqual([]);
  expect((await destination.client.fetchAgent(childId))?.agent.status).toBe("running");
  await recovered.paseo.hosts.update(saved.registrationId, { enabled: true });
  await online(recovered.paseo);
  expect(newsOf(a)).toEqual([]);
  expect(records()).toHaveLength(1);
  await finish();
  await expect.poll(() => newsOf(a), { timeout: 15000 }).toHaveLength(1);
  expect(newsOf(a)[0]).toContain(`Agent ${childId}`);
  expect(newsOf(a)[0]).toContain(`Server: ${remoteId}`);
  expect(newsOf(a)[0]).toContain('event="finished"');
  // Durable subscription survives completion with lastNotifiedTurnId recorded.
  await expect.poll(() => lastTurn(a), { timeout: 15000 }).toBeTruthy();
});

test("remote finish observation survives a permission checkpoint until resumed completion", { timeout: 30000 }, async () => {
  const a = await daemon({ mcpEnabled: true });
  const b = await daemon();
  const { prompt, finish } = heldTurn(b, "permission.txt");
  const { destination, serverId, remoteWorkspace, tools } = await parentAndPlace(a, b, "Permission parent");
  const response = await tools.use("create_agent", {
    serverId,
    workspaceId: remoteWorkspace.id,
    provider: MODEL,
    title: "Permission child",
    initialPrompt: prompt,
    settings: { modeId: "auto" },
  });
  const childId = String(response.agentId);
  await expect.poll(() => newsOf(a), { timeout: 10000 }).toHaveLength(1);
  expect(newsOf(a)[0]).toContain('event="permission-required"');
  expect(newsOf(a)[0]).toContain("respond_to_permission");
  const child = (await destination.client.fetchAgent(childId))!.agent;
  expect(child.pendingPermissions).toHaveLength(1);
  expect(readSavedSubscriptions(a.paseoHome)).toHaveLength(1);
  await destination.client.respondToPermission(childId, child.pendingPermissions[0]!.id, { behavior: "allow" });
  expect(newsOf(a)).toHaveLength(1);
  expect((await destination.client.fetchAgent(childId))?.agent.status).toBe("running");
  await finish();
  await expect.poll(() => newsOf(a), { timeout: 10000 }).toHaveLength(2);
  expect(newsOf(a)[1]).toContain('event="finished"');
  await expect.poll(() => lastTurn(a), { timeout: 10000 }).toBeTruthy();
});

test("disabled remote send rejects unsent finish intent before reconnecting to an idle child", { timeout: 30000 }, async () => {
  const a = await daemon({ mcpEnabled: true });
  const b = await daemon();
  const { origin, destination, saved, serverId, remoteWorkspace, tools } = await parentAndPlace(a, b, "Parent");
  const child = await remoteWorkspace.agents.create({
    config: { provider: MODEL, modeId: "full-access" },
    title: "Idle child",
  });
  await origin.paseo.hosts.update(saved.registrationId, { enabled: false });
  const response = await tools.call("send_agent_prompt", { serverId, agentId: child.id, prompt: "Never sent" });
  expect(response.isError).toBe(true);
  const records = () => readSavedSubscriptions(a.paseoHome);
  expect(records()).toEqual([]);
  await origin.paseo.hosts.update(saved.registrationId, { enabled: true });
  await online(origin.paseo);
  expect((await destination.client.fetchAgent(child.id))?.agent.status).toBe("idle");
  expect(records()).toEqual([]);
  expect(newsOf(a)).toEqual([]);
});

async function subscribedRemoteChild(initialPrompt: string, b: TestDaemon, connection: string) {
  const a = await daemon({ mcpEnabled: true });
  const { origin, destination, saved, serverId, remoteWorkspace, tools } = await parentAndPlace(
    a,
    b,
    "Parent",
    connection,
  );
  const created = await tools.use("create_agent", {
    serverId,
    workspaceId: remoteWorkspace.id,
    provider: MODEL,
    title: "Remote Child",
    initialPrompt,
    settings: { modeId: "full-access" },
  });
  return { a, origin, destination, saved, serverId, tools, childId: String(created.agentId) };
}

test.each(["removed", "disabled"] as const)(
  "%s remote destination handles durable subscription appropriately (removed cleans up, disabled retries until back online)",
  { timeout: 30000 },
  async (availability) => {
    const b = await daemon();
    const { prompt, finish } = heldTurn(b);
    const { a, origin, destination, saved, serverId, childId } = await subscribedRemoteChild(
      prompt,
      b,
      `127.0.0.1:${b.port}`,
    );
    const records = () => readSavedSubscriptions(a.paseoHome);
    if (availability === "removed") {
      await origin.paseo.hosts.remove(saved.registrationId);
      await expect.poll(() => newsOf(a), { timeout: 15000 }).toHaveLength(1);
      const [news] = newsOf(a);
      expect(news).toContain(`Status of agent ${childId}`);
      expect(news).toContain(`Server: ${serverId}`);
      expect(news).toContain(`Host ${serverId} was removed.`);
      expect(news).toContain("is unknown.");
      expect(news).not.toContain("finished.");
      await expect.poll(records, { timeout: 10000 }).toEqual([]);
      await origin.paseo.hosts.add({ connection: `127.0.0.1:${b.port}` });
      await online(origin.paseo);
      await finish();
      const completed = await destination.client.waitForFinish(childId, 5000);
      expect(completed.final?.status).toBe("idle");
      expect(newsOf(a)).toHaveLength(1);
      expect(records()).toEqual([]);
    } else {
      // Transiently disabled host: durable subscription retries with backoff instead of dying!
      await origin.paseo.hosts.update(saved.registrationId, { enabled: false });
      await new Promise((r) => setTimeout(r, 1500));
      expect(newsOf(a)).toEqual([]);
      expect(records()).toHaveLength(1);
      await origin.paseo.hosts.update(saved.registrationId, { enabled: true });
      await online(origin.paseo);
      await finish();
      const completed = await destination.client.waitForFinish(childId, 5000);
      expect(completed.final?.status).toBe("idle");
      await expect.poll(() => newsOf(a), { timeout: 15000 }).toHaveLength(1);
      expect(newsOf(a)[0]).toContain('event="finished"');
      expect(records()).toHaveLength(1);
    }
  },
);

test("durable remote subscription recovers after physical link drop once initial turn has settled", { timeout: 30000 }, async () => {
  const b = await daemon();
  const wire = await hostWire(b);
  const { a, origin, destination, saved, serverId, tools, childId } = await subscribedRemoteChild(
    "Respond with exactly: TURN_ONE_MARKER",
    b,
    wire.connection,
  );
  const send = (prompt: string) => tools.use("send_agent_prompt", { serverId, agentId: childId, prompt });
  // Wait for Turn 1 to settle so the initial wait_for_finish RPC has resolved.
  await expect.poll(() => newsOf(a), { timeout: 15000 }).toHaveLength(1);
  expect(newsOf(a)[0]).toContain('event="finished"');
  expect(newsOf(a)[0]).toContain("TURN_ONE_MARKER");
  await expect.poll(() => lastTurn(a), { timeout: 10000 }).toBeTruthy();
  const [first] = readSavedSubscriptions(a.paseoHome);

  // 1. Drop the physical link while the durable subscription is idle, wait for reconnect,
  // and run Turn 2 without re-subscribing.
  const connectionsBeforeDrop = wire.connections();
  wire.drop();
  await expect.poll(() => wire.connections(), { timeout: 15000 }).toBeGreaterThan(connectionsBeforeDrop);
  await online(origin.paseo);

  await send("Respond with exactly: TURN_TWO_AFTER_LINK_DROP");
  await expect.poll(() => newsOf(a), { timeout: 15000 }).toHaveLength(2);
  expect(newsOf(a)[1]).toContain('event="finished"');
  expect(newsOf(a)[1]).toContain("TURN_TWO_AFTER_LINK_DROP");
  await expect
    .poll(
      () => {
        const token = readSavedSubscriptions(a.paseoHome).find((row) => row.id === first!.id)?.lastNotifiedTurnId;
        return Boolean(token && token !== first!.lastNotifiedTurnId);
      },
      { timeout: 10000 },
    )
    .toBe(true);

  // 2. Disable the host while Turn 3 starts and finishes completely offline, then re-enable;
  // the reconnected watch must catch up the missed Turn 3 completion via fromInitial.
  await origin.paseo.hosts.update(saved.registrationId, { enabled: false });
  await destination.client.sendMessage(childId, "Respond with exactly: TURN_THREE_DURING_OUTAGE");
  const completedOffline = await destination.client.waitForFinish(childId, 10000);
  expect(completedOffline.final?.status).toBe("idle");
  expect(newsOf(a)).toHaveLength(2);

  await origin.paseo.hosts.update(saved.registrationId, { enabled: true });
  await online(origin.paseo);
  await expect.poll(() => newsOf(a), { timeout: 15000 }).toHaveLength(3);
  expect(newsOf(a)[2]).toContain('event="finished"');
  expect(newsOf(a)[2]).toContain("TURN_THREE_DURING_OUTAGE");

  // 3. Subsequent live turn on the recovered observation session delivers normally.
  await send("Respond with exactly: TURN_FOUR_LIVE_AFTER_RECONNECT");
  await expect.poll(() => newsOf(a), { timeout: 15000 }).toHaveLength(4);
  expect(newsOf(a)[3]).toContain('event="finished"');
  expect(newsOf(a)[3]).toContain("TURN_FOUR_LIVE_AFTER_RECONNECT");
  expect(readSavedSubscriptions(a.paseoHome)).toHaveLength(1);
});

test.each([false, true])(
  "remote prompt to a closed agent (archived=%s) reports its new turn instead of stale closure",
  { timeout: 30000 },
  async (archived) => {
    const a = await daemon();
    const b = await daemon();
    const { prompt, finish } = heldTurn(b);
    const { origin, destination: before, serverId: remoteId, remoteWorkspace, tools } = await parentAndPlace(
      a,
      b,
      "Closed target caller",
    );
    const child = await remoteWorkspace.agents.create({
      config: { provider: MODEL, modeId: "full-access" },
      title: "Closed target",
    });
    let destination = before;
    if (archived) await child.archive();
    else {
      await b.restart();
      destination = await api(b);
      await online(origin.paseo);
    }
    expect((await destination.client.fetchAgent(child.id))?.agent.status).toBe("closed");
    const result = await tools.use("send_agent_prompt", { serverId: remoteId, agentId: child.id, prompt });
    expect(result).toMatchObject({
      deliveryStatus: "queued",
      status: "closed",
      subscribed: false,
    });
    await b.codex.arrived("turn/start");
    await tools.use("subscribe_agent", { serverId: remoteId, agentId: child.id });
    expect(a.codex.prompts()).toEqual([]);
    await finish();
    await expect.poll(() => a.codex.prompts(), { timeout: 10000 }).toHaveLength(1);
    expect(a.codex.prompts()[0]).toContain('event="finished"');
    expect(a.codex.prompts()[0]).not.toContain('event="closed"');
    expect((await destination.client.fetchAgent(child.id))?.agent).toMatchObject({
      status: "idle",
      archivedAt: null,
    });
    expect(readSavedSubscriptions(a.paseoHome)).toHaveLength(1);
  },
);

test("remote agent tools accept unique 7-char shortId prefixes and deliver finish notifications (#8556)", { timeout: 30000 }, async () => {
  const a = await daemon();
  const b = await daemon();
  const { destination, serverId, remoteWorkspace, tools } = await parentAndPlace(a, b, "ShortId remote parent");
  const child = await remoteWorkspace.agents.create({
    config: { provider: MODEL, modeId: "full-access" },
    title: "ShortId remote child",
  });
  const agentId = child.id.slice(0, 7);

  expect(await tools.use("get_agent_status", { serverId, agentId })).toMatchObject({
    serverId,
    snapshot: { id: child.id, title: "ShortId remote child" },
  });
  expect(await tools.use("subscribe_agent", { serverId, agentId })).toMatchObject({
    subscription: { agentId: child.id, serverId },
  });
  await tools.use("send_agent_prompt", { serverId, agentId, prompt: "REMOTE_SHORTID_MARKER" });
  await destination.client.waitForFinish(child.id, 10000);
  expect(await tools.use("get_agent_activity", { serverId, agentId })).toMatchObject({
    serverId,
    agentId: child.id,
    content: expect.stringContaining("REMOTE_SHORTID_MARKER"),
  });
  await expect.poll(() => a.codex.prompts().join("\n"), { timeout: 10000 }).toContain(`Agent ${child.id}`);
  expect(a.codex.prompts().join("\n")).toContain(`Server: ${serverId}`);
});

test("an agent sees whom it follows elsewhere, waits for them and can stop", { timeout: 60000 }, async () => {
  const a = await daemon();
  const b = await daemon();
  const { prompt, finish } = heldTurn(b);
  const { origin, destination, serverId, remoteWorkspace, parent, tools } = await parentAndPlace(a, b, "Parent");
  const child = await remoteWorkspace.agents.create({
    config: { provider: MODEL, modeId: "full-access" },
    title: "Child",
  });
  const agentId = child.id;
  const waits = async () => {
    const agent = (await origin.client.fetchAgent(parent.id))?.agent;
    return [agent?.waitingOn, agent?.localWaitingOn];
  };
  const text = async (name: string, args: Record<string, unknown>) => {
    const result = await tools.call(name, args);
    expect(result.isError).toBe(true);
    return result.content[0]!.text;
  };
  expect(await text("subscribe_agent", { serverId, agentId: "nobody" })).toBe("Agent nobody not found");

  const { subscription, ...rest } = await tools.use("subscribe_agent", { serverId, agentId });
  expect(subscription).toEqual({ agentId, serverId, boundToParent: false, createdAt: expect.any(String) });
  expect(rest).toEqual({
    targetStatus: "idle",
    targetWaitingOn: 0,
    guidance: expect.stringContaining("currently idle"),
  });
  const row = async () => (await tools.use("list_agent_subscriptions")).subscriptions;
  const known = { agentId, serverId, title: "Child", targetWaitingOn: 0, boundToParent: false };
  await expect.poll(row).toEqual([{ ...known, targetStatus: "idle", createdAt: expect.any(String) }]);
  expect(await waits()).toEqual([0, 0]);

  await tools.use("send_agent_prompt", { serverId, agentId, prompt });
  // Other hosts only hear of what an agent waits for on its own host.
  await expect.poll(waits, { timeout: 10000 }).toEqual([1, 0]);
  await expect.poll(row).toMatchObject([{ targetStatus: "running" }]);
  await finish();
  await expect.poll(() => newsOf(a).length, { timeout: 10000 }).toBe(1);
  await expect.poll(waits).toEqual([0, 0]);

  const stop = () => tools.use("unsubscribe_agent", { serverId, agentId: agentId.slice(0, 7) });
  expect(await stop()).toEqual({ unsubscribed: true, agentId, serverId });
  // Nothing is asked there, so the short form stays as it is.
  expect(await stop()).toEqual({ unsubscribed: false, agentId: agentId.slice(0, 7), serverId });
  expect(await row()).toEqual([]);
  await destination.client.sendMessage(agentId, "Say hello");
  await destination.client.waitForFinish(agentId, 10000);

  // An agent that is archived is not followed any more. What its follower hears first depends on what is faster.
  const made = await tools.use("create_agent", {
    serverId,
    workspaceId: remoteWorkspace.id,
    provider: MODEL,
    title: "Busy",
    initialPrompt: "Run the command `sleep 30`",
    detached: true,
    subscribe: true,
  });
  expect(made).toMatchObject({ detached: true, subscribed: true });
  await expect.poll(waits, { timeout: 10000 }).toEqual([1, 0]);
  await destination.client.archiveAgent(String(made.agentId));
  await expect.poll(() => newsOf(a)[1], { timeout: 10000 }).toContain(`Agent ${made.agentId} (Busy) `);
  await expect.poll(() => readSavedSubscriptions(a.paseoHome), { timeout: 10000 }).toEqual([]);
  expect(await text("subscribe_agent", { serverId, agentId: made.agentId })).toBe(`Agent ${made.agentId} is archived`);
});
