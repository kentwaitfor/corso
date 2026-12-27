// The first test is from Paseo 0.22.4, packages/server/src/server/connected-hosts/hosts.e2e.test.ts. Changed: the daemons
// are programs here, so the `ssh` of the test is in the PATH of one of them, and `ssh` reads no settings and no keys of
// the user. The other tests are our own.
import { execFile, spawn } from "node:child_process";
import { existsSync } from "node:fs";
import { chmod, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { once } from "node:events";
import { createServer } from "node:http";
import { tmpdir, userInfo } from "node:os";
import { join } from "node:path";
import { promisify } from "node:util";
import { hashSync } from "bcryptjs";
import { afterEach, expect, test } from "vitest";
import { api, cleanup, daemon, online, RoutePeer, undo } from "../../support/connected-hosts.ts";

const ours = test.skipIf(!process.env.PARITY_DAEMON);

afterEach(undo);

async function folder(): Promise<string> {
  const root = await mkdtemp(join(tmpdir(), "hosts-ssh-"));
  cleanup.push(() => rm(root, { recursive: true, force: true }));
  return root;
}

/** A daemon whose `ssh` is this script. */
async function daemonWithSsh(script: string) {
  const root = await folder();
  await writeFile(join(root, "ssh"), script);
  await chmod(join(root, "ssh"), 0o700);
  const instance = await daemon({ env: { PATH: `${root}:/usr/bin:/bin` } });
  return { root, instance };
}

test.skipIf(process.platform !== "linux" || !existsSync("/usr/sbin/sshd"))(
  "real SSH shares one tunnel across scopes and owns fresh attempts after recovery",
  async () => {
    const root = await folder();
    const run = promisify(execFile);
    for (const name of ["host", "client"])
      await run("ssh-keygen", ["-t", "ed25519", "-N", "", "-f", join(root, name)]);
    const authorized = await readFile(join(root, "client.pub"));
    await writeFile(join(root, "authorized_keys"), authorized);
    // Hold the chosen port open (rejecting connections immediately) until right before sshd
    // spawns so neither the test daemons nor parallel test files can steal it in the meantime.
    const portServer = createServer((socket) => socket.destroy());
    let portServerClosed = false;
    const closePortServer = async () => {
      if (portServerClosed) return;
      portServerClosed = true;
      portServer.closeAllConnections();
      await new Promise<void>((resolve) => portServer.close(() => resolve()));
    };
    cleanup.push(closePortServer);
    portServer.listen(0, "127.0.0.1");
    await once(portServer, "listening");
    const address = portServer.address();
    if (!address || typeof address === "string") throw new Error("Missing SSH port");
    await writeFile(
      join(root, "sshd_config"),
      `Port ${address.port}\nListenAddress 127.0.0.1\nHostKey ${root}/host\nPidFile ${root}/pid\nAuthorizedKeysFile ${root}/authorized_keys\nStrictModes no\nPasswordAuthentication no\nKbdInteractiveAuthentication no\nUsePAM no\nAllowTcpForwarding yes\n`,
    );
    await writeFile(
      join(root, "ssh"),
      `#!/bin/sh\nprintf 'attempt\\n' >> '${root}/attempts'\nexec /usr/bin/ssh -F none -o IdentitiesOnly=yes -o IdentityAgent=none -o GlobalKnownHostsFile=none -o StrictHostKeyChecking=no -o UserKnownHostsFile='${root}/known_hosts' -i '${root}/client' "$@"\n`,
    );
    await chmod(join(root, "ssh"), 0o700);
    const b = await daemon({ config: { daemon: { auth: { password: hashSync("ssh-password", 4) } } } });
    const a = await daemon({ env: { PATH: `${root}:/usr/bin:/bin` } });
    const { paseo, client } = await api(a);
    const host = await paseo.hosts.add({
      connection: `ssh://${userInfo().username}@127.0.0.1:${address.port}?daemonPort=${b.port}&password=ssh-password`,
    });
    await expect
      .poll(async () => (await paseo.hosts.list()).hosts[0]?.status, { timeout: 15000 })
      .toBe("offline");
    await closePortServer();
    const sshd = spawn("/usr/sbin/sshd", [
      "-D",
      "-f",
      join(root, "sshd_config"),
      "-E",
      join(root, "sshd.log"),
    ]);
    cleanup.push(async () => {
      sshd.kill();
    });
    await online(paseo, 30_000);
    const attempts = async () =>
      (await readFile(join(root, "attempts"), "utf8")).trim().split("\n").length;
    const before = await attempts();
    const first = await paseo.hosts.client(b.serverId);
    const sibling = await paseo.hosts.client(b.serverId);
    expect((await sibling.workspaces.list()).entries).toEqual([]);
    expect(await attempts()).toBe(before);
    await first.dispose();
    expect((await sibling.workspaces.list()).entries).toEqual([]);
    expect(await attempts()).toBe(before);
    const workspace = await sibling.workspaces.create({
      source: { kind: "directory", path: b.workDir },
    });
    const terminal = await workspace.terminals.create({
      command: process.execPath,
      args: ["-e", "process.stdin.on('data', data => process.stdout.write(data))"],
    });
    const stream = await RoutePeer.open(client, b.serverId);
    await stream.subscribeTerminal(terminal.id);
    stream.input("SSH_BINARY_BEFORE\n");
    await expect.poll(() => stream.output(), { timeout: 15000 }).toContain("SSH_BINARY_BEFORE");
    await stream.close();
    expect(await attempts()).toBe(before);

    await paseo.hosts.update(host.registrationId, { enabled: false });
    await paseo.hosts.update(host.registrationId, { enabled: true });
    await online(paseo);
    await expect
      .poll(
        async () => {
          try {
            return (await sibling.workspaces.list()).entries.length;
          } catch {
            return -1;
          }
        },
        { timeout: 15000 },
      )
      .toBe(1);
    expect(await attempts()).toBe(before + 1);
    const resumed = await RoutePeer.open(client, b.serverId);
    await resumed.subscribeTerminal(terminal.id);
    resumed.input("SSH_BINARY_AFTER\n");
    await expect.poll(() => resumed.output(), { timeout: 15000 }).toContain("SSH_BINARY_AFTER");
    await resumed.close();
    await terminal.kill();
    expect(await attempts()).toBe(before + 1);
    await sibling.dispose();
    await paseo.hosts.update(host.registrationId, { enabled: false });
    await writeFile(join(root, "authorized_keys"), "");
    await paseo.hosts.update(host.registrationId, { enabled: true });
    await expect
      .poll(async () => (await paseo.hosts.list()).hosts[0], { timeout: 15000 })
      .toMatchObject({
        status: "offline",
        error: { code: "ssh_authentication_failed" },
        nextRetryAt: expect.any(String),
      });
    const attemptsDuringFailure = await attempts();
    await writeFile(join(root, "authorized_keys"), authorized);
    const recovered = (await online(paseo)).hosts[0];
    expect(recovered).toMatchObject({
      registrationId: host.registrationId,
      serverId: b.serverId,
      error: null,
      nextRetryAt: null,
    });
    expect(await attempts()).toBeGreaterThan(attemptsDuringFailure);
  },
  60000,
);

/** Leads to the port on this machine, and notes how it was asked. */
const passesOn = `#!${process.execPath}
const args = process.argv.slice(2);
require("fs").appendFileSync(__dirname + "/asked", args.join(" ") + "\\n");
const socket = require("net").connect(Number(args[args.indexOf("-W") + 1].split(":")[1]), "127.0.0.1");
process.stdin.pipe(socket).pipe(process.stdout);
socket.on("error", () => process.exit(1));
socket.on("close", () => process.exit(0));
`;

test("a host is reached through the ssh of the user", async () => {
  const b = await daemon();
  const { root, instance: a } = await daemonWithSsh(passesOn);
  const { paseo } = await api(a);
  await paseo.hosts.add({ connection: `ssh://me@far.example:2222?daemonPort=${b.port}` });
  expect((await online(paseo)).hosts[0]!.serverId).toBe(b.serverId);
  const client = await paseo.hosts.client(b.serverId);
  expect((await client.workspaces.list()).entries).toEqual([]);
  await client.dispose();
  expect(await readFile(join(root, "asked"), "utf8")).toBe(
    "-T -o BatchMode=yes -o ConnectTimeout=10 -o ClearAllForwardings=yes -o ExitOnForwardFailure=yes " +
      `-p 2222 -W 127.0.0.1:${b.port} me@far.example\n`,
  );
}, 60_000);

test.each([
  ["Host key verification failed.", "ssh_authentication_failed", "SSH host key verification failed."],
  ["me@far.example: Permission denied (publickey).", "ssh_authentication_failed", "SSH authentication failed."],
  ["ssh: connect to host far.example port 22: Connection refused", "host_offline", "Cannot reach host."],
])("says why ssh gave up: %s", async (words, code, message) => {
  const { instance: a } = await daemonWithSsh(`#!/bin/sh\necho '${words}' >&2\nexit 255\n`);
  const { paseo } = await api(a);
  await paseo.hosts.add({ connection: "ssh://me@far.example" });
  await expect
    .poll(async () => (await paseo.hosts.list()).hosts[0], { timeout: 15_000 })
    .toMatchObject({
      status: "offline",
      error: { code, message: expect.stringContaining(message) },
      nextRetryAt: expect.any(String),
    });
}, 60_000);

ours("an invitation works through ssh as well", async () => {
  const password = hashSync("made-up-password", 4);
  const b = await daemon({ config: { daemon: { auth: { password } } } });
  const { instance: a } = await daemonWithSsh(passesOn);
  const run = promisify(execFile)(process.env.PARITY_DAEMON!, ["invite", "--home", b.paseoHome, "--json"], {
    env: { HOME: b.userHome, PATH: "/usr/bin:/bin" },
  });
  const secrets = new URL(JSON.parse((await run).stdout).address).searchParams;
  const { paseo } = await api(a);
  await paseo.hosts.add({ connection: `ssh://far.example?daemonPort=${b.port}&${secrets}` });
  expect((await online(paseo)).hosts[0]!.serverId).toBe(b.serverId);
  await a.restart();
  await online((await api(a)).paseo, 40_000);
  const [saved] = JSON.parse(await readFile(join(a.paseoHome, "hosts.json"), "utf8"));
  expect(saved.connection).toBe(`ssh://far.example?daemonPort=${b.port}`);
}, 60_000);
