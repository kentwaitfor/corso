// This is our own test. Two daemons of the port sign in to each other with keys. With Paseo on either side they connect
// as Paseo does.
import { execFile } from "node:child_process";
import { randomBytes } from "node:crypto";
import { once } from "node:events";
import { readFileSync, statSync, writeFileSync } from "node:fs";
import net from "node:net";
import path from "node:path";
import { promisify } from "node:util";
import { createPaseoApi } from "@getpaseo/client";
import { createHostClient } from "@getpaseo/client/node";
import { hashSync } from "bcryptjs";
import { afterEach, expect, test } from "vitest";
import { WebSocket } from "ws";
import { RoutePeer, api, cleanup, daemon, online, undo } from "../../support/connected-hosts.ts";
import type { TestDaemon } from "../../support/daemon-program.ts";

const ours = test.skipIf(!process.env.PARITY_DAEMON);
const PASSWORD = "made-up-password";
const protectedOne = { config: { daemon: { auth: { password: hashSync(PASSWORD, 4) } } } };

type Api = Awaited<ReturnType<typeof api>>["paseo"];

afterEach(undo);

/** Runs a command of the port's own program for the daemon. */
async function command(instance: TestDaemon, ...args: string[]) {
  const all = [...args, "--home", instance.paseoHome, "--json"];
  const env = { HOME: instance.userHome, PATH: "/usr/bin:/bin" };
  const run = promisify(execFile)(process.env.PARITY_DAEMON!, all, { env });
  return JSON.parse((await run).stdout);
}

async function machines(instance: TestDaemon): Promise<{ id: string; name: string }[]> {
  return (await command(instance, "machines")).machines;
}

function saved(instance: TestDaemon, file: string): string {
  return readFileSync(path.join(instance.paseoHome, file), "utf8");
}

const failure = (paseo: Api, at = 0) =>
  expect.poll(async () => (await paseo.hosts.list()).hosts[at]?.error?.code, { timeout: 20_000 });

