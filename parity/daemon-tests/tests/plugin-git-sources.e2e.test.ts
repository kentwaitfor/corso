// From Paseo 0.22.4, packages/server/src/server/plugins/managed-source.test.ts and managed-update.e2e.test.ts. Paseo
// tests the first inside its daemon. Here everything goes through a client.
import { mkdir, readdir, readFile, rename, rm, unlink, writeFile } from "node:fs/promises";
import path from "node:path";
import { afterEach, beforeEach, expect, test } from "vitest";
import { createDaemonTestContext, type DaemonTestContext } from "../support/daemon-test-context.ts";
import { gitIn, gitServer, PLUGIN, PluginRepository, serve, testFolder } from "../support/plugin-repository.ts";

const clean: (() => Promise<unknown>)[] = [];
let ctx: DaemonTestContext;
let root: string;
let repository: PluginRepository;

beforeEach(async () => {
  root = await testFolder(clean);
  repository = await PluginRepository.create(path.join(root, "repository"));
});
afterEach(async () => {
  for (const undo of clean.splice(0).reverse()) await undo();
});

async function start(env: Record<string, string> = {}): Promise<void> {
  ctx = await createDaemonTestContext({ config: { pluginsEnabled: true }, env });
  clean.push(() => ctx.cleanup());
}
/** Git may use HTTP, and no helper of the machine that keeps passwords. */
const HTTP = { GIT_ALLOW_PROTOCOL: "file:http", GIT_CONFIG_PARAMETERS: "'credential.helper='" };

const install = (source: string, more: { id?: string; ref?: string } = {}) => ctx.client.installPluginSource({ source, ...more });
const listed = async (id = PLUGIN) => (await ctx.client.listPlugins()).find((plugin) => plugin.id === id)!;
const preview = async (pluginId = PLUGIN, ref?: string) =>
  (await ctx.client.previewPluginUpdates({ pluginId, ...(ref && { target: { kind: "git", ref } }) }))[0]!;
const apply = async (from: Awaited<ReturnType<typeof preview>>) => (await ctx.client.applyPluginUpdates([from.proposal!]))[0]!;
const records = () => path.join(ctx.daemon.paseoHome, "plugins", "sources.json");
const staged = () => readdir(path.join(ctx.daemon.paseoHome, "plugins", ".staging"));

test("the name and password in an address stay out of the error when copying fails", async () => {
  await start(HTTP);
  const url = await serve(clean, (_request, response) => {
    response.writeHead(500, { "Content-Type": "text/plain" }).end("clone rejected for oauth2:super-secret\n");
  });
  const failure = install(`git:${url.replace("//", "//oauth2:super-secret@")}/missing.git`);
  await expect(failure).rejects.toThrow("500");
  await expect(failure).rejects.toThrow("clone rejected for [redacted]:[redacted]");
  await expect(failure).rejects.not.toThrow(/oauth2|super-secret/);
  expect(await staged()).toEqual([]);
});

test("the short names for GitHub mean the same source", async () => {
  await start({
    GIT_CONFIG_COUNT: "1",
    GIT_CONFIG_KEY_0: `url.${repository.url}.insteadOf`,
    GIT_CONFIG_VALUE_0: "https://github.com/fixture/repository.git",
  });
  const remote = "https://github.com/fixture/repository.git";
  for (const source of ["github:fixture/repository", "git:fixture/repository", remote]) {
    expect(await install(source)).toMatchObject({
      id: PLUGIN,
      status: "running",
      source: "git",
      remote,
      commit: repository.head,
      installation: { identity: { kind: "git", remote, pluginPath: "." }, currentRevision: repository.head },
    });
    expect(JSON.parse(await readFile(records(), "utf8"))).toEqual({ [PLUGIN]: { kind: "git", remote } });
    expect((await preview()).outcome).toBe("current");
    await ctx.client.removePlugin(PLUGIN);
    expect(JSON.parse(await readFile(records(), "utf8"))).toEqual({});
    expect(await ctx.client.listPlugins()).toEqual([]);
  }
});

