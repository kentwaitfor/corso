// From Paseo 0.22.4, packages/server/src/server/connected-hosts/hosts.e2e.test.ts: what agents do with their tools on
// another host. Changed: the agents are those of the stand-ins for Codex and OpenCode instead of agents inside the
// daemon, so the modes have Codex's names, and the mode that only the other host knows is one of an ACP provider there.
// The last test is our own.
import path from "node:path";
import { afterEach, expect, test } from "vitest";
import { owner } from "../../support/agent-tools.ts";
import { api, cleanup, daemon, hostWire, online, undo } from "../../support/connected-hosts.ts";

const ACP = path.join(import.meta.dirname, "..", "..", "stand-ins", "acp-with-modes.cjs");
const MODEL = "codex/gpt-5.4-mini";

afterEach(undo);

test("a background caller's MCP and SDK children and workspaces on B are background unless it overrides", async () => {
  const a = await daemon();
  const b = await daemon();
  const { paseo } = await api(a);
  await paseo.hosts.add({ connection: `127.0.0.1:${b.port}`, label: "Fleet B" });
  const serverId = (await online(paseo)).hosts[0]!.serverId!;
  const workspace = await paseo.workspaces.create({ source: { kind: "directory", path: a.workDir } });
  const parent = await workspace.agents.create({
    config: { provider: MODEL },
    title: "Background parent",
    background: true,
  });
  const tools = await owner(a, parent.id);
  const hidden = await tools.use("create_workspace", {
    serverId,
    isolation: "local",
    path: b.workDir,
    title: "Inherited workspace",
  });
  const child = {
    serverId,
    workspaceId: hidden.workspaceId,
    provider: MODEL,
    initialPrompt: "Summarize",
  };
  const helper = await tools.use("create_agent", { ...child, title: "Inherited helper" });
  const visible = await tools.use("create_agent", { ...child, title: "Visible helper", background: false });

  const bApi = await api(b);
  const workspaces = await bApi.client.fetchWorkspaces({ includeBackground: true });
  expect(workspaces.entries.find((entry) => entry.id === hidden.workspaceId)).toMatchObject({
    background: true,
  });
  const snapshot = async (agentId: unknown) => (await bApi.paseo.agents.ref(String(agentId)).refresh())?.agent;
  expect(await snapshot(helper.agentId)).toMatchObject({ background: true });
  expect((await snapshot(visible.agentId))?.background).toBeUndefined();

  const sdkChild = await bApi.paseo.workspaces.ref(String(hidden.workspaceId)).agents.create({
    config: { provider: MODEL },
    title: "SDK helper",
    parent,
  });
  expect(sdkChild.current()).toMatchObject({ background: true });
});

test("remote top-level sends set the mode through the existing RPC before sending", async () => {
  const a = await daemon();
  const b = await daemon();
  const wire = await hostWire(b);
  const origin = await api(a);
  const destination = await api(b);
  await origin.paseo.hosts.add({ connection: wire.connection });
  const serverId = (await online(origin.paseo)).hosts[0]!.serverId!;
  const workspace = await destination.paseo.workspaces.create({
    source: { kind: "directory", path: b.workDir },
  });
  const agent = await workspace.agents.create({
    config: { provider: MODEL, modeId: "auto" },
    title: "Human mode recipient",
  });
  const tools = await owner(a);
  const to = { serverId, agentId: agent.id };
  await tools.use("send_agent_prompt", { ...to, prompt: "Human task", sessionMode: "full-access" });
  expect((await destination.client.fetchAgent(agent.id))?.agent.currentModeId).toBe("full-access");
  const requests = wire.frames
    .filter((frame) => frame.direction === "toB" && !frame.binary)
    .flatMap((frame) => {
      const outer = JSON.parse(frame.bytes.toString());
      if (outer.type !== "session" || outer.message.type !== "hosts.route.frame.request") return [];
      const inner = JSON.parse(outer.message.data);
      return inner.type === "session" ? [inner.message] : [];
    })
    .filter(({ type }) => type === "set_agent_mode_request" || type === "send_agent_message_request");
  expect(requests.map((message) => message.type)).toEqual([
    "set_agent_mode_request",
    "send_agent_message_request",
  ]);
  expect(requests[1]).not.toHaveProperty("sessionMode");
  const queued = await tools.use("send_agent_prompt", {
    ...to,
    prompt: "Queued human task",
    activeTurnBehavior: "queue",
  });
  expect(queued).toMatchObject({
    success: true,
    deliveryStatus: "queued",
    guidance: expect.stringContaining(
      "A separate steer or interrupt sends its own prompt and leaves this prompt queued.",
    ),
  });
});

