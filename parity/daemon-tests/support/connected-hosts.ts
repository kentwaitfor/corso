// From Paseo 0.22.4, packages/server/src/server/connected-hosts/hosts.e2e.test.ts. These parts are used by several files
// here. Changed: the daemons are programs of their own.
import { once } from "node:events";
import { createServer } from "node:http";
import { createPaseoApi } from "@getpaseo/client";
import type { DaemonClient } from "@getpaseo/client/internal/daemon-client";
import { createHostClient } from "@getpaseo/client/node";
import {
  decodeTerminalStreamFrame,
  encodeFileTransferFrame,
  encodeTerminalStreamFrame,
  FileTransferOpcode,
  TerminalStreamOpcode,
} from "@getpaseo/protocol/binary-frames/index";
import type { HostDirectory } from "@getpaseo/protocol/hosts";
import {
  type SessionInboundMessage,
  type SessionOutboundMessage,
  WSOutboundMessageSchema,
} from "@getpaseo/protocol/messages";
import { expect } from "vitest";
import { WebSocket, WebSocketServer } from "ws";
import { TestDaemon, type TestDaemonOptions } from "./daemon-program.ts";

/** What the test has to undo at its end, the last thing first. */
export const cleanup: (() => Promise<unknown>)[] = [];

export async function undo(): Promise<void> {
  for (const close of cleanup.splice(0).toReversed()) await close();
}

export async function daemon(options: TestDaemonOptions = {}): Promise<TestDaemon> {
  const instance = await TestDaemon.start(options);
  cleanup.push(() => instance.close());
  return instance;
}

export async function api(instance: TestDaemon) {
  const client = createHostClient(`127.0.0.1:${instance.port}`, {
    clientId: crypto.randomUUID(),
    reconnect: { enabled: false },
  });
  await client.connect();
  expect(client.getLastServerInfoMessage()).toMatchObject({ sourceId: "owner" });
  expect(client.getLastServerInfoMessage()).not.toHaveProperty("principalId");
  const paseo = createPaseoApi(client);
  cleanup.push(async () => {
    await paseo.dispose();
    await client.close();
  });
  return { paseo, client };
}
export async function online(
  paseo: ReturnType<typeof createPaseoApi>,
  timeout = 15000,
): Promise<HostDirectory> {
  let directory!: HostDirectory;
  await expect
    .poll(
      async () => {
        directory = await paseo.hosts.list();
        return directory.hosts[0]?.status;
      },
      { timeout },
    )
    .toBe("online");
  return directory;
}
export class RoutePeer {
  readonly messages: SessionOutboundMessage[] = [];
  readonly bytes: Uint8Array[] = [];
  private slot = -1;
  private detach = () => {};
  private readonly origin: DaemonClient;
  private readonly routeId: string;
  private constructor(origin: DaemonClient, routeId: string) {
    this.origin = origin;
    this.routeId = routeId;
    const binary = origin.subscribeHostFrames((frame) => {
      if (frame.routeId === routeId) this.bytes.push(frame.payload);
    });
    const text = origin.subscribeRawMessages((message) => {
      if (message.type !== "hosts.route.frame" || message.payload.subscriptionId !== routeId)
        return;
      {
        const frame = WSOutboundMessageSchema.parse(JSON.parse(message.payload.data));
        if (frame.type === "session") this.messages.push(frame.message);
      }
    });
    this.detach = () => {
      binary();
      text();
    };
  }
  static async open(origin: DaemonClient, serverId: string) {
    const peer = new RoutePeer(
      origin,
      await origin.openHostRoute(serverId, "same-untrusted-scope"),
    );
    origin.sendHostFrame(
      peer.routeId,
      JSON.stringify({
        type: "hello",
        clientId: "same-untrusted-client",
        clientType: "cli",
        protocolVersion: 1,
        capabilities: { owned_subscriptions: true },
      }),
    );
    await expect
      .poll(
        () =>
          peer.messages.filter(
            (message) => message.type === "status" && message.payload.status === "server_info",
          ).length,
        { timeout: 15000 },
      )
      .toBe(1);
    const info = peer.messages.find(
      (message) => message.type === "status" && message.payload.status === "server_info",
    );
    if (info?.type !== "status") throw new Error("Missing routed server info");
    expect(info.payload).toMatchObject({
      sourceId: `route:owner:${origin.getLastServerInfoMessage()!.serverId}:owner`,
    });
    expect(info.payload).not.toHaveProperty("principalId");
    return peer;
  }
  send(message: SessionInboundMessage) {
    this.origin.sendHostFrame(this.routeId, JSON.stringify({ type: "session", message }));
  }
  async subscribeTerminal(terminalId: string) {
    this.send({ type: "subscribe_terminal_request", terminalId, requestId: "same-request" });
    await expect
      .poll(
        () =>
          this.messages.filter((message) => message.type === "subscribe_terminal_response").length,
        { timeout: 15000 },
      )
      .toBe(1);
    const response = this.messages.find(
      (message) => message.type === "subscribe_terminal_response",
    );
    if (response?.type !== "subscribe_terminal_response" || !("slot" in response.payload))
      throw new Error("Missing terminal response");
    this.slot = response.payload.slot;
  }
  input(text: string) {
    this.origin.sendHostFrame(
      this.routeId,
      encodeTerminalStreamFrame({
        opcode: TerminalStreamOpcode.Input,
        slot: this.slot,
        payload: text,
      }),
    );
  }
  async upload(fileName: string, bytes: Uint8Array) {
    const requestId = "same-upload-request";
    const modifiedAt = new Date().toISOString();
    this.send({
      type: "file.upload.request",
      requestId,
      fileName,
      mimeType: "application/octet-stream",
      size: bytes.length,
      modifiedAt,
    });
    for (const frame of [
      encodeFileTransferFrame({
        opcode: FileTransferOpcode.FileBegin,
        requestId,
        metadata: {
          mime: "application/octet-stream",
          size: bytes.length,
          encoding: "binary",
          modifiedAt,
          fileName,
        },
      }),
      encodeFileTransferFrame({ opcode: FileTransferOpcode.FileChunk, requestId, payload: bytes }),
      encodeFileTransferFrame({ opcode: FileTransferOpcode.FileEnd, requestId }),
    ])
      this.origin.sendHostFrame(this.routeId, frame);
    await expect
      .poll(() => this.messages.some((message) => message.type === "file.upload.response"), {
        timeout: 15000,
      })
      .toBe(true);
    const response = this.messages.find((message) => message.type === "file.upload.response");
    if (response?.type !== "file.upload.response" || !response.payload.file)
      throw new Error("Upload failed");
    return response.payload.file.path;
  }
  output() {
    return this.bytes
      .flatMap((bytes) => {
        const frame = decodeTerminalStreamFrame(bytes);
        return frame?.opcode === TerminalStreamOpcode.Output
          ? [new TextDecoder().decode(frame.payload)]
          : [];
      })
      .join("");
  }
  async close() {
    this.detach();
    this.origin.closeHostRoute(this.routeId);
  }
}

