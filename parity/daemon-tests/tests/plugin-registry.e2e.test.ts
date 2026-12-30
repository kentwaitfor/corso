// From Paseo 0.22.4, packages/server/src/server/plugins/managed-source.test.ts: plugins from a list of plugins. Paseo tests
// it inside its daemon. Here everything goes through a client.
import path from "node:path";
import type { RequestListener } from "node:http";
import { afterEach, expect, test } from "vitest";
import { createDaemonTestContext, type DaemonTestContext } from "../support/daemon-test-context.ts";
import type { TestDaemonOptions } from "../support/daemon-program.ts";
import { npmPluginPackages, startNpmRegistry } from "../support/npm-registry.ts";
import { PLUGIN, PluginRepository, serve, testFolder } from "../support/plugin-repository.ts";

const clean: (() => Promise<unknown>)[] = [];
let ctx: DaemonTestContext;
afterEach(async () => {
  for (const undo of clean.splice(0).reverse()) await undo();
});

async function start(registry: string, options: TestDaemonOptions = {}): Promise<void> {
  const env = { PASEO_PLUGIN_REGISTRY: registry, ...options.env };
  ctx = await createDaemonTestContext({ ...options, config: { pluginsEnabled: true, ...options.config }, env });
  clean.push(() => ctx.cleanup());
}
const preview = async (pluginId: string) => (await ctx.client.previewPluginUpdates({ pluginId }))[0]!;
const ID = "acme/example";
const LISTED = {
  id: ID,
  name: "Example",
  description: "Test",
  categories: [],
  author: { github: "acme" },
  repository: { url: "https://github.com/acme/example" },
  media: [],
  submittedAt: "2026-10-03",
  reviewedAt: "2026-10-03",
  updatedAt: "2026-10-03",
  publishedAt: "2026-10-03",
};
const INDEX = {
  schemaVersion: 1,
  generatedAt: "2026-10-03T00:00:00.000Z",
  registry: { name: "Fixtures", url: "https://plugins.example.test" },
  categories: [],
  featured: [],
};
/** A list with one plugin. `artifact` says where it is now. */
const list =
  (artifact: () => object, intents: unknown[] = []): RequestListener =>
  (request, response) => {
    intents.push(request.headers["x-paseo-install"]);
    response.end(JSON.stringify({ id: ID, artifact: artifact() }));
  };

test("a revision cannot be chosen with a name from the list", async () => {
  await start("http://127.0.0.1:9");
  await expect(ctx.client.installPluginSource({ source: "fixture/example", ref: "main" })).rejects.toThrow(
    "Registry installs pin the reviewed revision. Drop --ref, or install from an explicit github:owner/repository source to choose a revision.",
  );
});

test("a list that cannot be reached is named, with what to do", async () => {
  const url = await serve(clean, (request) => request.socket.destroy());
  await start(url);
  await expect(ctx.client.installPluginSource({ source: "fixture/example" })).rejects.toThrow(
    `Could not reach plugin registry ${url}/plugins/fixture/example.json. Plugin fixture/example was not installed. Retry or use an explicit npm: or github: source.`,
  );
});

test("a name that is not in the list is explained", async () => {
  const requests: unknown[] = [];
  const url = await serve(clean, (request, response) => {
    requests.push(request.url);
    response.writeHead(404).end();
  });
  await start(url);
  await expect(ctx.client.installPluginSource({ source: "fixture/missing" })).rejects.toThrow(
    "If you intended a local directory, use ./fixture/missing. If you intended a GitHub source, use git:fixture/missing, or a full Git URL for another Git host.",
  );
  expect(requests).toEqual(["/plugins/fixture/missing.json"]);
});

test("the daemon passes the list on", async () => {
  const requests: unknown[] = [];
  const shown = { kind: "git", commit: "a".repeat(40) };
  const artifact = { ...shown, remote: "https://github.com/acme/example.git", pluginPath: "." };
  const url = await serve(clean, (request, response) => {
    requests.push([request.url, request.headers["x-paseo-install"]]);
    const plugin = { ...LISTED, artifact };
    const isIndex = request.url!.endsWith("index.json");
    response.end(JSON.stringify(isIndex ? { ...INDEX, plugins: [plugin] } : { ...plugin, readme: "# Test" }));
  });
  await start(url);
  expect(await ctx.client.listPluginRegistry()).toMatchObject({ ...INDEX, plugins: [{ id: ID, artifact: shown }] });
  expect(await ctx.client.getRegistryPlugin(ID)).toMatchObject({ id: ID, name: "Example", readme: "# Test", artifact: shown });
  expect(requests.at(-1)).toEqual([`/plugins/${ID}.json`, undefined]);
});