test("only the files of the installed commit are downloaded", async () => {
  await repository.commit({ "history-only.bin": "x".repeat(256 * 1024) });
  const old = repository.git("rev-parse", "HEAD:history-only.bin");
  await unlink(path.join(repository.folder, "history-only.bin"));
  await repository.commit({});
  repository.git("config", "uploadpack.allowFilter", "true");
  repository.git("config", "uploadpack.allowAnySHA1InWant", "true");
  await start();
  const plugin = await install(`git:${repository.url}`);
  const copy = gitIn(plugin.path, "rev-parse", "--show-toplevel");
  expect(gitIn(copy, "rev-list", "--objects", "--all", "--missing=print").split("\n")).toContain(`?${old}`);
});

test("a plugin that needs a name and a password is installed and updated without saving them in the copy", async () => {
  await start(HTTP);
  const bare = path.join(root, "served", "plugin.git");
  gitIn(root, "clone", "-q", "--bare", repository.folder, bare);
  gitIn(bare, "config", "uploadpack.allowFilter", "true");
  const posts: string[] = [];
  const url = await serve(clean, gitServer(path.dirname(bare), posts));
  const plugin = await install(`${url.replace("//", "//fixture:fake-secret@")}/plugin.git`);
  expect(plugin.installation!.identity).toEqual({ kind: "git", remote: `${url}/plugin.git`, pluginPath: "." });
  expect(posts.length).toBeGreaterThanOrEqual(2);
  expect(new Set(posts)).toEqual(new Set(["/plugin.git/git-upload-pack"]));
  const config = await readFile(path.join(plugin.path, ".git", "config"), "utf8");
  expect(config).not.toContain("fake-secret");
  expect(config).toContain("https://paseo.invalid/plugin.git");
  expect(config).toContain("partialclonefilter = blob:none");
  const before = posts.length;
  const latest = await repository.commit({ "index.server.ts": "export default () => () => 'updated';\n" });
  repository.git("push", "-q", bare, "main");
  const found = await preview();
  expect(found.target).toEqual({ kind: "git", commit: latest });
  const { plugin: updated } = await apply(found);
  expect(await readFile(path.join(updated!.path, "index.server.ts"), "utf8")).toContain("updated");
  expect(updated!.installation).toEqual({ ...plugin.installation, currentRevision: latest });
  expect(posts.length - before).toBeGreaterThanOrEqual(2);
});

test("a reviewed commit that is no longer in the repository is not installed", async () => {
  await start();
  const plugin = await install(repository.url);
  await repository.commit({ "index.server.ts": "export default () => () => 'v2';\n" });
  const found = await preview();
  expect(found.outcome).toBe("update");
  await repository.commit({ "index.server.ts": "export default () => () => 'v2-amended';\n" }, "--amend");
  expect(await apply(found)).toMatchObject({ outcome: "error", error: expect.stringContaining("Git command failed") });
  expect(await listed()).toEqual(plugin);
  expect(await staged()).toEqual([]);
});

test("branches, tags and commits are all updated to the newest commit, and only to the one that was reviewed", async () => {
  await start();
  const first = repository.head;
  repository.git("tag", "v1");
  const refs = [undefined, "main", "v1", first];
  for (const [index, ref] of refs.entries()) await install(repository.url, { id: `review-${index}`, ref });
  const saved = JSON.parse(await readFile(records(), "utf8"));
  Object.assign(saved["review-2"], { commit: "obsolete", requestedRef: "v0", trackingBranch: "missing", checkoutRoot: "/obsolete" });
  delete saved["review-2"].kind;
  await writeFile(records(), JSON.stringify(saved));
  await ctx.daemon.restart();
  await ctx.client.connect();
  repository.git("checkout", "-q", "-b", "new-default");
  const reviewed = await repository.commit({ "revision.txt": "reviewed" });
  const previews = await ctx.client.previewPluginUpdates();
  expect(previews.map(({ id }) => id)).toEqual(refs.map((_, index) => `review-${index}`));
  for (const one of previews)
    expect(one).toMatchObject({ outcome: "update", current: { currentRevision: first }, target: { kind: "git", commit: reviewed } });
  expect(await ctx.client.getPluginSourceStatus("review-2")).toMatchObject([
    { id: "review-2", source: "git", remote: repository.url, currentCommit: first, latestCommit: reviewed, updateAvailable: true },
  ]);
  const moved = await repository.commit({ "revision.txt": "moved after review" });
  const { plugin } = await apply(previews[0]!);
  expect(plugin!.installation).toEqual({ ...previews[0]!.current, currentRevision: reviewed });
  expect(await readFile(path.join(plugin!.path, "revision.txt"), "utf8")).toBe("reviewed");
  expect(await preview("review-0")).toMatchObject({ target: { commit: moved } });
  expect(await apply(previews[0]!)).toMatchObject({ outcome: "error", error: expect.stringContaining("changed since review") });
  expect(await preview("review-0", first.slice(0, 8))).toMatchObject({ target: { commit: first } });
});