test("a remote child without a mode starts in its same-provider caller's mode", async () => {
  const a = await daemon({ mcpEnabled: true });
  const b = await daemon({ opencode: true });
  const origin = await api(a);
  const destination = await api(b);
  await origin.paseo.hosts.add({ connection: `127.0.0.1:${b.port}` });
  const serverId = (await online(origin.paseo)).hosts[0]!.serverId!;
  const workspace = await origin.paseo.workspaces.create({
    source: { kind: "directory", path: a.workDir },
  });
  const remoteWorkspace = await destination.paseo.workspaces.create({
    source: { kind: "directory", path: b.workDir },
  });
  const parent = await workspace.agents.create({
    config: { provider: MODEL, modeId: "full-access" },
    title: "Mode parent",
  });
  const tools = await owner(a, parent.id);
  const remoteMode = async (provider: string, settings?: { modeId: string }) => {
    const { agentId } = await tools.use("create_agent", {
      serverId,
      workspaceId: remoteWorkspace.id,
      provider,
      title: "Mode child",
      initialPrompt: "Report your mode",
      settings,
    });
    return (await destination.client.fetchAgent(String(agentId)))?.agent.currentModeId;
  };

  expect(await remoteMode(MODEL)).toBe("full-access");
  expect(await remoteMode(MODEL, { modeId: "auto" })).toBe("auto");
  // Another provider's modes are unknown here, so the destination applies its own default.
  expect(await remoteMode("opencode/stand-in/small")).toBe("build");
});

test("a constrained caller leaves remote agent modes to its harness and the destination host", async () => {
  const a = await daemon({ mcpEnabled: true });
  const b = await daemon({
    providerOverrides: {
      moded: { extends: "acp", label: "Moded", command: [process.execPath, ACP] },
    },
  });
  const origin = await api(a);
  const destination = await api(b);
  await origin.paseo.hosts.add({ connection: `127.0.0.1:${b.port}` });
  const serverId = (await online(origin.paseo)).hosts[0]!.serverId!;
  const workspace = await origin.paseo.workspaces.create({
    source: { kind: "directory", path: a.workDir },
  });
  const remoteWorkspace = await destination.paseo.workspaces.create({
    source: { kind: "directory", path: b.workDir },
  });
  const parent = await workspace.agents.create({
    config: { provider: MODEL, modeId: "auto" },
    title: "Constrained parent",
  });
  const tools = await owner(a, parent.id);

  const created = await tools.use("create_agent", {
    serverId,
    workspaceId: remoteWorkspace.id,
    provider: "moded/m1",
    title: "Remote child",
    initialPrompt: "Reply with OK",
    settings: { modeId: "code" },
  });
  expect(created).toMatchObject({ type: "moded", currentModeId: "code" });

  const unrelated = await remoteWorkspace.agents.create({
    config: { provider: "moded/m1", modeId: "ask" },
    title: "Remote agent",
  });
  await tools.use("send_agent_prompt", {
    serverId,
    agentId: unrelated.id,
    prompt: "Go",
    sessionMode: "code",
  });
  await expect
    .poll(async () => (await destination.client.fetchAgent(unrelated.id))?.agent.currentModeId, {
      timeout: 15000,
    })
    .toBe("code");
});

