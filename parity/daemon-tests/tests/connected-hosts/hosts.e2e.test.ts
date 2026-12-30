// From Paseo 0.22.4, packages/server/src/server/connected-hosts/hosts.e2e.test.ts. The daemons are programs here, so a
// long history is written while the daemon is stopped, and a daemon that starts late is one whose door opens late. The
// tests of what is inside the original are in the Rust daemon's own tests: those of `channels.rs`, and the limit of saved
// hosts in `corso-core`.
import { randomBytes } from "node:crypto";
import { once } from "node:events";
import { mkdir, readFile, stat, writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import { connect, createServer as createTcpServer } from "node:net";
import { basename, dirname, join } from "node:path";
import { inflateRawSync } from "node:zlib";
import { createPaseoApi } from "@getpaseo/client";
import { DaemonClient } from "@getpaseo/client/internal/daemon-client";
import { createHostChannelTransport, createHostClient } from "@getpaseo/client/node";
import {
  decodeHostRouteFrame,
  encodeTerminalStreamFrame,
  TerminalStreamOpcode,
} from "@getpaseo/protocol/binary-frames/index";
import { CLIENT_CAPS } from "@getpaseo/protocol/client-capabilities";
import { hashSync } from "bcryptjs";
import { afterEach, expect, test } from "vitest";
import { WebSocket, WebSocketServer } from "ws";
import { runPaseoCli } from "../../support/cli.ts";
import { api, cleanup, daemon, hostWire, online, RoutePeer, undo } from "../../support/connected-hosts.ts";
import { DaemonClient as LocalDaemonClient } from "../../support/daemon-client.ts";
import type { TestDaemon } from "../../support/daemon-program.ts";
import { createContextWithTimelines } from "../../support/saved-timeline.ts";

afterEach(undo);

/** A daemon with an agent whose history has so many messages. */
async function withHistory(text: string, count: number): Promise<{ b: TestDaemon; agent: { id: string } }> {
  const messages = Array.from({ length: count }, () => ({ type: "user_message" as const, text }));
  const { daemon: b, agentIds, cleanup: close } = await createContextWithTimelines([messages]);
  cleanup.push(close);
  return { b, agent: { id: agentIds[0]! } };
}

test("SDK saves unreachable hosts, rejects syntax and preserves source identity without exposing secrets", async () => {
  const a = await daemon();
  const { paseo } = await api(a);
  await expect(paseo.hosts.add({ connection: "ssh://-bad" })).rejects.toMatchObject({
    code: "invalid_connection",
  });
  for (const connection of [
    "alice:example-secret@localhost:6767",
    "not-a-scheme://localhost:6767",
    "localhost/path:6767",
  ]) {
    const failure = await paseo.hosts.add({ connection }).catch((error: unknown) => error);
    expect(failure).toMatchObject({ code: "invalid_connection" });
    expect(String(failure)).not.toContain("example-secret");
    expect((await paseo.hosts.list()).hosts).toEqual([]);
  }
  const saved = await paseo.hosts.add({
    connection: "tcp://127.0.0.1:1?password=private-secret",
    label: "Unavailable",
    metadata: { team: "infra" },
    sourceKey: "stable",
  });
  expect(saved).toMatchObject({
    registrationId: expect.stringMatching(/^hst_/),
    serverId: null,
    label: "Unavailable",
    source: { id: "owner", key: "stable" },
    metadata: { team: "infra" },
    enabled: true,
  });
  expect(JSON.stringify(await paseo.hosts.list())).not.toContain("private-secret");
  await paseo.hosts.update(saved.registrationId, { enabled: false });
  expect(
    await paseo.hosts.add({
      connection: "tcp://127.0.0.1:1?password=private-secret",
      label: "Unavailable",
      metadata: { team: "infra" },
      sourceKey: "stable",
    }),
  ).toMatchObject({ registrationId: saved.registrationId, enabled: false, status: "disabled" });
  await expect(
    paseo.hosts.add({ connection: "127.0.0.1:2", sourceKey: "stable" }),
  ).rejects.toMatchObject({ code: "source_conflict" });
  await paseo.hosts.remove(saved.registrationId);
  expect((await paseo.hosts.list()).hosts).toEqual([]);
});

test("ordinary routed APIs isolate scopes and enforce one-hop, disable and origin disposal", async () => {
  const b = await daemon();
  const wire = await hostWire(b);
  const a = await daemon();
  const { paseo } = await api(a);
  const observation = paseo.hosts.observe();
  expect((await observation.ready).hosts).toEqual([]);
  const saved = await paseo.hosts.add({ connection: wire.connection, label: "B" });
  const directory = await online(paseo);
  const serverId = directory.hosts[0]!.serverId!;
  const first = await paseo.hosts.client(serverId);
  const second = await paseo.hosts.client(serverId);
  expect(wire.connections()).toBe(1);
  expect(wire.active()).toBe(1);
  const workspaces = await second.workspaces.list({ subscribe: {} });
  expect(workspaces.entries).toEqual([]);
  await first.dispose();
  expect(wire.active()).toBe(1);
  expect((await second.workspaces.list()).entries).toEqual([]);
  await expect(second.hosts.client(directory.self.serverId)).rejects.toMatchObject({
    code: "unsupported_capability",
  });
  await paseo.hosts.update(saved.registrationId, { enabled: false });
  await expect(paseo.hosts.client(serverId)).rejects.toMatchObject({ code: "host_disabled" });
  await paseo.hosts.update(saved.registrationId, { enabled: true });
  await online(paseo);
  await expect
    .poll(
      async () => {
        try {
          return (await second.workspaces.list()).entries.length;
        } catch {
          return -1;
        }
      },
      { timeout: 20000 },
    )
    .toBe(0);
  expect(wire.connections()).toBe(2);
  expect(wire.active()).toBe(1);
  await second.dispose();
  expect(wire.active()).toBe(1);
  await observation.release();
  await paseo.dispose();
});

test("routed APIs receive archive warnings, so a non-forced archive keeps a non-empty directory", async () => {
  const b = await daemon();
  const wire = await hostWire(b);
  const local = new LocalDaemonClient({
    url: `ws://127.0.0.1:${b.port}/ws`,
    capabilities: {
      [CLIENT_CAPS.workspaceArchiveWarnings]: true,
      [CLIENT_CAPS.projectlessWorkspaces]: true,
    },
  });
  cleanup.push(() => local.close());
  await local.connect();
  const created = await local.createWorkspace({ source: { kind: "managed_directory" } });
  const workspaceId = created.workspace!.id;
  await writeFile(join(created.workspace!.workspaceDirectory, "notes.md"), "keep\n");
  const a = await daemon();
  const { paseo } = await api(a);
  await paseo.hosts.add({ connection: wire.connection, label: "B" });
  const remote = await paseo.hosts.client((await online(paseo)).hosts[0]!.serverId!);

  const blocked = await remote.workspaces.archive(workspaceId);
  expect(blocked.archivedAt).toBeNull();
  expect(blocked.warnings?.map((warning) => warning.code)).toEqual(["directory.not_empty"]);
  expect(await readFile(join(created.workspace!.workspaceDirectory, "notes.md"), "utf8")).toBe(
    "keep\n",
  );

  const forced = await remote.workspaces.archive(workspaceId, { force: true });
  expect(forced.archivedAt).toBeTruthy();
  await remote.dispose();
});

test("routed authority isolates simultaneous sessions and preserves ordinary permission RPC errors", async () => {
  const b = await daemon();
  const a = await daemon();
  const owner = await api(a);
  await owner.paseo.hosts.add({ connection: `127.0.0.1:${b.port}` });
  const directory = await online(owner.paseo);
  const serverId = directory.hosts[0]!.serverId!;
  const viewerClient = createHostClient(`127.0.0.1:${a.port}`, {
    clientId: "overlapping",
    sessionPermissions: ["daemon.read", "workspace.read"],
    reconnect: { enabled: false },
  });
  await viewerClient.connect();
  const viewer = createPaseoApi(viewerClient);
  cleanup.push(async () => {
    await viewer.dispose();
    await viewerClient.close();
  });
  const remote = await viewer.hosts.client(serverId);
  expect((await remote.workspaces.list()).entries).toEqual([]);
  await expect(
    remote.workspaces.create({ source: { kind: "directory", path: b.paseoHome } }),
  ).rejects.toMatchObject({ code: "access_denied" });
  await expect(viewer.hosts.add({ connection: "127.0.0.1:1" })).rejects.toMatchObject({
    code: "permission_denied",
  });
  expect((await owner.paseo.hosts.list()).hosts).toHaveLength(1);
  const directClient = createHostClient(`127.0.0.1:${b.port}`, {
    clientId: crypto.randomUUID(),
    sessionPermissions: ["daemon.read", "workspace.read"],
    reconnect: { enabled: false },
  });
  await directClient.connect();
  const direct = createPaseoApi(directClient);
  cleanup.push(async () => {
    await direct.dispose();
    await directClient.close();
  });
  const input = { source: { kind: "directory" as const, path: b.workDir } };
  const directError = (await direct.workspaces.create(input).catch((error: unknown) => error)) as {
    code: string;
  };
  const remoteError = (await remote.workspaces.create(input).catch((error: unknown) => error)) as {
    code: string;
  };
  expect(directError.code).toBe("access_denied");
  expect(remoteError.code).toBe(directError.code);
  await remote.dispose();
});

test("distinct origin sessions cannot collide through a caller-selected route scope, including terminal binary output", async () => {
  const b = await daemon();
  const wire = await hostWire(b);
  const a = await daemon();
  const admin = await api(a);
  await admin.paseo.hosts.add({ connection: wire.connection });
  const serverId = (await online(admin.paseo)).hosts[0]!.serverId!;
  const remote = await admin.paseo.hosts.client(serverId);
  const workspace = await remote.workspaces.create({
    source: { kind: "directory", path: b.workDir },
  });
  const one = await workspace.terminals.create({
    command: process.execPath,
    args: ["-e", "process.stdin.on('data', data => process.stdout.write(data))"],
    name: "First",
  });
  const two = await workspace.terminals.create({
    command: process.execPath,
    args: ["-e", "process.stdin.on('data', data => process.stdout.write(data))"],
    name: "Second",
  });
  const firstOrigin = await api(a);
  const secondOrigin = await api(a);
  const first = await RoutePeer.open(firstOrigin.client, serverId);
  const second = await RoutePeer.open(secondOrigin.client, serverId);
  await first.subscribeTerminal(one.id);
  await second.subscribeTerminal(two.id);
  expect(wire.connections()).toBe(1);
  first.input("FIRST_ONLY\n");
  second.input("SECOND_ONLY\n");
  await expect.poll(() => first.output(), { timeout: 15000 }).toContain("FIRST_ONLY");
  await expect.poll(() => second.output(), { timeout: 15000 }).toContain("SECOND_ONLY");
  expect(first.output()).not.toContain("SECOND_ONLY");
  expect(second.output()).not.toContain("FIRST_ONLY");
  const firstBytes = new Uint8Array([0, 255, 128, 173]);
  const secondBytes = new Uint8Array([173, 128, 255, 0]);
  const paths = await Promise.all([
    first.upload("first.bin", firstBytes),
    second.upload("second.bin", secondBytes),
  ]);
  expect((await readFile(paths[0]!)).equals(firstBytes)).toBe(true);
  expect((await readFile(paths[1]!)).equals(secondBytes)).toBe(true);

  const unwrapped = wire.frames.map((frame) => {
    if (
      frame.binary &&
      frame.bytes.length > 4 &&
      frame.bytes[0] === 0x31 &&
      (frame.bytes[3]! & 0x07) === 0x07
    ) {
      return {
        binary: frame.bytes[2] === 1,
        bytes: inflateRawSync(frame.bytes.subarray(4)),
      };
    }
    return frame;
  });
  const binary = unwrapped.filter((frame) => frame.binary);
  expect(binary.length).toBeGreaterThan(0);
  expect(binary.every((frame) => decodeHostRouteFrame(frame.bytes) !== null)).toBe(true);
  expect(
    binary.some((frame) => {
      const payload = decodeHostRouteFrame(frame.bytes)!.payload;
      return Buffer.from(payload).equals(
        encodeTerminalStreamFrame({
          opcode: TerminalStreamOpcode.Input,
          slot: 0,
          payload: "FIRST_ONLY\n",
        }),
      );
    }),
  ).toBe(true);
  const json = unwrapped
    .filter((frame) => !frame.binary)
    .map((frame) => JSON.parse(frame.bytes.toString()));
  expect(json.filter((frame) => frame.type === "hello")).toHaveLength(1);
  expect(json.some((frame) => frame.message?.type === "hosts.link.open.request")).toBe(true);
  expect(
    json.some((frame) => frame.message?.binary === true || frame.message?.payload?.binary === true),
  ).toBe(false);
  await first.close();
  second.input("STILL_SECOND\n");
  await expect.poll(() => second.output(), { timeout: 15000 }).toContain("STILL_SECOND");
  await second.close();
  await one.kill();
  await two.kill();
  await remote.dispose();
});

test("identity discovery failures remain inspectable and changing a pinned destination requires explicit replacement", async () => {
  const a = await daemon();
  const b = await daemon();
  const c = await daemon();
  const { paseo } = await api(a);
  const self = await paseo.hosts.add({ connection: `127.0.0.1:${a.port}` });
  await expect
    .poll(async () => (await paseo.hosts.list()).hosts[0]!.error?.code, { timeout: 15000 })
    .toBe("self_host");
  expect((await paseo.hosts.list()).hosts[0]!.serverId).toBe(a.serverId);
  await paseo.hosts.remove(self.registrationId);
  const original = await paseo.hosts.add({ connection: `127.0.0.1:${b.port}` });
  const bId = (await online(paseo)).hosts[0]!.serverId;
  const duplicate = await paseo.hosts.add({ connection: `ws://127.0.0.1:${b.port}/ws` });
  await expect
    .poll(async () => (await paseo.hosts.list()).hosts[1]!.error?.code, { timeout: 15000 })
    .toBe("duplicate_host");
  expect((await paseo.hosts.list()).hosts[1]!.serverId).toBe(bId);
  await paseo.hosts.remove(duplicate.registrationId);
  await paseo.hosts.update(original.registrationId, { connection: `127.0.0.1:${c.port}` });
  await expect
    .poll(async () => (await paseo.hosts.list()).hosts[0]!.error?.code, { timeout: 15000 })
    .toBe("server_id_mismatch");
  expect((await paseo.hosts.list()).hosts[0]!.serverId).toBe(bId);
  await paseo.hosts.update(original.registrationId, {
    connection: `127.0.0.1:${c.port}`,
    replaceIdentity: true,
  });
  expect((await online(paseo)).hosts[0]!.serverId).toBe(c.serverId);
});

test("disabled host configuration and source survive a fresh daemon instance", async () => {
  const a = await daemon();
  const { paseo } = await api(a);
  const host = await paseo.hosts.add({
    connection: "tcp://127.0.0.1:1?password=secret",
    label: "Persistent",
    metadata: { team: "infra" },
    sourceKey: "stable",
  });
  await paseo.hosts.update(host.registrationId, { enabled: false });
  // Windows exposes inherited ACLs, not POSIX owner/group/other mode bits.
  if (process.platform !== "win32")
    expect((await stat(join(a.paseoHome, "hosts.json"))).mode & 0o777).toBe(0o600);
  await a.restart();
  const next = await api(a);
  expect((await next.paseo.hosts.list()).hosts).toEqual([
    expect.objectContaining({
      registrationId: host.registrationId,
      label: "Persistent",
      metadata: { team: "infra" },
      source: { id: "owner", key: "stable" },
      enabled: false,
      status: "disabled",
    }),
  ]);
});

test("server plugins use ordinary remote SDK operations and retain qualified source ownership on B", async () => {
  const b = await daemon();
  const a = await daemon();
  const { paseo, client } = await api(a);
  await paseo.hosts.add({ connection: `127.0.0.1:${b.port}` });
  const serverId = (await online(paseo)).hosts[0]!.serverId!;
  const directory = join(a.workDir, "host-plugin");
  await mkdir(directory);
  await writeFile(
    join(directory, "paseo-plugin.json"),
    JSON.stringify({
      id: "connected-host-test",
      requirements: { paseo: ">=0.14.0" },
    }),
  );
  await writeFile(
    join(directory, "index.server.ts"),
    `
import { defineRpc } from "@getpaseo/plugin";
import { z } from "zod";
const operate = defineRpc({ name: "operate", input: z.object({ serverId: z.string(), path: z.string() }), output: z.object({ workspaceId: z.string(), registrationId: z.string(), sourceId: z.string() }) });
export default function contribute(server) {
  server.handle(operate, async (input, context) => {
    const remote = await context.paseo.hosts.client(input.serverId);
    try {
      const workspace = await remote.workspaces.create({ source: { kind: "directory", path: input.path }, title: "Plugin remote workspace" });
      const host = await remote.hosts.add({ connection: "127.0.0.1:1", sourceKey: "plugin-stable", metadata: { team: "plugin" } });
      return { workspaceId: workspace.id, registrationId: host.registrationId, sourceId: host.source.id };
    } finally { await remote.dispose(); }
  });
  return () => {};
}`,
  );
  await client.patchDaemonConfig({ pluginsEnabled: true });
  await client.installDirectoryPlugin(directory);
  const result = await client.invokePluginRpc("connected-host-test", "operate", {
    serverId,
    path: b.workDir,
  });
  expect(result).toEqual({
    workspaceId: expect.stringMatching(/^wks_/),
    registrationId: expect.stringMatching(/^hst_/),
    sourceId: `route:owner:${a.serverId}:plugin%3Aconnected-host-test`,
  });
  const direct = await api(b);
  expect((await direct.paseo.workspaces.list()).entries).toHaveLength(1);
  expect((await direct.paseo.hosts.list()).hosts[0]).toMatchObject({
    source: {
      id: `route:owner:${a.serverId}:plugin%3Aconnected-host-test`,
      key: "plugin-stable",
    },
    metadata: { team: "plugin" },
  });
  await client.removePlugin("connected-host-test");
  expect((await direct.paseo.workspaces.list()).entries).toHaveLength(1);
});

test("CLI host commands manage the selected daemon and emit secret-free structured output", async () => {
  const a = await daemon();
  const cli = async (...args: string[]) => {
    const { exitCode, stdout, stderr } = await runPaseoCli({ daemon: a, args: ["host", ...args, "--json"] });
    if (exitCode !== 0) throw Object.assign(new Error("The command failed"), { stderr });
    return JSON.parse(stdout);
  };
  const malformed = await cli("add", "alice:example-secret@localhost:6767").catch(
    (error: unknown) => error,
  );
  expect(malformed).toHaveProperty("stderr");
  expect((malformed as { stderr: string }).stderr).toContain("invalid_connection");
  expect((malformed as { stderr: string }).stderr).not.toContain("example-secret");
  expect(await cli("ls")).toEqual([]);
  const saved = await cli(
    "add",
    "tcp://127.0.0.1:1?password=cli-secret",
    "--label",
    "CLI host",
    "--meta",
    "team=infra",
  );
  expect(saved).toMatchObject({
    label: "CLI host",
    metadata: { team: "infra" },
    registrationId: expect.stringMatching(/^hst_/),
  });
  expect(JSON.stringify(await cli("ls"))).not.toContain("cli-secret");
  expect(
    await cli(
      "update",
      saved.registrationId,
      "--meta",
      "team=tools",
      "--meta",
      "other=value",
      "--remove-meta",
      "team",
    ),
  ).toMatchObject({ metadata: { other: "value" } });
  expect(await cli("disable", saved.registrationId)).toMatchObject({
    status: "disabled",
    enabled: false,
  });
  expect(await cli("inspect", saved.registrationId)).toMatchObject({
    enabled: false,
    targetDescription: "tcp://127.0.0.1:1",
  });
  expect(await cli("enable", saved.registrationId)).toMatchObject({ enabled: true });
  await cli("rm", saved.registrationId);
  expect(await cli("ls")).toEqual([]);
}, 60000);

test("resuming an A session with narrower grants terminates existing routes and restores observations with current authority", async () => {
  const b = await daemon();
  const a = await daemon();
  const admin = await api(a);
  await admin.paseo.hosts.add({ connection: `127.0.0.1:${b.port}` });
  const serverId = (await online(admin.paseo)).hosts[0]!.serverId!;
  const origin = createHostClient(`127.0.0.1:${a.port}`, {
    clientId: "resumed-authority",
    reconnect: { enabled: false },
  });
  await origin.connect();
  const paseo = createPaseoApi(origin);
  cleanup.push(async () => {
    await paseo.dispose();
    await origin.close();
  });
  const remote = await paseo.hosts.client(serverId);
  const observed = await remote.workspaces.list({ subscribe: {} });
  const snapshots: unknown[] = [];
  observed.subscription.subscribe({
    snapshot: (snapshot) => snapshots.push(snapshot),
    update() {},
  });
  const restricted = createHostClient(`127.0.0.1:${a.port}`, {
    clientId: "resumed-authority",
    sessionPermissions: ["daemon.read", "workspace.read"],
    reconnect: { enabled: false },
  });
  await restricted.connect();
  cleanup.push(() => restricted.close());
  await expect.poll(() => snapshots.length, { timeout: 15000 }).toBe(2);
  await expect(
    remote.workspaces.create({ source: { kind: "directory", path: b.workDir } }),
  ).rejects.toMatchObject({ code: "access_denied" });
  expect((await remote.workspaces.list()).entries).toEqual([]);
  await remote.dispose();
});

test("old capabilities fail before execution and authentication errors recover through credential replacement", async () => {
  const http = createServer();
  const ws = new WebSocketServer({ server: http });
  const operations: string[] = [];
  ws.on("connection", (socket) =>
    socket.on("message", (data) => {
      const frame = JSON.parse(data.toString());
      if (frame.type === "hello")
        socket.send(
          JSON.stringify({
            type: "session",
            message: {
              type: "status",
              payload: {
                status: "server_info",
                serverId: "srv_old",
                hostname: "old",
                version: "0.1.0",
              },
            },
          }),
        );
      else if (frame.type === "session") operations.push(frame.message.type);
    }),
  );
  http.listen(0, "127.0.0.1");
  await once(http, "listening");
  cleanup.push(async () => {
    for (const socket of ws.clients) socket.terminate();
    await new Promise<void>((resolve) => ws.close(() => resolve()));
    await new Promise<void>((resolve) => http.close(() => resolve()));
  });
  const address = http.address();
  if (!address || typeof address === "string") throw new Error("Missing old daemon port");
  const old = createHostClient(`127.0.0.1:${address.port}`, {
    clientId: "old-capability",
    reconnect: { enabled: false },
  });
  await old.connect();
  cleanup.push(() => old.close());
  await expect(createPaseoApi(old).hosts.add({ connection: "127.0.0.1:1" })).rejects.toMatchObject({
    code: "unsupported_capability",
  });
  expect(operations).toEqual([]);
  const a = await daemon();
  const { paseo } = await api(a);
  const registration = await paseo.hosts.add({ connection: `127.0.0.1:${address.port}` });
  await expect
    .poll(async () => (await paseo.hosts.list()).hosts[0]!.error?.code, { timeout: 15000 })
    .toBe("unsupported_capability");
  await expect(paseo.hosts.client("srv_old")).rejects.toMatchObject({
    code: "unsupported_capability",
  });
  expect(operations).toEqual([]);
  await paseo.hosts.remove(registration.registrationId);
  const b = await daemon({ config: { daemon: { auth: { password: hashSync("right-password", 4) } } } });
  const saved = await paseo.hosts.add({
    connection: `tcp://127.0.0.1:${b.port}?password=wrong-password`,
  });
  await expect
    .poll(async () => (await paseo.hosts.list()).hosts[0]!.error?.code, { timeout: 15000 })
    .toBe("authentication_failed");
  expect((await paseo.hosts.list()).hosts[0]).toMatchObject({
    status: "error",
    nextRetryAt: null,
  });
  expect(JSON.stringify(await paseo.hosts.list())).not.toContain("wrong-password");
  await paseo.hosts.update(saved.registrationId, {
    connection: `tcp://127.0.0.1:${b.port}?password=right-password`,
  });
  expect((await online(paseo)).hosts[0]!.serverId).toBe(b.serverId);
});

async function updatableDestination() {
  let features: { connectedHosts: boolean; hostMultiplexing: boolean } | undefined;
  let holding = false;
  const held: (() => void)[] = [];
  let connections = 0;
  const http = createServer();
  const ws = new WebSocketServer({ server: http });
  ws.on("connection", (socket) => {
    connections++;
    socket.on("message", (data) => {
      const frame = JSON.parse(data.toString());
      if (frame.type === "ping") socket.send(JSON.stringify({ type: "pong" }));
      if (frame.type !== "hello") return;
      const reply = () =>
        socket.send(
          JSON.stringify({
            type: "session",
            message: {
              type: "status",
              payload: {
                status: "server_info",
                serverId: "srv_updated",
                hostname: "updated",
                version: "0.12.0",
                ...(features ? { features } : {}),
              },
            },
          }),
        );
      if (holding) held.push(reply);
      else reply();
    });
  });
  http.listen(0, "127.0.0.1");
  await once(http, "listening");
  cleanup.push(async () => {
    for (const socket of ws.clients) socket.terminate();
    await new Promise<void>((resolve) => ws.close(() => resolve()));
    await new Promise<void>((resolve) => http.close(() => resolve()));
  });
  const address = http.address();
  if (!address || typeof address === "string") throw new Error("Missing destination port");
  return {
    port: address.port,
    connections: () => connections,
    hold: () => {
      holding = true;
    },
    update: () => {
      features = { connectedHosts: true, hostMultiplexing: true };
      holding = false;
      for (const reply of held.splice(0)) reply();
    },
  };
}

async function capabilityRetry(paseo: ReturnType<typeof createPaseoApi>): Promise<number> {
  let retryAt = "";
  await expect
    .poll(
      async () => {
        const row = (await paseo.hosts.list()).hosts[0];
        retryAt = row?.nextRetryAt ?? "";
        return row;
      },
      { timeout: 15000 },
    )
    .toMatchObject({
      status: "offline",
      nextRetryAt: expect.any(String),
      error: { code: "unsupported_capability" },
    });
  return Date.parse(retryAt);
}

test("a destination updated past unsupported_capability keeps its guidance while retrying and comes online, while duplicate_host stays terminal", async () => {
  const destination = await updatableDestination();
  const a = await daemon();
  const { paseo } = await api(a);
  const host = await paseo.hosts.add({ connection: `127.0.0.1:${destination.port}` });
  await capabilityRetry(paseo);
  destination.hold();
  await expect
    .poll(async () => (await paseo.hosts.list()).hosts[0], { timeout: 15000 })
    .toMatchObject({ status: "connecting", error: { code: "unsupported_capability" } });
  await expect(paseo.hosts.client("srv_updated")).rejects.toMatchObject({
    code: "unsupported_capability",
  });
  destination.update();
  expect((await online(paseo)).hosts[0]).toMatchObject({
    registrationId: host.registrationId,
    serverId: "srv_updated",
    nextRetryAt: null,
    error: null,
  });
  await paseo.hosts.add({ connection: `ws://127.0.0.1:${destination.port}/ws` });
  await expect
    .poll(async () => (await paseo.hosts.list()).hosts[1], { timeout: 15000 })
    .toMatchObject({ status: "error", nextRetryAt: null, error: { code: "duplicate_host" } });
});

test("disabling or removing a host cancels its pending capability retry", async () => {
  const destination = await updatableDestination();
  const a = await daemon();
  const { paseo } = await api(a);
  const host = await paseo.hosts.add({ connection: `127.0.0.1:${destination.port}` });
  let retryAt = await capabilityRetry(paseo);
  let connections = destination.connections();
  await paseo.hosts.update(host.registrationId, { enabled: false });
  await new Promise((resolve) => setTimeout(resolve, retryAt - Date.now() + 500));
  expect(destination.connections()).toBe(connections);
  await paseo.hosts.update(host.registrationId, { enabled: true });
  retryAt = await capabilityRetry(paseo);
  connections = destination.connections();
  await paseo.hosts.remove(host.registrationId);
  await new Promise((resolve) => setTimeout(resolve, retryAt - Date.now() + 500));
  expect(destination.connections()).toBe(connections);
});

test("an unreachable saved target becomes online after its daemon starts without being added again", async () => {
  const reservation = createServer();
  reservation.listen(0, "127.0.0.1");
  await once(reservation, "listening");
  const address = reservation.address();
  if (!address || typeof address === "string") throw new Error("Missing reserved port");
  await new Promise<void>((resolve) => reservation.close(() => resolve()));
  const a = await daemon();
  const { paseo } = await api(a);
  const host = await paseo.hosts.add({ connection: `127.0.0.1:${address.port}` });
  await expect
    .poll(async () => (await paseo.hosts.list()).hosts[0]!.status, { timeout: 15000 })
    .toBe("offline");
  const b = await daemon();
  const door = createTcpServer((socket) => {
    const inner = connect(b.port, "127.0.0.1");
    socket.on("error", () => inner.destroy());
    inner.on("error", () => socket.destroy());
    socket.pipe(inner).pipe(socket);
    cleanup.push(async () => socket.destroy());
  });
  door.listen(address.port, "127.0.0.1");
  await once(door, "listening");
  cleanup.push(async () => door.close());
  expect((await online(paseo)).hosts[0]).toMatchObject({
    registrationId: host.registrationId,
    serverId: b.serverId,
    status: "online",
    nextRetryAt: null,
    error: null,
  });
});

test("losing a sent mutation result retains ordinary errors, identifies the destination and never replays it", async () => {
  const b = await daemon();
  const a = await daemon();
  const { paseo, client } = await api(a);
  await paseo.hosts.add({ connection: `127.0.0.1:${b.port}` });
  const serverId = (await online(paseo)).hosts[0]!.serverId!;
  const remote = await paseo.hosts.client(serverId);
  const pending = remote.config.patch({ pluginsEnabled: false });
  const result = pending.catch((error: unknown) => error);
  await client.close();
  expect(await result).toMatchObject({
    code: "DAEMON_CONNECTION_LOST",
    outcome: "unknown",
    serverId,
  });
  await expect(remote.workspaces.list()).rejects.toMatchObject({
    code: "DAEMON_CONNECTION_LOST",
    serverId,
  });
  const direct = await api(b);
  await direct.client.close();
  const terminalFailure = (await direct.paseo.terminals
    .list()
    .catch((error: unknown) => error)) as Error;
  await expect(remote.terminals.list()).rejects.toThrow(terminalFailure.message);
  const creation = {
    source: { kind: "directory" as const, path: "/tmp" },
    workspaceId: "offline-never-created",
  };
  const creationFailure = (await direct.paseo.workspaces
    .create(creation)
    .catch((error: unknown) => error)) as Error;
  await expect(remote.workspaces.create(creation)).rejects.toThrow(creationFailure.message);
  await remote.dispose();
});

test("disposing an origin during routed handshake settles acquisition and closes only its pending session", async () => {
  const http = createServer();
  const ws = new WebSocketServer({ server: http });
  let connections = 0;
  let routeHello = false;
  let routeClosed = false;
  ws.on("connection", (socket) => {
    connections++;
    socket.on("message", (data) => {
      const frame = JSON.parse(data.toString());
      if (frame.type === "ping") socket.send(JSON.stringify({ type: "pong" }));
      if (frame.type === "hello")
        socket.send(
          JSON.stringify({
            type: "session",
            message: {
              type: "status",
              payload: {
                status: "server_info",
                serverId: "srv_pending",
                hostname: "pending",
                version: "0.12.0",
                features: {
                  connectedHosts: true,
                  hostMultiplexing: true,
                  ownedSubscriptions: true,
                },
              },
            },
          }),
        );
      if (frame.message?.type === "hosts.link.open.request")
        socket.send(
          JSON.stringify({
            type: "session",
            message: {
              type: "hosts.link.open.response",
              payload: { requestId: frame.message.requestId, routeId: "pending-channel" },
            },
          }),
        );
      if (frame.message?.type === "hosts.route.frame.request") routeHello = true;
      if (frame.message?.type === "hosts.route.close.request") routeClosed = true;
    });
  });
  http.listen(0, "127.0.0.1");
  await once(http, "listening");
  cleanup.push(async () => {
    for (const socket of ws.clients) socket.terminate();
    await new Promise<void>((resolve) => ws.close(() => resolve()));
    await new Promise<void>((resolve) => http.close(() => resolve()));
  });
  const address = http.address();
  if (!address || typeof address === "string") throw new Error("Missing pending endpoint port");
  const a = await daemon();
  const { paseo } = await api(a);
  await paseo.hosts.add({ connection: `127.0.0.1:${address.port}` });
  await online(paseo);
  const pending = paseo.hosts.client("srv_pending");
  const result = pending.catch((error: unknown) => error);
  await expect.poll(() => routeHello, { timeout: 15000 }).toBe(true);
  await paseo.dispose();
  expect(await result).toBeInstanceOf(Error);
  await expect.poll(() => routeClosed, { timeout: 15000 }).toBe(true);
  expect(ws.clients.size).toBe(1);
  expect(connections).toBe(1);
  routeClosed = false;
  const next = await api(a);
  await expect(next.paseo.hosts.client("srv_pending")).rejects.toMatchObject({
    code: "host_offline",
    serverId: "srv_pending",
  });
  await expect.poll(() => routeClosed, { timeout: 15000 }).toBe(true);
  expect(ws.clients.size).toBe(1);
  expect(connections).toBe(1);
  expect((await next.paseo.workspaces.list()).entries).toEqual([]);
  expect((await next.paseo.hosts.list()).hosts[0]?.status).toBe("online");
});

test("a resumed physical link re-admits every logical session under its current grant ceiling", async () => {
  const b = await daemon();
  const parent = createHostClient(`127.0.0.1:${b.port}`, { clientId: "physical-grants" });
  cleanup.push(() => parent.close());
  await parent.connect();
  const serverId = parent.getLastServerInfoMessage()!.serverId;
  const logical = new DaemonClient({
    url: "ws://logical/ws",
    clientId: "logical",
    transportFactory: createHostChannelTransport(parent, serverId, "logical", null, true),
  });
  cleanup.push(() => logical.close());
  const connecting = logical.connect();
  expect(() => logical.ensureConnected()).not.toThrow();
  const scoped = createPaseoApi(logical);
  cleanup.push(() => scoped.dispose());
  const initialCall = scoped.workspaces.list();
  await connecting;
  expect((await initialCall).entries).toEqual([]);
  const recoveryCalls: Promise<unknown>[] = [];
  const stopRecovery = logical.subscribeConnectionStatus((state) => {
    if (state.status === "connecting")
      recoveryCalls.push(scoped.workspaces.list().catch((error: unknown) => error));
  });
  cleanup.push(async () => stopRecovery());
  const bytes = Uint8Array.from({ length: 256 * 1024 + 123 }, (_, index) => index % 251);
  const upload = await logical.uploadFile({
    fileName: "routed.bin",
    mimeType: "application/octet-stream",
    bytes,
  });
  expect(upload.error).toBeNull();
  const downloaded = await logical.readFile(
    dirname(upload.file!.path),
    basename(upload.file!.path),
  );
  expect(Buffer.from(downloaded.bytes).equals(bytes)).toBe(true);

  const observed = await scoped.workspaces.list({ subscribe: {} });
  const snapshots: unknown[] = [];
  observed.subscription.subscribe({ snapshot: (value) => snapshots.push(value), update() {} });
  const narrowed = createHostClient(`127.0.0.1:${b.port}`, {
    clientId: "physical-grants",
    sessionPermissions: ["daemon.read", "workspace.read"],
    reconnect: { enabled: false },
  });
  cleanup.push(() => narrowed.close());
  await narrowed.connect();
  await expect.poll(() => snapshots.length, { timeout: 15000 }).toBe(2);
  expect(logical.getLastServerInfoMessage()?.permissions).toEqual([
    "daemon.read",
    "workspace.read",
  ]);
  await expect(
    scoped.workspaces.create({ source: { kind: "directory", path: b.workDir } }),
  ).rejects.toMatchObject({ code: "access_denied" });
  const restored = createHostClient(`127.0.0.1:${b.port}`, {
    clientId: "physical-grants",
    reconnect: { enabled: false },
  });
  cleanup.push(() => restored.close());
  await restored.connect();
  await expect.poll(() => snapshots.length, { timeout: 15000 }).toBe(3);
  expect(logical.getLastServerInfoMessage()?.permissions).toContain("workspace.write");
  expect(recoveryCalls.length).toBeGreaterThanOrEqual(2);
  for (const call of recoveryCalls) expect(await call).toMatchObject({ entries: [] });
  await scoped.workspaces.create({ source: { kind: "directory", path: b.workDir } });
});

test("malformed routing headers terminate their physical source and leave the daemon usable", async () => {
  const b = await daemon();
  const socket = new WebSocket(`ws://127.0.0.1:${b.port}/ws`);
  cleanup.push(async () => socket.terminate());
  await once(socket, "open");
  const info = once(socket, "message");
  socket.send(
    JSON.stringify({
      type: "hello",
      clientId: "malformed-route",
      clientType: "cli",
      protocolVersion: 1,
      capabilities: { owned_subscriptions: true },
    }),
  );
  await info;
  const opened = once(socket, "message");
  socket.send(
    JSON.stringify({
      type: "session",
      message: { type: "hosts.link.open.request", requestId: "channel", channelId: "channel" },
    }),
  );
  const [response] = await opened;
  expect(JSON.parse(String(response)).message.type).toBe("hosts.link.open.response");
  const closed = once(socket, "close");
  socket.send(new Uint8Array([0x30, 0, 3, 97]));
  expect((await closed)[0]).toBe(1008);
  expect((await (await api(b)).paseo.workspaces.list()).entries).toEqual([]);
});

test(
  "a 50 MiB timeline crosses a routed host without dropping content or the route",
  { timeout: 30000 },
  async () => {
    // Keep each row below the established item budget; exercise transport size across rows.
    const text = "x".repeat(240 * 1024);
    const rowCount = 220;
    const { b, agent } = await withHistory(text, rowCount);
    const a = await daemon();
    const origin = await api(a);
    await origin.paseo.hosts.add({ connection: `127.0.0.1:${b.port}` });
    const serverId = (await online(origin.paseo)).hosts[0]!.serverId!;
    const remote = await origin.paseo.hosts.client(serverId);
    const response = await remote.agents.ref(agent.id).timeline.refetch({ limit: 0 });
    const messages = response.entries.flatMap((row) =>
      row.item.type === "user_message" ? [row.item.text] : [],
    );
    expect(messages).toHaveLength(rowCount);
    expect(messages.every((message) => message === text)).toBe(true);
    expect(
      messages.reduce((bytes, message) => bytes + Buffer.byteLength(message), 0),
    ).toBeGreaterThan(50 * 1024 * 1024);
    expect((await remote.workspaces.list()).entries).toHaveLength(1);
    await remote.dispose();
  },
);

test("a host channel waits for its downstream consumer without blocking sibling requests", async () => {
  const text = "x".repeat(240 * 1024);
  const { b, agent } = await withHistory(text, 50);
  const destination = await api(b);

  const channel = createHostChannelTransport(
    destination.client,
    b.serverId,
    "held-consumer",
    null,
    true,
  )({ url: "ws://host-link/ws" });
  const received = Promise.withResolvers<void>();
  const forward = Promise.withResolvers<void>();
  let binaryFrames = 0;
  channel.onMessage((_data, binary) => {
    if (!binary) return;
    binaryFrames++;
    received.resolve();
    return forward.promise;
  });
  const consumer = new DaemonClient({
    url: "ws://host-link/ws",
    clientId: "held-consumer",
    reconnect: { enabled: false },
    transportFactory: () => channel,
  });
  const remote = createPaseoApi(consumer);
  cleanup.push(async () => {
    forward.resolve();
    await remote.dispose();
    await consumer.close();
  });
  await consumer.connect();
  const history = remote.agents.ref(agent.id).timeline.refetch({ limit: 0 });
  void history.catch(() => {}); // Cleanup can close the request after an earlier assertion fails.
  await received.promise;
  // A round trip on the same physical link must progress while this channel is held.
  await destination.client.ping();
  expect(binaryFrames).toBe(1);
  forward.resolve();
  const response = await history;
  const messages = response.entries.flatMap((row) =>
    row.item.type === "user_message" ? [row.item.text] : [],
  );
  expect(messages).toHaveLength(50);
  expect(messages.every((message) => message === text)).toBe(true);
  await consumer.ping();
});

test("small host-channel responses fill the window before earlier forwarding completes", async () => {
  const b = await daemon();
  const destination = await api(b);
  const channel = createHostChannelTransport(
    destination.client,
    b.serverId,
    "concurrent-consumer",
    null,
    true,
  )({ url: "ws://host-link/ws" });
  const first = Promise.withResolvers<void>();
  const forward = Promise.withResolvers<void>();
  let responses = 0;
  channel.onMessage((data, binary) => {
    if (binary || JSON.parse(String(data)).message?.type !== "pong") return;
    responses++;
    first.resolve();
    return forward.promise;
  });
  const consumer = new DaemonClient({
    url: "ws://host-link/ws",
    clientId: "concurrent-consumer",
    reconnect: { enabled: false },
    transportFactory: () => channel,
  });
  cleanup.push(async () => {
    forward.resolve();
    await consumer.close();
  });
  await consumer.connect();
  const requests = Promise.all(Array.from({ length: 10 }, () => consumer.ping()));
  void requests.catch(() => {});
  await first.promise;
  await destination.client.ping();
  await destination.client.ping();
  expect(responses).toBe(10);
  forward.resolve();
  await requests;
});

test("legacy host links receive no acknowledgment messages", async () => {
  const b = await daemon();
  const wire = await hostWire(b, { legacyFlowControl: true });
  const origin = createHostClient(wire.connection, {
    clientId: "legacy-flow-origin",
    reconnect: { enabled: false },
  });
  cleanup.push(() => origin.close());
  await origin.connect();
  const consumer = new DaemonClient({
    url: "ws://host-link/ws",
    clientId: "legacy-flow-consumer",
    reconnect: { enabled: false },
    transportFactory: createHostChannelTransport(
      origin,
      b.serverId,
      "legacy",
      null,
      true,
    ),
  });
  cleanup.push(() => consumer.close());
  await consumer.connect();
  await consumer.ping();
  await origin.ping();
  const operations = wire.frames
    .filter((frame) => !frame.binary && frame.direction === "toB")
    .map((frame) => JSON.parse(frame.bytes.toString()).message?.type);
  expect(operations).toContain("hosts.link.open.request");
  expect(operations).not.toContain("hosts.link.ack.request");
});

test("mixed asynchronous and synchronous receiver failures close only their host channel", async () => {
  const b = await daemon();
  const destination = await api(b);
  const channel = createHostChannelTransport(
    destination.client,
    b.serverId,
    "failing-consumer",
    null,
    true,
  )({ url: "ws://host-link/ws" });
  const failed = Promise.withResolvers<unknown>();
  channel.onError(failed.resolve);
  channel.onMessage(async () => {
    throw new Error("asynchronous receiver failure");
  });
  channel.onMessage(() => {
    throw new Error("synchronous receiver failure");
  });
  const consumer = new DaemonClient({
    url: "ws://host-link/ws",
    clientId: "failing-consumer",
    reconnect: { enabled: false },
    transportFactory: () => channel,
  });
  cleanup.push(() => consumer.close());
  const connecting = consumer.connect().catch((error: unknown) => error);
  expect(await failed.promise).toBeInstanceOf(Error);
  await connecting;
  expect(consumer.isConnected).toBe(false);
  await destination.client.ping();
});

test("a pre-write host budget rejection leaves sibling routes connected", async () => {
  const { HostTransportBudget } = await import("@getpaseo/client/node");
  const b = await daemon();
  const origin = createHostClient(
    `127.0.0.1:${b.port}`,
    { clientId: "budget-origin", reconnect: { enabled: false } },
    new HostTransportBudget(1024 * 1024),
  );
  cleanup.push(() => origin.close());
  await origin.connect();
  const serverId = origin.getLastServerInfoMessage()!.serverId;
  const routeIds = [
    await origin.openHostLink("budget-first"),
    await origin.openHostLink("budget-sibling"),
  ];
  const peers = routeIds.map(
    (id, index) =>
      new DaemonClient({
        url: "ws://host-link/ws",
        clientId: `budget-child-${index}`,
        reconnect: { enabled: false },
        transportFactory: createHostChannelTransport(origin, serverId, `budget-${index}`, id),
      }),
  );
  for (const peer of peers) {
    cleanup.push(() => peer.close());
    await peer.connect();
  }
  await expect(async () =>
    origin.sendHostFrame(routeIds[0]!, new Uint8Array(randomBytes(2 * 1024 * 1024))),
  ).rejects.toMatchObject({ code: "resource_limit" });
  await peers[1]!.ping({ timeoutMs: 2000 });
  expect([origin.isConnected, ...peers.map((peer) => peer.isConnected)]).toEqual([
    true,
    true,
    true,
  ]);
}, 30000);
