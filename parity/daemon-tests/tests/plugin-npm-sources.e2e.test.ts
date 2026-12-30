// From Paseo 0.22.4, packages/server/src/server/plugins/index.test.ts, "npm plugin installation". Paseo tests it inside its
// daemon. Here everything goes through a client. `npm` is the real one, with a stand-in for its registry.
import { existsSync } from "node:fs";
import { readdir, readFile, writeFile } from "node:fs/promises";
import path from "node:path";
import { afterAll, afterEach, beforeAll, beforeEach, expect, test } from "vitest";
import { createDaemonTestContext, type DaemonTestContext } from "../support/daemon-test-context.ts";
import { npmPluginPackages, startNpmRegistry } from "../support/npm-registry.ts";

let registry: Awaited<ReturnType<typeof startNpmRegistry>>;
let ctx: DaemonTestContext;

const manifest = (id: string, more = {}) => JSON.stringify({ id, requirements: { paseo: ">=0.4.0" }, ...more });
const FAILURES: Record<string, Record<string, string>> = {
  "bad-manifest": { "paseo-plugin.json": "{}" },
  "bad-build": {
    "paseo-plugin.json": manifest("bad-build", { build: [[process.execPath, "-e", "throw new Error('preparation failed')"]] }),
  },
  "bad-requirements": { "paseo-plugin.json": manifest("bad-requirements", { requirements: { paseo: ">=999.0.0" } }) },
  "bad-code": { "index.server.ts": "invalid syntax !!!" },
  "bad-activation": { "index.server.ts": "export default () => { throw new Error('activation failed'); };" },
};

beforeAll(async () => {
  const packages = npmPluginPackages();
  const fixture = packages[1]!;
  const generate =
    "require('node:fs').mkdirSync('server'); require('node:fs').writeFileSync('server/generated.js', 'export default 42;');";
  registry = await startNpmRegistry([
    ...packages,
    { ...fixture, version: "2.0.0", tags: ["future"] },
    {
      name: "paseo-prepared-plugin",
      version: "1.0.0",
      dependencies: { "paseo-fixture-dependency": "1.0.0" },
      scripts: { postinstall: "node -e \"throw new Error('npm lifecycle must not run')\"" },
      files: {
        "nested/paseo-plugin.json": manifest("prepared", { build: [[process.execPath, "-e", generate]] }),
        "nested/index.server.ts": `import generated from "./server/generated.js";
import dependency from "paseo-fixture-dependency";
import { z } from "zod";
export default function contribute() {
  if (generated !== 42 || z.string().parse(dependency) !== "dependency loaded") throw new Error("Preparation failed");
  return () => {};
}`,
      },
    },
    ...Object.entries(FAILURES).map(([name, files]) => ({ ...fixture, name, tags: ["latest"], files: { ...fixture.files, ...files } })),
  ]);
}, 120_000);
afterAll(() => registry?.close());

const start = async (npm: boolean, paseoHomeRoot?: string) =>
  createDaemonTestContext({ config: { pluginsEnabled: true }, npm, env: registry.env, paseoHomeRoot });
beforeEach(async () => {
  ctx = await start(true);
});
afterEach(async () => {
  registry.setTag("paseo-fixture-plugin", "latest", "1.1.0");
  await ctx.cleanup();
});

const install = (source: string, id?: string, ref?: string) => ctx.client.installPluginSource({ source, id, ref });
const listed = async (id: string) => (await ctx.client.listPlugins()).find((plugin) => plugin.id === id)!;
const preview = async (pluginId: string, version?: string) =>
  (await ctx.client.previewPluginUpdates({ pluginId, ...(version && { target: { kind: "npm", version } }) }))[0]!;
const plugins = (...names: string[]) => path.join(ctx.daemon.paseoHome, "plugins", ...names);
const records = async () => JSON.parse(await readFile(plugins("sources.json"), "utf8"));
const staged = () => readdir(plugins(".staging"));

test("a package is installed with what it needs, and starts again without npm", async () => {
  const installed = await install("npm:paseo-fixture-plugin@^1.0.0");
  expect(installed).toMatchObject({
    id: "npm-review",
    status: "running",
    installation: {
      identity: { kind: "npm", packageName: "paseo-fixture-plugin", pluginPath: "." },
      currentRevision: "1.1.0",
    },
  });
  expect(installed.commit).toBeUndefined();
  expect(installed.remote).toBeUndefined();
  const logs = await ctx.client.getPluginLogs("npm-review");
  expect(logs.map(({ message }) => message).join("\n")).toContain("dependency loaded");
  const installRoot = path.dirname(path.dirname(installed.path));
  expect((await records())["npm-review"]).toEqual({ kind: "npm" });
  const lock = JSON.parse(await readFile(path.join(installRoot, "package-lock.json"), "utf8"));
  expect(lock.packages["node_modules/paseo-fixture-dependency"].version).toBe("1.0.0");
  expect(await install("npm:@paseo-fixture/review", "scoped")).toMatchObject({
    id: "scoped",
    status: "running",
    installation: { currentRevision: "2.0.0" },
  });
  expect(registry.requests).not.toContain("/@getpaseo/plugin");
  await expect(install("npm:paseo-fixture-plugin")).rejects.toThrow("already configured");
  expect(await staged()).toEqual([]);
  await ctx.client.disablePlugin("scoped");
  // What older versions saved is not used.
  const old = await records();
  const obsolete = { requestedSpec: "0.0.1", version: "0.0.1", packageName: "obsolete", installRoot: "/obsolete", integrity: "obsolete" };
  Object.assign(old["npm-review"], obsolete);
  await writeFile(plugins("sources.json"), JSON.stringify(old));
  await ctx.daemon.restart();
  await ctx.client.connect();
  expect(await listed("npm-review")).toEqual(installed);
  expect(await listed("scoped")).toMatchObject({ enabled: false, status: "disabled" });
  expect(await ctx.client.reloadPlugin("npm-review")).toEqual(installed);
  const packagePath = path.join(installed.path, "package.json");
  const packageJson = await readFile(packagePath, "utf8");
  await writeFile(packagePath, JSON.stringify({ ...JSON.parse(packageJson), version: "99.0.0" }));
  const corrupt = await listed("npm-review");
  expect(corrupt.status).toBe("running");
  expect(corrupt.installation).toEqual({ identity: installed.installation!.identity });
  expect(await preview("npm-review")).toMatchObject({
    outcome: "error",
    error: expect.stringContaining("Installed revision is unavailable"),
  });
  expect(await ctx.client.reloadPlugin("npm-review")).toMatchObject({ status: "running" });
  await writeFile(packagePath, packageJson);
  await ctx.client.removePlugin("npm-review");
  expect(existsSync(installRoot)).toBe(false);
  expect((await records())["npm-review"]).toBeUndefined();
});