test("each tool that takes a host works there, and tells what goes wrong", async () => {
  const a = await daemon();
  const b = await daemon();
  const origin = await api(a);
  const destination = await api(b);
  const saved = await origin.paseo.hosts.add({ connection: `127.0.0.1:${b.port}`, label: "B" });
  const directory = await online(origin.paseo);
  const serverId = directory.hosts[0]!.serverId!;
  const tools = await owner(a);
  expect(await tools.use("list_hosts")).toMatchObject({
    self: { serverId: directory.self.serverId },
    hosts: [expect.objectContaining({ serverId, label: "B" })],
  });
  const failure = async (name: string, args: Record<string, unknown>) => {
    const result = await tools.call(name, args);
    expect(result.isError).toBe(true);
    const text = result.content.map((part) => part.text).join("");
    // Ids and times are other ones each time.
    return text.replaceAll(serverId, "<b>").replaceAll(saved.registrationId, "<saved>");
  };

  const made = await tools.use("create_workspace", { serverId, isolation: "local", path: b.workDir, title: "There" });
  const at = { serverId, workspaceId: made.workspaceId };
  expect(await tools.use("list_workspaces", { serverId })).toMatchObject({
    serverId,
    totalCount: 1,
    hasMore: false,
    workspaces: [expect.objectContaining({ workspaceId: made.workspaceId })],
  });
  expect(await tools.use("inspect_workspace", at)).toMatchObject({ ...at, cwd: b.workDir });
  expect(await tools.use("update_workspace", { ...at, title: "New", metadata: { team: "infra" } })).toMatchObject({
    ...at,
    title: "New",
  });
  const workspaces = await destination.client.fetchWorkspaces();
  expect(workspaces.entries[0]).toMatchObject({ title: "New", metadata: { team: "infra" } });

  const agent = await tools.use("create_agent", {
    ...at,
    title: "Child",
    provider: MODEL,
    initialPrompt: "Respond with exactly: THERE",
    settings: { modeId: "auto" },
  });
  const agentId = String(agent.agentId);
  expect(agent).toMatchObject({ ...at, type: "codex", cwd: b.workDir, currentModeId: "auto", subscribed: false });
  await destination.client.waitForFinish(agentId, 10000);
  const short = { serverId, agentId: agentId.slice(0, 7) };
  expect(await tools.use("get_agent_status", short)).toMatchObject({
    serverId,
    status: "idle",
    snapshot: { id: agentId, title: "Child", cwd: b.workDir },
  });
  expect(await tools.use("get_agent_activity", short)).toMatchObject({
    serverId,
    agentId,
    currentModeId: "auto",
    content: expect.stringContaining("THERE"),
  });
  expect(await tools.use("list_agents", { serverId })).toMatchObject({
    serverId,
    totalCount: 1,
    agents: [expect.objectContaining({ agentId, title: "Child" })],
  });
  expect(await tools.use("list_agents")).toMatchObject({ serverId: directory.self.serverId, totalCount: 0 });

  const failures = [
    await failure("get_agent_status", { serverId, agentId: "nobody" }),
    await failure("send_agent_prompt", { serverId, agentId: "nobody", prompt: "Go" }),
    await failure("inspect_workspace", { serverId, workspaceId: "nowhere" }),
    await failure("inspect_workspace", { serverId }),
    await failure("update_workspace", at),
    await failure("create_workspace", { serverId, isolation: "managed", path: b.workDir }),
    await failure("create_agent", { serverId, provider: MODEL, title: "Lost", initialPrompt: "Go" }),
    await failure("create_agent", { ...at, provider: "nobody/none", title: "Lost", initialPrompt: "Go" }),
    await failure("list_agents", { serverId: "unknown" }),
  ];
  await origin.paseo.hosts.update(saved.registrationId, { enabled: false });
  failures.push(await failure("list_agents", { serverId }));
  expect(failures).toMatchInlineSnapshot(`
    [
      "{"serverId":"<b>","error":"Agent nobody not found"}",
      "{"serverId":"<b>","error":"Agent nobody not found"}",
      "{"serverId":"<b>","error":"Workspace nowhere not found"}",
      "{"serverId":"<b>","error":"workspaceId is required when targeting a remote host"}",
      "{"serverId":"<b>","error":"Specify at least one field to update: title or metadata"}",
      "{"serverId":"<b>","error":"path cannot be set when isolation is managed"}",
      "{"serverId":"<b>","error":"[\\n  {\\n    \\"expected\\": \\"string\\",\\n    \\"code\\": \\"invalid_type\\",\\n    \\"path\\": [\\n      \\"workspaceId\\"\\n    ],\\n    \\"message\\": \\"Invalid input: expected string, received undefined\\"\\n  }\\n]"}",
      "{"serverId":"<b>","error":"Provider nobody is not configured"}",
      "{"serverId":"unknown","error":"Unknown host unknown","code":"host_unknown"}",
      "{"serverId":"<b>","error":"Enable host <b> before using it","code":"host_disabled"}",
    ]
  `);
});
