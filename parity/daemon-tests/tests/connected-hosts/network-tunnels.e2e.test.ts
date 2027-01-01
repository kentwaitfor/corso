// From Paseo 0.22.4, packages/server/src/server/connected-hosts/hosts.e2e.test.ts, the part about network tunnels.
import { once } from "node:events";
import { type AddressInfo, createServer as createTcpServer, type Socket } from "node:net";
import { DaemonClient } from "@getpaseo/client/internal/daemon-client";
import { createHostChannelTransport, createHostClient } from "@getpaseo/client/node";
import {
  type DecodedNetworkTunnelFrame,
  decodeNetworkTunnelFrame,
  encodeNetworkTunnelFrame,
  type NetworkTunnelFrame,
} from "@getpaseo/protocol/network-tunnel";
import { afterEach, expect, test } from "vitest";
import { api, cleanup, daemon, hostWire, online, undo } from "../../support/connected-hosts.ts";

afterEach(undo);

/** A routed tunnel channel through an origin daemon, observed the way the desktop proxy uses it. */
async function openRoutedTunnel(
  origin: DaemonClient,
  serverId: string,
  ticket: string,
  options: { link?: boolean } = {},
) {
  const transport = createHostChannelTransport(
    origin,
    serverId,
    crypto.randomUUID(),
    null,
    options.link ?? false,
  )({ url: "ws://host-route/ws" });
  const texts: unknown[] = [];
  const frames: DecodedNetworkTunnelFrame[] = [];
  const closed = Promise.withResolvers<void>();
  transport.onClose(() => closed.resolve());
  transport.onMessage((data, binary) => {
    if (binary) frames.push(decodeNetworkTunnelFrame(data as Uint8Array));
    else texts.push(JSON.parse(String(data)));
  });
  cleanup.push(async () => transport.close());
  await new Promise<void>((resolve, reject) => {
    transport.onOpen(resolve);
    transport.onError(reject);
  });
  transport.send(JSON.stringify({ type: "tunnel_hello", ticket }));
  await expect.poll(() => texts.length, { timeout: 10000 }).toBeGreaterThan(0);
  return {
    handshake: texts[0],
    texts,
    frames,
    closed: closed.promise,
    send: (frame: NetworkTunnelFrame) => transport.send(encodeNetworkTunnelFrame(frame)),
    async collect(streamId: number): Promise<string> {
      await expect
        .poll(
          () =>
            frames.some(
              (frame) =>
                (frame.type === "half_close" || frame.type === "close") &&
                frame.streamId === streamId,
            ),
          { timeout: 10000 },
        )
        .toBe(true);
      return Buffer.concat(
        frames.flatMap((frame) =>
          frame.type === "data" && frame.streamId === streamId ? [Buffer.from(frame.data)] : [],
        ),
      ).toString("utf8");
    },
  };
}

async function routedTicket(origin: DaemonClient, serverId: string): Promise<string> {
  const routed = new DaemonClient({
    url: "ws://host-route/ws",
    clientId: crypto.randomUUID(),
    reconnect: { enabled: false },
    transportFactory: createHostChannelTransport(origin, serverId, crypto.randomUUID(), null),
  });
  cleanup.push(() => routed.close());
  await routed.connect();
  expect(routed.getLastServerInfoMessage()?.features?.routedNetworkTunnel).toBe(true);
  return (await routed.createNetworkTunnelTicket()).ticket;
}

