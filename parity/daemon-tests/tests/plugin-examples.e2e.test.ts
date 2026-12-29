// Runs the example plugins from Paseo 0.22.4's own source on the original and on the daemon under test, and compares what
// clients see. The examples are not copied here: PARITY_PASEO_SOURCE names a folder with Paseo's source. Without it, the
// copy that parity/browser-tests makes is used. Without that one too, the tests are left out.
import { existsSync, readdirSync } from "node:fs";
import { cp, mkdir, realpath, writeFile } from "node:fs/promises";
import path from "node:path";
import { afterEach, expect, test } from "vitest";
import { DaemonClient } from "../support/daemon-client.ts";
import { TestDaemon } from "../support/daemon-program.ts";
import { git } from "../support/git-work.ts";
import { testFolder } from "../support/plugin-repository.ts";

const SOURCE = process.env.PARITY_PASEO_SOURCE ?? path.join(import.meta.dirname, "..", "..", "browser-tests", "paseo");
const EXAMPLES = path.join(SOURCE, "plugin-examples");
const NAMES = existsSync(EXAMPLES) ? readdirSync(EXAMPLES).filter((name) => existsSync(path.join(EXAMPLES, name, "paseo-plugin.json"))) : [];

const clean: (() => Promise<unknown>)[] = [];
afterEach(async () => {
  for (const undo of clean.splice(0).reverse()) await undo();
});

/** A daemon with a copy of the examples, and a repository to work in. */
class Side {
  readonly #known = new Map<string, string>();
  readonly daemon: TestDaemon;
  readonly client: DaemonClient;
  readonly root: string;
  readonly repository: string;

  private constructor(daemon: TestDaemon, client: DaemonClient, root: string, repository: string) {
    this.daemon = daemon;
    this.client = client;
    this.root = root;
    this.repository = repository;
  }

  static async start(original: boolean): Promise<Side> {
    const root = await realpath(await testFolder(clean));
    await cp(EXAMPLES, path.join(root, "examples"), { recursive: true });
    const repository = path.join(root, "repository");
    await mkdir(repository);
    await writeFile(path.join(repository, "README.md"), "# Title\n\nWords\n\n## Part\n");
    await writeFile(path.join(repository, "code.ts"), "// TODO: write it\nexport {};\n// FIXME later\n");
    git(repository, ["init", "-q", "-b", "main"]);
    git(repository, ["add", "-A"]);
    git(repository, ["-c", "user.name=t", "-c", "user.email=t@example.com", "commit", "-qm", "first"]);
    const daemon = await TestDaemon.start({ original });
    clean.push(() => daemon.close());
    const client = new DaemonClient({ url: daemon.url });
    clean.push(() => client.close());
    await client.connect();
    await client.fetchAgents({ subscribe: {} });
    await client.patchDaemonConfig({ pluginsEnabled: true });
    return new Side(daemon, client, root, repository);
  }

  install(name: string) {
    return this.client.installDirectoryPlugin(path.join(this.root, "examples", name));
  }

  /** Returns their ids, which are not always the names of their folders. */
  async installAll<Name extends string>(names: Name[]): Promise<Record<Name, string>> {
    const ids: [string, string][] = [];
    for (const name of names) ids.push([name, (await this.install(name)).id]);
    return Object.fromEntries(ids) as Record<Name, string>;
  }