/** Real WebSocket proxy records the A–B physical wire without replacing either daemon. */
export async function hostWire(b: Pick<TestDaemon, "port">, options: { legacyFlowControl?: boolean } = {}) {
  const http = createServer();
  const wss = new WebSocketServer({ server: http });
  const frames: { binary: boolean; bytes: Buffer; direction: "toB" | "fromB" }[] = [];
  let connections = 0;
  wss.on("connection", (downstream) => {
    connections++;
    const upstream = new WebSocket(`ws://127.0.0.1:${b.port}/ws`);
    const pending: (() => void)[] = [];
    upstream.on("open", () => {
      for (const send of pending.splice(0)) send();
    });
    downstream.on("message", (data, binary) => {
      let bytes = Buffer.from(data as Buffer);
      if (options.legacyFlowControl && !binary) {
        const envelope = JSON.parse(bytes.toString());
        if (envelope.message?.type === "hosts.link.open.request") {
          delete envelope.message.flowControl;
          bytes = Buffer.from(JSON.stringify(envelope));
        }
      }
      frames.push({ binary, bytes, direction: "toB" });
      const send = () => {
        if (upstream.readyState === 1) upstream.send(bytes, { binary });
      };
      if (upstream.readyState === 0) pending.push(send);
      else send();
    });
    upstream.on("message", (data, binary) => {
      const bytes = Buffer.from(data as Buffer);
      frames.push({ binary, bytes, direction: "fromB" });
      if (downstream.readyState === 1) downstream.send(bytes, { binary });
    });
    upstream.on("error", () => downstream.close());
    upstream.on("close", () => downstream.close());
    downstream.on("close", () => upstream.close());
  });
  http.listen(0, "127.0.0.1");
  await once(http, "listening");
  cleanup.push(async () => {
    for (const socket of wss.clients) socket.terminate();
    await new Promise<void>((resolve) => wss.close(() => resolve()));
    await new Promise<void>((resolve) => http.close(() => resolve()));
  });
  const address = http.address();
  if (!address || typeof address === "string") throw new Error("Missing wire port");
  return {
    connection: `127.0.0.1:${address.port}`,
    frames,
    connections: () => connections,
    active: () => wss.clients.size,
    drop: () => {
      for (const socket of wss.clients) socket.terminate();
    },
  };
}