test("a plugin in a folder of a repository stays that plugin after an update", async () => {
  const nested = await PluginRepository.create(path.join(root, "nested"), "plugins/review");
  await start();
  const plugin = await install(`${nested.url}:plugins/review`);
  expect(plugin.installation!.identity).toEqual({ kind: "git", remote: nested.url, pluginPath: "plugins/review" });
  const latest = await nested.commit({ "plugins/review/revision.txt": "new" });
  const { plugin: updated } = await apply(await preview());
  expect(updated!.installation).toEqual({ ...plugin.installation, currentRevision: latest });
});

test("an older newest commit is not offered, unless the user asks for it", async () => {
  await start();
  const first = repository.head;
  const second = await repository.commit({ "revision.txt": "second" });
  await install(repository.url, { id: "forward", ref: first });
  expect(await preview("forward")).toMatchObject({ outcome: "update", proposal: { id: "forward" } });
  await install(repository.url, { ref: second });
  repository.git("reset", "-q", "--hard", first);
  const newer = await preview();
  expect(newer.outcome).toBe("installed-newer");
  expect(newer.proposal).toBeUndefined();
  expect(await preview(PLUGIN, first)).toMatchObject({ outcome: "update", proposal: { id: PLUGIN } });
  await repository.commit({ "revision.txt": "diverged" });
  expect(await preview()).toMatchObject({ outcome: "update", proposal: { id: PLUGIN } });
});

test("a plugin update that cannot save its source keeps the previous plugin running", async () => {
  await repository.commit({ "index.client.ts": 'export default function contribute() { return () => "before-update"; }' });
  await start();
  const installed = await install(repository.url);
  const readBundle = async () => (await ctx.client.getPluginCatalog()).find((plugin) => plugin.id === PLUGIN)?.clientBundle;
  const previousBundle = await readBundle();
  expect(previousBundle).toContain("before-update");
  await repository.commit({ "index.client.ts": 'export default function contribute() { return () => "after-update"; }' });
  const found = await preview(PLUGIN, repository.head);
  const config = path.join(ctx.daemon.paseoHome, "config.json");
  const backup = path.join(ctx.daemon.paseoHome, "config.before-update.json");
  await rename(config, backup);
  try {
    await mkdir(config);
    expect(await apply(found)).toMatchObject({ id: PLUGIN, outcome: "error", error: expect.stringMatching(/EISDIR|is a directory/i) });
    expect(await listed()).toMatchObject({ path: installed.path, status: "running" });
    expect(await readBundle()).toBe(previousBundle);
    expect(await readdir(path.join(ctx.daemon.paseoHome, "plugins", PLUGIN))).toEqual([path.basename(path.dirname(installed.path))]);
  } finally {
    await rm(config, { recursive: true, force: true });
    await rename(backup, config);
  }
  expect(await apply(found)).toMatchObject({ id: PLUGIN, outcome: "updated" });
  expect(await readBundle()).toContain("after-update");
});

test("an update that does not start brings the previous plugin back", async () => {
  await start();
  const installed = await install(repository.url);
  await repository.commit({ "index.server.ts": "export default () => { throw new Error('Not today'); };" });
  expect(await apply(await preview())).toMatchObject({ outcome: "error", error: expect.stringContaining("Not today") });
  expect(await listed()).toEqual(installed);
  await expect(ctx.client.previewPluginUpdates({ target: { kind: "git", ref: "main" } })).rejects.toThrow(
    "An explicit update target requires one plugin ID",
  );
  await expect(ctx.client.updatePluginSources(PLUGIN)).rejects.toThrow("Update the client to review plugin updates");
});