/** Passes a connection on, and keeps everything that goes over it. */
async function recorder(instance: TestDaemon) {
  const seen: Buffer[] = [];
  const server = net.createServer((near) => {
    const far = net.connect(instance.port, "127.0.0.1");
    for (const [from, to] of [[near, far], [far, near]] as const) {
      from.on("data", (bytes) => {
        seen.push(bytes);
        to.write(bytes);
      });
      from.on("close", () => to.destroy());
      from.on("error", () => to.destroy());
    }
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  cleanup.push(async () => void server.close());
  const { port } = server.address() as net.AddressInfo;
  return { port, text: () => unmasked(Buffer.concat(seen)) };
}

/** Clients hide their messages behind four bytes, which are different each time but stand in front. */
function unmasked(bytes: Buffer): string {
  let all = bytes.toString("latin1");
  for (let at = 0; at + 4 < bytes.length; at++) {
    if ((bytes[at - 1]! & 0x80) === 0) continue;
    const mask = bytes.subarray(at, at + 4);
    const rest = bytes.subarray(at + 4, at + 1500);
    all += `\n${Buffer.from(rest.map((byte, index) => byte ^ mask[index % 4]!)).toString("latin1")}`;
  }
  return all;
}

ours("a machine comes in with an invitation once, and with its key from then on", async () => {
  const [a, b, c] = [await daemon(), await daemon(protectedOne), await daemon()];
  const invitation = await command(b, "invite");
  expect(invitation.address).toMatch(new RegExp(`^tcp://127\\.0\\.0\\.1:${b.port}\\?daemonKey=[\\w-]{43}&daemonCode=[\\w-]{24}$`));
  const { paseo } = await api(a);
  await paseo.hosts.add({ connection: invitation.address });
  expect((await online(paseo)).hosts[0]!.serverId).toBe(b.serverId);
  const [known] = await machines(b);
  expect(known!.name).toBeTruthy();
  expect(saved(a, "hosts.json")).not.toContain("daemonCode");
  for (const [owner, file] of [[a, "hosts.json"], [a, "machine-key.json"], [b, "machines.json"]] as const) {
    expect(statSync(path.join(owner.paseoHome, file)).mode & 0o777).toBe(0o600);
  }

  // Nobody else gets in with it.
  const other = await api(c);
  await other.paseo.hosts.add({ connection: invitation.address });
  await failure(other.paseo).toBe("authentication_failed");
  expect(await machines(b)).toHaveLength(1);

  for (const one of [b, a]) {
    await one.restart();
    await online((await api(a)).paseo, 40_000);
  }
  expect(await machines(b)).toHaveLength(1);

  await command(b, "forget", known!.id);
  const again = (await api(a)).paseo;
  await failure(again).toBe("authentication_failed");
  expect(await machines(b)).toEqual([]);
  await expect(command(b, "forget", known!.id)).rejects.toThrow("No machine has the id");
}, 120_000);

ours("a password is used once and nobody on the way can read it", async () => {
  const [a, b] = [await daemon(), await daemon(protectedOne)];
  const wire = await recorder(b);
  const { paseo } = await api(a);
  const host = await paseo.hosts.add({ connection: `tcp://127.0.0.1:${wire.port}?password=wrong` });
  await failure(paseo).toBe("authentication_failed");
  expect(await machines(b)).toEqual([]);
  expect(saved(a, "hosts.json")).toContain("password=wrong");
  await paseo.hosts.update(host.registrationId, {
    connection: `tcp://127.0.0.1:${wire.port}?password=${PASSWORD}`,
  });
  await online(paseo);
  const list = JSON.parse(saved(a, "hosts.json"));
  expect(list[0].connection).toBe(`tcp://127.0.0.1:${wire.port}`);
  expect(list[0].daemonKey).toHaveLength(43);
  expect(await machines(b)).toHaveLength(1);
  // The first lines of the connection are in the open, and then nothing is.
  expect(wire.text()).toContain("paseo-keys: 1");
  for (const secret of [PASSWORD, "server_info", b.serverId]) expect(wire.text()).not.toContain(secret);
}, 60_000);

ours("another password takes away the access of every machine", async () => {
  const [a, b] = [await daemon(), await daemon(protectedOne)];
  const { paseo } = await api(a);
  const host = await paseo.hosts.add({ connection: (await command(b, "invite")).address });
  await online(paseo);
  const before = saved(b, "config.json");
  const config = JSON.parse(before);
  await b.restart();
  await online(paseo, 40_000);
  config.daemon.auth.password = hashSync("another-password", 4);
  writeFileSync(path.join(b.paseoHome, "config.json"), JSON.stringify(config));
  await b.restart();
  await failure(paseo).toBe("authentication_failed");
  expect(await machines(b)).toEqual([]);

  // The earlier password does not give it back.
  writeFileSync(path.join(b.paseoHome, "config.json"), before);
  await b.restart();
  for (const enabled of [false, true]) await paseo.hosts.update(host.registrationId, { enabled });
  await failure(paseo).toBe("authentication_failed");
  expect(await machines(b)).toEqual([]);
}, 90_000);

ours("a line that is open ends when a client sets another password", async () => {
  const [a, b] = [await daemon(), await daemon(protectedOne)];
  const { paseo } = await api(a);
  await paseo.hosts.add({ connection: (await command(b, "invite")).address });
  await online(paseo);
  const client = createHostClient(`tcp://127.0.0.1:${b.port}?password=${PASSWORD}`, {
    clientId: "setter",
    reconnect: { enabled: false },
  });
  cleanup.push(() => client.close());
  await client.connect();
  await client.setDaemonPassword({ password: "another-password", currentPassword: PASSWORD });
  await failure(paseo).toBe("authentication_failed");
  expect(await machines(b)).toEqual([]);
}, 60_000);

ours("a code without the key that it belongs to is refused", async () => {
  const { paseo } = await api(await daemon());
  for (const wrong of ["daemonCode=c", "daemonKey=&daemonCode=c"]) {
    const add = paseo.hosts.add({ connection: `tcp://127.0.0.1:1?${wrong}` });
    await expect(add).rejects.toMatchObject({ code: "invalid_connection" });
  }
});

ours("once a daemon is known, no other one gets to see anything", async () => {
  const [a, b, c] = [await daemon(), await daemon(protectedOne), await daemon(protectedOne)];
  const paseos = await daemon({ ...protectedOne, original: true });
  const { paseo } = await api(a);
  const host = await paseo.hosts.add({ connection: `tcp://127.0.0.1:${b.port}?password=${PASSWORD}` });
  await online(paseo);
  for (const other of [c, paseos]) {
    const wire = await recorder(other);
    const connection = `tcp://127.0.0.1:${wire.port}?password=${PASSWORD}`;
    await paseo.hosts.update(host.registrationId, { connection });
    await failure(paseo).toBe("server_id_mismatch");
    expect(wire.text()).not.toContain(PASSWORD);
    expect(wire.text()).not.toContain('"hello"');
  }
  await paseo.hosts.update(host.registrationId, {
    connection: `tcp://127.0.0.1:${c.port}?password=${PASSWORD}`,
    replaceIdentity: true,
  });
  expect((await online(paseo)).hosts[0]!.serverId).toBe(c.serverId);
}, 60_000);

ours("Paseo's own daemon connects and is reached as before", async () => {
  const mine = await daemon(protectedOne);
  const paseos = await daemon({ ...protectedOne, original: true });
  for (const [from, to] of [[mine, paseos], [paseos, mine]] as const) {
    const wire = await recorder(to);
    const client = async () => {
      const client = createHostClient(`tcp://127.0.0.1:${from.port}?password=${PASSWORD}`, {
        clientId: crypto.randomUUID(),
        reconnect: { enabled: false },
      });
      await client.connect();
      cleanup.push(() => client.close());
      return createPaseoApi(client);
    };
    const paseo = await client();
    await paseo.hosts.add({ connection: `tcp://127.0.0.1:${wire.port}?password=${PASSWORD}` });
    expect((await online(paseo)).hosts[0]!.serverId).toBe(to.serverId);
    // This also shows that the recorder can read what is in the open.
    expect(wire.text()).toContain('"hello"');
    await from.restart();
    await online(await client(), 40_000);
  }
  expect(await machines(mine)).toEqual([]);
}, 120_000);

ours("large and small messages come through as they were sent", async () => {
  const [a, b] = [await daemon(), await daemon(protectedOne)];
  const { paseo, client } = await api(a);
  await paseo.hosts.add({ connection: (await command(b, "invite")).address });
  await online(paseo);
  const peer = await RoutePeer.open(client, b.serverId);
  for (const size of [1, 65_513, 65_514, 3_000_000]) {
    const bytes = randomBytes(size);
    const file = await peer.upload(`${size}.bin`, bytes);
    expect(readFileSync(file).equals(bytes)).toBe(true);
    peer.messages.length = 0;
  }
  await peer.close();
}, 60_000);

ours("only the user's own socket answers the commands about machines", async () => {
  const b = await daemon();
  const socket = new WebSocket(b.url.replace(/\/ws$/, "/api/machines"));
  const [error] = await once(socket, "error");
  expect(String(error)).toContain("404");
});