async function localTcpTarget(respond: (socket: Socket) => void) {
  const closedSockets: number[] = [];
  let accepted = 0;
  const server = createTcpServer((socket) => {
    accepted++;
    socket.on("close", () => closedSockets.push(accepted));
    respond(socket);
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  cleanup.push(
    () =>
      new Promise<void>((resolve) => {
        server.close(() => resolve());
      }),
  );
  return {
    port: (server.address() as AddressInfo).port,
    accepted: () => accepted,
    closed: () => closedSockets.length,
  };
}

test("a routed tunnel_hello through A reaches B's network tunnel and returns a full HTTP response", async () => {
  const body = "hello from B through A";
  const http = await localTcpTarget((socket) => {
    socket.once("data", () =>
      socket.end(
        `HTTP/1.1 200 OK\r\ncontent-length: ${body.length}\r\nconnection: close\r\n\r\n${body}`,
      ),
    );
  });
  const b = await daemon();
  const a = await daemon();
  const origin = await api(a);
  expect(origin.client.getLastServerInfoMessage()?.features?.routedNetworkTunnel).toBe(true);
  await origin.paseo.hosts.add({ connection: `127.0.0.1:${b.port}` });
  const serverId = (await online(origin.paseo)).hosts[0]!.serverId!;

  const ticket = await routedTicket(origin.client, serverId);
  const tunnel = await openRoutedTunnel(origin.client, serverId, ticket);
  expect(tunnel.handshake).toMatchObject({ type: "tunnel_ready" });

  tunnel.send({ type: "open", streamId: 1, host: "127.0.0.1", port: http.port });
  await expect
    .poll(() => tunnel.frames.some((frame) => frame.type === "opened" && frame.streamId === 1), {
      timeout: 15000,
    })
    .toBe(true);
  tunnel.send({
    type: "data",
    streamId: 1,
    data: new TextEncoder().encode("GET / HTTP/1.1\r\nHost: localhost\r\n\r\n"),
  });
  const response = await tunnel.collect(1);
  expect(response).toContain("HTTP/1.1 200 OK");
  expect(response.endsWith(body)).toBe(true);
  expect(tunnel.texts).toHaveLength(1);
});

test("a routed tunnel_hello is unauthorized when the physical link lacks workspace.write, even with a valid ticket", async () => {
  const b = await daemon();
  const owner = createHostClient(`127.0.0.1:${b.port}`, {
    clientId: crypto.randomUUID(),
    reconnect: { enabled: false },
  });
  cleanup.push(() => owner.close());
  await owner.connect();
  const serverId = owner.getLastServerInfoMessage()!.serverId;
  const { ticket } = await owner.createNetworkTunnelTicket();
  const link = createHostClient(`127.0.0.1:${b.port}`, {
    clientId: crypto.randomUUID(),
    sessionPermissions: ["daemon.read", "workspace.read"],
    reconnect: { enabled: false },
  });
  cleanup.push(() => link.close());
  await link.connect();

  const tunnel = await openRoutedTunnel(link, serverId, ticket, { link: true });
  expect(tunnel.handshake).toMatchObject({ type: "tunnel_error", code: "unauthorized" });
  await tunnel.closed;
  expect(link.isConnected).toBe(true);
});

test("an invalid routed tunnel ticket closes only its channel and leaves sibling routes and the link connected", async () => {
  const b = await daemon();
  const wire = await hostWire(b);
  const a = await daemon();
  const origin = await api(a);
  await origin.paseo.hosts.add({ connection: wire.connection });
  const serverId = (await online(origin.paseo)).hosts[0]!.serverId!;
  const sibling = await origin.paseo.hosts.client(serverId);
  expect((await sibling.workspaces.list()).entries).toEqual([]);

  const tunnel = await openRoutedTunnel(origin.client, serverId, "not-a-valid-ticket");
  expect(tunnel.handshake).toMatchObject({ type: "tunnel_error", code: "invalid_ticket" });
  await tunnel.closed;

  expect((await sibling.workspaces.list()).entries).toEqual([]);
  expect(wire.connections()).toBe(1);
  expect(wire.active()).toBe(1);
  expect((await origin.paseo.hosts.list()).hosts[0]?.status).toBe("online");
  await sibling.dispose();
});

test("dropping the physical A to B link tears down B's active routed tunnel session", async () => {
  const target = await localTcpTarget(() => {});
  const b = await daemon();
  const wire = await hostWire(b);
  const a = await daemon();
  const origin = await api(a);
  await origin.paseo.hosts.add({ connection: wire.connection });
  const serverId = (await online(origin.paseo)).hosts[0]!.serverId!;

  const ticket = await routedTicket(origin.client, serverId);
  const tunnel = await openRoutedTunnel(origin.client, serverId, ticket);
  expect(tunnel.handshake).toMatchObject({ type: "tunnel_ready" });
  tunnel.send({ type: "open", streamId: 1, host: "127.0.0.1", port: target.port });
  await expect
    .poll(() => tunnel.frames.some((frame) => frame.type === "opened" && frame.streamId === 1), {
      timeout: 15000,
    })
    .toBe(true);
  expect(target.accepted()).toBe(1);
  expect(target.closed()).toBe(0);

  wire.drop();
  await expect.poll(() => target.closed(), { timeout: 10000 }).toBe(1);
  await tunnel.closed;
});
