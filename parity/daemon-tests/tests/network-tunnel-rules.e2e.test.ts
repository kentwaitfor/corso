// This is our own test. It compares with Paseo 0.22.4 what a client of the network tunnel hears when it breaks a rule,
// when there is no connection, and when the daemon stops.
import { once } from "node:events";
import { type AddressInfo, createServer } from "node:net";
import {
  type DecodedNetworkTunnelFrame,
  decodeNetworkTunnelFrame,
  encodeNetworkTunnelFrame,
  type NetworkTunnelFrame,
} from "@getpaseo/protocol/network-tunnel";
import { afterEach, beforeEach, expect, test } from "vitest";
import { WebSocket } from "ws";
import { DaemonClient } from "../support/daemon-client.ts";
import { TestDaemon } from "../support/daemon-program.ts";

let daemon: TestDaemon;
let client: DaemonClient;

beforeEach(async () => {
  daemon = await TestDaemon.start();
  client = new DaemonClient({ url: daemon.url });
  await client.connect();
});

afterEach(async () => {
  await client.close();
  await daemon.close();
});

/** A connection that shows a ticket and then says what a test wants. */
class Tunnel {
  readonly frames: DecodedNetworkTunnelFrame[] = [];
  readonly texts: unknown[] = [];
  readonly #socket = new WebSocket(daemon.url);
  readonly closed = once(this.#socket, "close").then(([code, reason]) => ({ code, reason: String(reason) }));

  static async open(ticket?: string): Promise<Tunnel> {
    const shown = ticket ?? (await client.createNetworkTunnelTicket()).ticket;
    const tunnel = new Tunnel();
    tunnel.#socket.on("message", (data: Buffer, isBinary) => {
      if (isBinary) tunnel.frames.push(decodeNetworkTunnelFrame(new Uint8Array(data)));
      else tunnel.texts.push(JSON.parse(data.toString()));
    });
    await once(tunnel.#socket, "open");
    tunnel.raw(JSON.stringify({ type: "tunnel_hello", ticket: shown }));
    await expect.poll(() => tunnel.texts.length).toBe(1);
    return tunnel;
  }

  raw(message: string | Uint8Array): void {
    this.#socket.send(message);
  }

  say(frame: NetworkTunnelFrame): void {
    this.raw(encodeNetworkTunnelFrame(frame));
  }

  /** What the daemon says of a connection next, after `count` other frames. */
  async hears(count: number): Promise<DecodedNetworkTunnelFrame> {
    await expect.poll(() => this.frames.length, { timeout: 10_000 }).toBeGreaterThan(count);
    return this.frames[count]!;
  }
}

/** A port that takes connections, and one where nobody listens. */
async function ports(): Promise<{ open: number; free: number; close: () => void }> {
  const [server, other] = [createServer(() => {}), createServer()];
  for (const one of [server, other]) await once(one.listen(0, "127.0.0.1"), "listening");
  const [open, free] = [server, other].map((one) => (one.address() as AddressInfo).port);
  other.close();
  await once(other, "close");
  return { open: open!, free: free!, close: () => server.close() };
}

test("a tunnel ends when its client says something that is no frame", async () => {
  const cases: [string | Uint8Array, string][] = [
    ["hello", "Expected binary tunnel frame"],
    [new Uint8Array(3), "Expected at least 16 bytes, got 3"],
    [encodeNetworkTunnelFrame({ type: "ping" }).fill(2, 0, 1), "Unsupported network tunnel protocol version: 2"],
    [
      encodeNetworkTunnelFrame({ type: "opened", streamId: 1, initialWindowBytes: 1 }),
      "Unexpected Opened frame from client",
    ],
  ];
  for (const [message, reason] of cases) {
    const tunnel = await Tunnel.open();
    tunnel.raw(message);
    expect(await tunnel.closed).toEqual({ code: 1002, reason });
  }
});

test("a ticket opens one tunnel only", async () => {
  const { ticket } = await client.createNetworkTunnelTicket();
  await Tunnel.open(ticket);
  const again = await Tunnel.open(ticket);
  const message = "Tunnel ticket is invalid, expired, or already used";
  expect(again.texts).toEqual([{ type: "tunnel_error", code: "invalid_ticket", message }]);
  expect(await again.closed).toEqual({ code: 4401, reason: message });
});

test("a tunnel says why there is no connection, and goes on", async () => {
  const { open, free, close } = await ports();
  const tunnel = await Tunnel.open();
  const refused: [NetworkTunnelFrame, number, string][] = [
    [{ type: "open", streamId: 1, host: "127.0.0.1", port: free }, 2, `connect ECONNREFUSED 127.0.0.1:${free}`],
    [
      { type: "open", streamId: 1, host: "::ffff:169.254.169.254", port: 80 },
      5,
      "Destination address is blocked by daemon tunnel policy: ::ffff:169.254.169.254",
    ],
    [
      { type: "open", streamId: 1, host: "A.metadata.goog.", port: 80 },
      5,
      "Destination hostname is blocked by daemon tunnel policy: a.metadata.goog",
    ],
    [{ type: "open", streamId: 1, host: "a b", port: 80 }, 9, "Invalid destination host"],
    [
      { type: "data", streamId: 1, data: new Uint8Array(1) },
      9,
      "Data for unknown or unopened stream 1",
    ],
  ];
  let count = 0;
  for (const [frame, reason, message] of refused) {
    tunnel.say(frame);
    expect(await tunnel.hears(count++)).toMatchObject({ type: "close", streamId: 1, reason, message });
  }
  tunnel.say({ type: "open", streamId: 1, host: "web.localhost", port: open });
  expect(await tunnel.hears(count++)).toMatchObject({ type: "opened", initialWindowBytes: 512 * 1024 });
  tunnel.say({ type: "open", streamId: 1, host: "127.0.0.1", port: open });
  expect(await tunnel.hears(count++)).toMatchObject({ type: "close", reason: 9, message: "Duplicate streamId 1" });
  close();
});

test("a tunnel ends when more credit comes than there can be", async () => {
  const tunnel = await Tunnel.open();
  tunnel.say({ type: "window_update", streamId: 0, creditBytes: 0x7fffffff });
  expect(await tunnel.closed).toEqual({ code: 1008, reason: "Connection send window overflow" });
});

test("a tunnel ends with the daemon", async () => {
  const tunnel = await Tunnel.open();
  await daemon.close();
  expect(await tunnel.closed).toEqual({ code: 1001, reason: "Server shutting down" });
});
