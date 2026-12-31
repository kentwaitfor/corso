#!/usr/bin/env node
// Starts the daemon of a package as on a machine without Node, asks Claude's helper in it for the SDK, compiles a plugin
// with it, and starts and stops the daemon once more with the command `corso`. It needs no screen and no account: the home folder is made up, and every provider is turned off.
//
//   node scripts/try-package.mjs <the .app, or the folder with corso-daemon>

import { execFileSync, spawn } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import net from "node:net";
import os from "node:os";
import path from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { pathToFileURL } from "node:url";

import { PROVIDERS_OFF, refuseRealOnes } from "../parity/src/programs.ts";

const START_LIMIT = 60_000;

/** Lets the package's Node compile a small plugin, as `plugin-host/host.mjs` describes. Paseo's code, esbuild and TypeScript take part. */
async function compilePlugin(node, host, env, place) {
  mkdirSync(place, { recursive: true });
  const manifest = { id: "tried", requirements: { paseo: ">=0.14.0" } };
  writeFileSync(path.join(place, "paseo-plugin.json"), JSON.stringify(manifest));
  writeFileSync(path.join(place, "index.server.ts"), "export default function contribute(): () => void { return () => {}; }\n");
  const child = spawn(node, [path.join(host, "host.mjs")], { env, stdio: ["ignore", "inherit", "inherit", "pipe"] });
  const pipe = child.stdio[3];
  const ended = new Promise((resolve, reject) => child.once("exit", resolve).once("error", reject));
  const timer = setTimeout(() => child.kill(), START_LIMIT);
  for (const message of [{ type: "start", program: "compiler" }, { kind: "directory", directory: place, version: "0.22.4" }]) {
    const json = Buffer.from(JSON.stringify(message));
    const lengths = Buffer.alloc(8);
    lengths.writeUInt32BE(json.length);
    pipe.write(Buffer.concat([lengths, json]));
  }
  let read = Buffer.alloc(0);
  for await (const chunk of pipe) {
    read = Buffer.concat([read, chunk]);
    if (read.length >= 8 && read.length >= 8 + read.readUInt32BE()) break;
  }
  await ended;
  clearTimeout(timer);
  const reply = read.length > 8 ? JSON.parse(read.subarray(8, 8 + read.readUInt32BE()).toString()) : {};
  if (!reply.value?.serverBundle) throw new Error(`The package cannot compile a plugin: ${reply.error?.message ?? "no answer"}`);
}

const given = process.argv[2];
if (!given) {
  console.error("Usage: node scripts/try-package.mjs <the .app, or the folder with corso-daemon>");
  process.exit(1);
}
const contents = path.join(path.resolve(given), "Contents");
const [programs, resources] = existsSync(contents)
  ? [path.join(contents, "MacOS"), path.join(contents, "Resources")]
  : [path.resolve(given), path.resolve(given)];

/** Tries the command `corso` through a link, as people have it. It has to find the daemon of the package, and no other one. */
function tryCommand(env, link) {
  symlinkSync(path.join(resources, "bin/corso"), link);
  // It says nothing of a home folder, so the usual one counts.
  const { PASEO_HOME: _, ...usual } = env;
  const corso = (...args) => execFileSync(link, args, { env: usual, encoding: "utf8", timeout: 2 * START_LIMIT });
  const status = () => JSON.parse(corso("daemon", "status", "--json"));
  corso("daemon", "start");
  try {
    const { localDaemon, home, listen, daemonNode } = status();
    const found = { localDaemon, home, listen, daemonNode: daemonNode && realpathSync(daemonNode) };
    const wanted = { localDaemon: "running", home: data, listen: address, daemonNode: realpathSync(path.join(programs, "corso-daemon")) };
    if (JSON.stringify(found) !== JSON.stringify(wanted)) throw new Error(`corso found ${JSON.stringify(found)}.`);
    corso("ls");
  } finally {
    corso("daemon", "stop");
  }
  if (status().localDaemon !== "stopped") throw new Error("corso did not stop the daemon.");
  if (existsSync(path.join(home, ".paseo"))) throw new Error("corso made Paseo's folder.");
}

const freePort = () =>
  new Promise((resolve) => {
    const server = net.createServer().listen(0, "127.0.0.1", () => {
      const { port } = server.address();
      server.close(() => resolve(port));
    });
  });

async function ready(address, daemon) {
  for (const end = Date.now() + START_LIMIT; Date.now() < end; await sleep(200)) {
    if (daemon.exitCode !== null) break;
    const answer = await fetch(`http://${address}/api/health`).catch(() => undefined);
    if (answer?.ok) return;
  }
  throw new Error("The daemon did not become ready.");
}

// The path of a socket has to be short, and that of the temporary folder of macOS is not.
const folder = mkdtempSync(path.join(realpathSync("/tmp"), "corso-package-"));
const home = path.join(folder, "home");
const data = path.join(home, ".corso");
mkdirSync(data, { recursive: true });
const address = `127.0.0.1:${await freePort()}`;
// A daemon in the background takes neither from the variables.
const own = { listen: address, relay: { enabled: false } };
writeFileSync(path.join(data, "config.json"), JSON.stringify({ version: 1, daemon: own, agents: { providers: PROVIDERS_OFF } }));
const env = {
  HOME: home,
  PASEO_HOME: data,
  PASEO_LISTEN: address,
  PASEO_RELAY_ENABLED: "0",
  PATH: "/usr/bin:/bin:/usr/sbin:/sbin",
  SHELL: "/bin/sh",
  TMPDIR: os.tmpdir(),
};
let said = "";
try {
  refuseRealOnes(env);
  const daemon = spawn(path.join(programs, "corso-daemon"), { env, stdio: ["ignore", "pipe", "pipe"] });
  for (const stream of [daemon.stdout, daemon.stderr]) stream.on("data", (text) => (said += text));
  const ended = new Promise((resolve, reject) => daemon.once("exit", resolve).once("error", reject));
  try {
    await Promise.race([ready(address, daemon), ended]);
    if (daemon.exitCode !== null) throw new Error(`The daemon ended with ${daemon.exitCode}.`);
    const sdk = pathToFileURL(path.join(resources, "claude-helper/node_modules/@anthropic-ai/claude-agent-sdk/sdk.mjs"));
    const code = `const { query } = await import(${JSON.stringify(sdk.href)}); process.stdout.write(typeof query);`;
    const own = path.join(programs, "node");
    const found = execFileSync(own, ["--input-type=module", "-e", code], { env, encoding: "utf8" });
    if (found !== "function") throw new Error("The package's Node does not find Anthropic's SDK.");
    await compilePlugin(own, path.join(resources, "plugin-host"), env, path.join(folder, "plugin"));
  } finally {
    daemon.kill("SIGTERM");
    await ended.catch(() => {});
  }
  if (daemon.exitCode !== 0) throw new Error(`The daemon did not end well: ${daemon.exitCode ?? daemon.signalCode}.`);
  tryCommand(env, path.join(folder, "corso"));
  console.log("The daemon of the package started and ended, its Node finds Anthropic's SDK and compiles plugins, and corso works.");
} catch (error) {
  console.error(`${error.message}\n${said.slice(-2000)}`);
  process.exitCode = 1;
} finally {
  rmSync(folder, { recursive: true, force: true });
}