  /** The same text for both daemons: no folders, ids, ports and times of one of them. */
  masked(value: unknown): unknown {
    // Only the name of a turn is not the same: Paseo takes the provider's, and Corso its own.
    const number = (kind: string) => (found: string) => {
      if (!this.#known.has(found)) this.#known.set(found, `<${kind} ${this.#known.size}>`);
      return this.#known.get(found)!;
    };
    const text = JSON.stringify(sorted(value ?? null))
      .replace(/"turnId":"[^"]+"/g, '"turnId":"<turn>"')
      .replace(/[^\s"]*\/node_modules\/esbuild\//g, "<esbuild>/")
      .replace(/Bearer [A-Za-z0-9_-]+/g, "Bearer <key>")
      .replaceAll(this.root, "<root>")
      .replaceAll(this.daemon.userHome, "<home>")
      .replaceAll(this.daemon.workDir, "<work>")
      .replaceAll(`127.0.0.1:${this.daemon.port}`, "<address>")
      .replace(/\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?Z/g, "<time>")
      .replace(/[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/g, number("id"))
      .replace(/\b(wks|prj|agt|srv|turn|msg|ntf|item)_[A-Za-z0-9_-]+/g, number("id"));
    return JSON.parse(text);
  }
}

/** With the fields of all objects in the same order, because the ids are counted. */
function sorted(value: unknown): unknown {
  if (Array.isArray(value)) return value.map(sorted);
  if (typeof value !== "object" || value === null) return value;
  return Object.fromEntries(Object.entries(value).sort(([a], [b]) => (a < b ? -1 : 1)).map(([name, one]) => [name, sorted(one)]));
}

/** The answer, or why there is none. */
const answer = (asked: Promise<unknown>): Promise<unknown> => asked.catch((error: Error) => ({ error: error.message }));

async function both(play: (side: Side) => Promise<unknown>): Promise<void> {
  const [original, ours] = await Promise.all([true, false].map(async (isOriginal) => {
    const side = await Side.start(isOriginal);
    return side.masked(await play(side));
  }));
  // To see all differences, name a folder here and compare the two files.
  const folder = process.env.PARITY_EXAMPLES_OUTPUT;
  if (folder) {
    const name = expect.getState().currentTestName?.replace(/\W+/g, "-");
    await writeFile(path.join(folder, `${name}.original.json`), JSON.stringify(original, null, 1));
    await writeFile(path.join(folder, `${name}.ours.json`), JSON.stringify(ours, null, 1));
  }
  expect(ours).toEqual(original);
}

test.runIf(NAMES.length > 0)("each example loads with the same result, and gives the app the same code", { timeout: 240_000 }, async () => {
  await both(async (side) => {
    const { client } = side;
    const seen: Record<string, unknown> = {};
    // Not those that a daemon has by itself: some of Paseo's come in a later phase.
    const providers = async () => (await client.getProvidersSnapshot({ cwd: side.repository })).entries;
    const usual = new Set((await providers()).map(({ provider }) => provider));
    const added = async () => (await providers()).filter(({ provider }) => !usual.has(provider));
    // Paseo's list can say of a provider that it is still loading.
    const known = async () => {
      await expect.poll(async () => (await added()).filter(({ status }) => status === "loading"), { timeout: 20_000 }).toEqual([]);
      return added();
    };
    for (const name of NAMES) {
      const installed = (await answer(side.install(name))) as { id?: string };
      const id = installed.id ?? name;
      const catalog = (await client.getPluginCatalog()).filter((one) => one.id === id);
      seen[name] = {
        installed,
        catalog,
        reloaded: await answer(client.reloadPlugin(id)),
        off: await answer(client.disablePlugin(id)),
        on: await answer(client.enablePlugin(id)),
        stderr: ((await answer(client.getPluginLogs(id))) as { stream: string; message: string }[]).filter?.(({ stream }) => stream === "stderr").map(({ message }) => message),
        providers: await known(),
        tunnels: (await client.listTunnelProviders()).providers.map(({ id: tunnel }) => tunnel).sort(),
        removed: await answer(client.removePlugin(id)),
      };
    }
    return { seen, left: await client.listPlugins() };
  });
});

test.runIf(NAMES.length > 0)("the examples answer their own screens the same", { timeout: 60_000 }, async () => {
  await both(async (side) => {
    const { client, repository: cwd } = side;
    const ids = await side.installAll(["local-plugin", "workspace-layout", "media-stream", "linear", "new-workspace-issues", "notifications", "diff-watch"]);
    const ask = (plugin: keyof typeof ids, method: string, input: unknown) => answer(client.invokePluginRpc(ids[plugin], method, input));
    const changes: unknown[] = [];
    const watch = client.observePluginRpc(ids["diff-watch"], "diff.watch", { cwd, from: "HEAD" });
    watch.subscribe({
      snapshot: () => undefined,
      update: (message) => message.type === "plugin.rpc.event" && changes.push(message.payload.event),
    });
    await expect.poll(() => changes.length, { timeout: 10_000 }).toBe(1);
    await writeFile(path.join(cwd, "README.md"), "# Another title\n");
    await expect.poll(() => changes.length, { timeout: 10_000 }).toBe(2);
    const alert = { buildId: "b1", title: "Build failed", body: "On main", key: "b1" };
    const answers = {
      increment: await ask("local-plugin", "increment", { value: 41 }),
      wrong: await ask("local-plugin", "increment", { value: "41" }),
      unknown: await ask("local-plugin", "decrement", {}),
      findings: await ask("workspace-layout", "findings.list", { cwd }),
      outline: await ask("workspace-layout", "outline.read", { cwd, path: "README.md" }),
      noFile: await ask("workspace-layout", "outline.read", { cwd, path: "none.md" }),
      frame: await ask("media-stream", "media.frame.check", new Uint8Array([1, 2, 3, 255])),
      linear: await ask("linear", "issues.search", { query: "x" }),
      issues: await ask("new-workspace-issues", "issues.search", { query: "" }),
      alert: await ask("notifications", "alerts.send", alert),
      again: await ask("notifications", "alerts.send", alert),
    };
    return { answers, changes };
  });
});

test.runIf(NAMES.length > 0)("the examples have the same effect on agents, workspaces and worktrees", { timeout: 120_000 }, async () => {
  await both(async (side) => {
    const { client, daemon, repository: cwd } = side;
    const ids = await side.installAll(["agent-configuration", "agent-tools", "lifecycle-logger", "worktree-placement", "provider-direct", "tunnel-provider"]);
    const codex = await client.createAgent({ provider: "codex", cwd, title: "One", labels: { "notes/enabled": "true" } });
    await client.sendMessage(codex.id, "Hello");
    await client.waitForFinish(codex.id, 20_000);
    const direct = await client.createAgent({ provider: "direct-example", cwd, title: "Two", modeId: "build", model: "example-1" });
    await client.sendMessage(direct.id, "Hello");
    await client.waitForFinish(direct.id, 20_000);
    const items = async (id: string) => (await client.fetchAgentTimeline(id, { direction: "tail", limit: 100 })).entries.map(({ item }) => item);
    const timelines = [await items(codex.id), await items(direct.id)];
    const worktree = await client.createWorkspace({
      source: { kind: "worktree", cwd, action: "branch-off", branchName: "a/b" },
      title: "Tree",
    } as never);
    await client.archiveAgent(codex.id);
    await client.archiveAgent(direct.id);
    if (worktree.workspace) await client.archiveWorkspace(worktree.workspace.id);
    const lines = async () =>
      (await client.getPluginLogs(ids["lifecycle-logger"])).flatMap(({ message }) => (message.startsWith("{") ? [JSON.parse(message) as { hook: string }] : []));
    const count = async () => (await lines()).filter(({ hook }) => hook.endsWith("archive.after")).length;
    await expect.poll(count, { timeout: 10_000 }).toBe(3);
    const [opened] = daemon.codex.requests("thread/start").filter(({ params }) => !params.ephemeral);
    return { timelines, worktree, opened: opened!.params, lines: (await lines()).sort((a, b) => a.hook.localeCompare(b.hook)), tunnels: await client.listTunnelProviders() };
  });
});
