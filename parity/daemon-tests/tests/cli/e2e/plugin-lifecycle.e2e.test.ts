// From Paseo 0.22.4, packages/cli/tests/e2e/plugin-lifecycle.test.ts. Only the setup was changed: the command line program is the
// published one, and the daemon is that of the other tests. The parts about plugins from Git and npm are left out until
// the Rust daemon can install those. The part about a slow reload needs one of them.
import assert from "node:assert/strict";
import { once } from "node:events";
import { mkdir, mkdtemp, readFile, realpath, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { promisify } from "node:util";
import { test } from "vitest";
import { WebSocket, WebSocketServer } from "ws";
import { connectToDaemon, createE2ETestContext } from "../../../support/cli-daemon.ts";

const resolveCliVersion = () => "0.22.4";

const pluginSource = `export default function contribute(plugin: unknown) {
  void plugin;
  return () => undefined;
}`;

interface ObservedRequest {
  type: string;
  message: Record<string, unknown>;
  observedAt: number;
}

/** Observes real CLI requests while forwarding them to the isolated daemon. */
async function startRequestObserver(upstreamPort: number): Promise<{
  port: number;
  requests: ObservedRequest[];
  close: () => Promise<void>;
}> {
  const server = new WebSocketServer({ host: "127.0.0.1", port: 0 });
  const requests: ObservedRequest[] = [];
  server.on("connection", (socket, request) => {
    const upstream = new WebSocket(`ws://127.0.0.1:${upstreamPort}${request.url}`, {
      headers: { authorization: request.headers.authorization ?? "" },
    });
    const ready = once(upstream, "open");
    socket.on("message", async (data, isBinary) => {
      const frame = JSON.parse(data.toString()) as {
        type?: string;
        message?: { type?: string } & Record<string, unknown>;
      };
      if (frame.type === "session" && typeof frame.message?.type === "string") {
        requests.push({
          type: frame.message.type,
          message: frame.message,
          observedAt: Date.now(),
        });
      }
      await ready;
      upstream.send(data, { binary: isBinary });
    });
    upstream.on("message", (data, isBinary) => socket.send(data, { binary: isBinary }));
    socket.on("close", () => upstream.close());
    upstream.on("close", () => socket.close());
  });
  await once(server, "listening");
  const address = server.address();
  assert.ok(address && typeof address !== "string");
  return {
    port: address.port,
    requests,
    close: async () => {
      for (const socket of server.clients) socket.close();
      await promisify(server.close.bind(server))();
    },
  };
}

test("installs, reloads, turns off and removes plugins from folders", { timeout: 240_000 }, async () => {
  const directory = await realpath(await mkdtemp(path.join(tmpdir(), "paseo-plugin-cli-e2e-")));
  const context = await createE2ETestContext({ timeout: 45_000 });
  context.workDir = await realpath(context.workDir);
  context.paseoHome = await realpath(context.paseoHome);
  try {
    const scaffold = path.join(context.workDir, "authored-plugin");
    const init = await context.paseo(["plugin", "init", scaffold, "--json"]);
    assert.equal(init.exitCode, 0, init.stderr);
    const manifestPath = path.join(scaffold, "paseo-plugin.json");
    const manifest = JSON.parse(await readFile(manifestPath, "utf8"));
    assert.deepEqual(manifest.requirements, { paseo: `>=${resolveCliVersion()}` });
    await writeFile(
      path.join(directory, "paseo-plugin.json"),
      JSON.stringify({ id: "cli-e2e", requirements: { paseo: `>=${resolveCliVersion()}` } }),
    );
    await writeFile(path.join(directory, "index.server.ts"), pluginSource);

    // Observe real CLI requests while forwarding them to the isolated daemon.
    const observer = await startRequestObserver(context.port);
    const installedSources = () =>
      observer.requests
        .filter((entry) => entry.type === "plugin.source.install.request")
        .map((entry) => entry.message.source);
    const sibling = path.join(context.workDir, "x");
    const caller = path.join(context.workDir, "caller");
    await mkdir(caller);
    await mkdir(path.join(sibling, "sub"), { recursive: true });
    for (const target of [caller, path.join(sibling, "sub"), context.paseoHome]) {
      await writeFile(
        path.join(target, "paseo-plugin.json"),
        JSON.stringify({
          id: "relative-cli",
          requirements: { paseo: `>=${resolveCliVersion()}` },
        }),
      );
      await writeFile(path.join(target, "index.server.ts"), pluginSource);
    }
    assert.notEqual(caller, process.cwd()); // The daemon inherits the test runner's cwd.
    try {
      for (const [source, expectedSource, expectedDirectory, extraArgs] of [
        [".", caller, caller, []],
        ["../x:sub", `${sibling}:sub`, path.join(sibling, "sub"), []],
        ["../x", `${sibling}:sub`, path.join(sibling, "sub"), ["--path", "sub"]],
        ["~", context.paseoHome, context.paseoHome, []],
        ["~/.:.", `${context.paseoHome}:.`, context.paseoHome, []],
      ] as const) {
        observer.requests.length = 0;
        const result = await context.paseo(
          ["plugin", "add", source, ...extraArgs, "--host", `127.0.0.1:${observer.port}`, "--json"],
          { cwd: caller, env: { HOME: context.paseoHome } },
        );
        assert.deepEqual(installedSources(), [expectedSource]);
        assert.equal(result.exitCode, 0, result.stderr);
        assert.equal(JSON.parse(result.stdout).path, expectedDirectory);
        const removed = await context.paseo(["plugin", "remove", "relative-cli", "--json"]);
        assert.equal(removed.exitCode, 0, removed.stderr);
      }
      // An absolute path belongs to the daemon's platform, which can differ from the CLI's.
      const windowsSource = `C:\\${path.basename(context.workDir)}\\missing:sub`;
      observer.requests.length = 0;
      const missing = await context.paseo(
        ["plugin", "add", windowsSource, "--host", `127.0.0.1:${observer.port}`, "--json"],
        { cwd: caller },
      );
      assert.deepEqual(installedSources(), [windowsSource]);
      assert.equal(missing.exitCode, 1);
      assert.match(missing.stderr, /Plugin directory does not exist/);
    } finally {
      await observer.close();
    }

    const install = await context.paseo(["plugin", "install", directory, "--json"]);
    assert.equal(install.exitCode, 0, install.stderr);
    assert.equal(JSON.parse(install.stdout).id, "cli-e2e");

    const client = await connectToDaemon(context);
    await client.patchDaemonConfig({ pluginsEnabled: true });
    await client.close();

    await writeFile(
      manifestPath,
      JSON.stringify({ ...manifest, requirements: { paseo: ">=999.0.0" } }),
    );
    const incompatibleInstall = await context.paseo(["plugin", "install", scaffold, "--json"]);
    assert.equal(incompatibleInstall.exitCode, 1);
    assert.match(incompatibleInstall.stderr, /requires Paseo >=999.0.0/);
    const afterRejection = await context.paseo(["plugin", "ls", "--json"]);
    assert.equal(afterRejection.exitCode, 0, afterRejection.stderr);
    assert.deepEqual(
      JSON.parse(afterRejection.stdout).map((plugin: { id: string }) => plugin.id),
      ["cli-e2e"],
    );
    await writeFile(manifestPath, JSON.stringify(manifest));
    const scaffoldInstall = await context.paseo(["plugin", "install", scaffold, "--json"]);
    assert.equal(scaffoldInstall.exitCode, 0, scaffoldInstall.stderr);
    assert.equal(JSON.parse(scaffoldInstall.stdout).status, "running");

    const reload = await context.paseo(["plugin", "reload", "cli-e2e", "--json"]);
    assert.equal(reload.exitCode, 0, reload.stderr);
    assert.equal(JSON.parse(reload.stdout).status, "running");

    const disable = await context.paseo(["plugin", "disable", "cli-e2e", "--json"]);
    assert.equal(disable.exitCode, 0, disable.stderr);
    assert.equal(JSON.parse(disable.stdout).status, "disabled");

    const enable = await context.paseo(["plugin", "enable", "cli-e2e", "--json"]);
    assert.equal(enable.exitCode, 0, enable.stderr);
    assert.equal(JSON.parse(enable.stdout).status, "running");

    // A plugin that cannot start still fails its reload with the daemon's error.
    const brokenDirectory = path.join(context.workDir, "broken-plugin");
    await mkdir(brokenDirectory);
    await writeFile(
      path.join(brokenDirectory, "paseo-plugin.json"),
      JSON.stringify({
        id: "broken-reload",
        requirements: { paseo: `>=${resolveCliVersion()}` },
      }),
    );
    await writeFile(path.join(brokenDirectory, "index.server.ts"), "export default broken !!!");
    const brokenInstall = await context.paseo(["plugin", "install", brokenDirectory, "--json"]);
    assert.equal(brokenInstall.exitCode, 1);
    assert.match(brokenInstall.stderr, /broken-reload|broken|failed/i);
    const brokenReload = await context.paseo(["plugin", "reload", "broken-reload", "--json"], {
      timeout: 60_000,
    });
    assert.equal(brokenReload.exitCode, 1);
    assert.match(brokenReload.stderr, /broken-reload|broken|failed/i);

    const removeBroken = await context.paseo(["plugin", "remove", "broken-reload", "--json"]);
    assert.equal(removeBroken.exitCode, 0, removeBroken.stderr);

    const remove = await context.paseo(["plugin", "remove", "cli-e2e", "--json"]);
    assert.equal(remove.exitCode, 0, remove.stderr);
    const removeScaffold = await context.paseo(["plugin", "remove", "authored-plugin", "--json"]);
    assert.equal(removeScaffold.exitCode, 0, removeScaffold.stderr);
    const list = await context.paseo(["plugin", "ls", "--json"]);
    assert.equal(list.exitCode, 0, list.stderr);
    assert.deepEqual(JSON.parse(list.stdout), []);
  } finally {
    await context.stop();
    await rm(directory, { recursive: true, force: true });
  }
});