test("a plugin from a private list keeps to it, also when the usual list changes", async () => {
  const folder = await testFolder(clean);
  const repository = await PluginRepository.create(path.join(folder, "repository"), "packages/example");
  const artifact = { kind: "git", remote: repository.url, commit: repository.head, pluginPath: "packages/example" };
  const requests: unknown[] = [];
  let missing = false;
  const url = await serve(clean, (request, response) => {
    requests.push([request.url, request.headers["x-paseo-install"], request.headers.authorization]);
    if (missing) response.writeHead(404).end();
    else response.end(JSON.stringify({ ...LISTED, artifact, readme: "# Test" }));
  });
  const pluginRegistries = { [new URL(url).host]: { authorization: "Bearer test" } };
  const home = { paseoHomeRoot: path.join(folder, "home"), config: { pluginRegistries } };
  await start(`${url}/internal`, home);
  const plugin = await ctx.client.installPluginSource({ source: ID });
  const registry = { url: `${url}/internal`, id: ID };
  expect(plugin).toMatchObject({ id: PLUGIN, status: "running" });
  expect(plugin.installation).toEqual({
    identity: { kind: "git", remote: repository.url, pluginPath: "packages/example", registry },
    currentRevision: repository.head,
  });
  expect((await preview(PLUGIN)).outcome).toBe("current");
  missing = true;
  expect(await preview(PLUGIN)).toMatchObject({
    outcome: "error",
    error: expect.stringContaining("Check that the installed plugin is still published in this registry before updating"),
  });
  const address = `/internal/plugins/${ID}.json`;
  expect(requests).toEqual([
    [address, "1", "Bearer test"],
    [address, undefined, "Bearer test"],
    [address, undefined, "Bearer test"],
  ]);
});

test("the commit in the list decides whether there is an update", async () => {
  const repository = await PluginRepository.create(path.join(await testFolder(clean), "repository"));
  const first = repository.head;
  const second = await repository.commit({ "revision.txt": "second" });
  let commit = first;
  await start(await serve(clean, list(() => ({ kind: "git", remote: repository.url, commit }))));
  await ctx.client.installPluginSource({ source: ID, id: "forward" });
  commit = second;
  expect(await preview("forward")).toMatchObject({ outcome: "update", proposal: { id: "forward" } });
  await ctx.client.installPluginSource({ source: ID, id: "newer" });
  commit = first;
  const newer = await preview("newer");
  expect(newer.outcome).toBe("installed-newer");
  expect(newer.proposal).toBeUndefined();
});

test("only the npm package in the list is installed, also through a mirror", async () => {
  const packages = npmPluginPackages();
  const npm = await startNpmRegistry(packages);
  clean.push(() => npm.close());
  const published = async (version: string) => {
    const answer = await fetch(`${npm.url}/paseo-fixture-plugin`, { headers: { authorization: "Bearer fixture-token" } });
    const { dist } = ((await answer.json()) as Published).versions[version]!;
    return { kind: "npm", package: "paseo-fixture-plugin", version, resolved: dist.tarball, integrity: dist.integrity };
  };
  type Published = { versions: Record<string, { dist: { tarball: string; integrity: string } }> };
  const intents: unknown[] = [];
  const first = await published("1.0.0");
  const second = await published("1.1.0");
  let pin = first;
  const url = await serve(clean, list(() => pin, intents));
  await start(url, { npm: true, env: { ...npm.env, npm_config_omit_lockfile_registry_resolved: "true" } });
  const plugin = await ctx.client.installPluginSource({ source: ID });
  expect(plugin).toMatchObject({ id: "npm-review", status: "running", installation: { currentRevision: "1.0.0" } });
  expect((await preview("npm-review")).outcome).toBe("current");
  pin = second;
  const found = await preview("npm-review");
  const { kind, version, resolved, integrity } = second;
  expect(found).toMatchObject({ outcome: "update", target: { kind, version, resolved, integrity } });
  const [updated] = await ctx.client.applyPluginUpdates([found.proposal!]);
  expect(updated).toMatchObject({ outcome: "updated", plugin: { installation: { currentRevision: "1.1.0" } } });
  expect(updated!.plugin!.installation!.identity).toMatchObject({ registry: { url, id: ID } });
  expect(intents.slice(0, 3)).toEqual(["1", undefined, undefined]);
  pin = first;
  expect((await preview("npm-review")).outcome).toBe("installed-newer");
  pin = { ...first, integrity: "sha512-YWJj" };
  await expect(ctx.client.installPluginSource({ source: ID, id: "changed" })).rejects.toThrow("changed since review");
  // The public list names npm's own addresses, which a mirror does not have.
  pin = { ...first, resolved: "https://registry.npmjs.org/paseo-fixture-plugin/-/paseo-fixture-plugin-1.0.0.tgz" };
  expect(await ctx.client.installPluginSource({ source: ID, id: "mirrored" })).toMatchObject({
    status: "running",
    installation: { currentRevision: "1.0.0" },
  });
});