test("without npm, the daemon says that it needs it", async () => {
  await ctx.cleanup();
  ctx = await start(false);
  await expect(install("npm:paseo-fixture-plugin")).rejects.toThrow("npm is required on the daemon host");
  expect(await staged()).toEqual([]);
});

test("reviewed updates are installed, also to an older version", async () => {
  expect(await install("npm:paseo-fixture-plugin@1.0.0", "exact")).toMatchObject({
    id: "exact",
    status: "running",
    installation: { currentRevision: "1.0.0" },
  });
  const first = await preview("exact");
  expect(first).toMatchObject({ outcome: "update", current: { currentRevision: "1.0.0" }, target: { version: "1.1.0" } });
  const before = await listed("exact");
  await ctx.client.disablePlugin("exact");
  registry.setTag("paseo-fixture-plugin", "latest", "2.0.0");
  const results = await ctx.client.applyPluginUpdates([{ ...first.proposal!, id: "missing-plugin" }, first.proposal!]);
  expect(results).toMatchObject([
    { outcome: "error" },
    { outcome: "updated", plugin: { enabled: false, installation: { currentRevision: "1.1.0" } } },
  ]);
  expect(results[1]?.plugin?.installation?.identity).toEqual(before.installation?.identity);
  registry.setTag("paseo-fixture-plugin", "latest", "1.1.0");
  expect(await ctx.client.applyPluginUpdates([first.proposal!])).toMatchObject([
    { outcome: "error", error: expect.stringContaining("changed since review") },
  ]);
  await ctx.client.enablePlugin("exact");
  const future = await preview("exact", "future");
  expect(await ctx.client.applyPluginUpdates([future.proposal!])).toMatchObject([
    { outcome: "updated", plugin: { installation: { currentRevision: "2.0.0" } } },
  ]);
  const newer = await preview("exact");
  expect(newer).toMatchObject({ outcome: "installed-newer", current: { currentRevision: "2.0.0" }, target: { version: "1.1.0" } });
  expect(newer.proposal).toBeUndefined();
  const { proposal } = await preview("exact", "1.0.0");
  const wrong = { ...proposal!, target: { ...proposal!.target, integrity: "sha512-invalid" } } as typeof proposal;
  expect(await ctx.client.applyPluginUpdates([wrong!])).toMatchObject([{ outcome: "error" }]);
  expect(await ctx.client.applyPluginUpdates([proposal!])).toMatchObject([
    { outcome: "updated", plugin: { installation: { currentRevision: "1.0.0" } } },
  ]);
  expect((await preview("exact")).outcome).toBe("update");
});

test("a plugin is built before it starts, and nothing is left of one that fails", async () => {
  expect(await install("paseo-fixture-plugin@stable", "tag")).toMatchObject({
    id: "tag",
    status: "running",
    installation: { currentRevision: "1.0.0" },
  });
  const prepared = await install("npm:paseo-prepared-plugin@1.0.0:nested");
  expect(prepared).toMatchObject({ id: "prepared", status: "running", installation: { identity: { pluginPath: "nested" } } });
  expect(await readFile(path.join(prepared.path, "server/generated.js"), "utf8")).toBe("export default 42;");
  await ctx.client.removePlugin("prepared");
  await expect(install("npm:missing-plugin")).rejects.toThrow();
  await expect(install("npm:paseo-fixture-plugin", undefined, "main")).rejects.toThrow("--ref is only valid for Git");
  expect(await staged()).toEqual([]);
  const reasons = [/expected string, received undefined/, /Plugin build command failed \(exit 1\)/, />=999\.0\.0/, /index\.server\.ts/, /activation failed/];
  for (const [index, name] of Object.keys(FAILURES).entries()) {
    await expect(install(`npm:${name}`, name)).rejects.toThrow(reasons[index]);
    expect((await ctx.client.listPlugins()).map(({ id }) => id)).toEqual(["tag"]);
    expect(await staged()).toEqual([]);
  }
});
