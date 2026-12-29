// What plugins are told that make, delete and restore worktrees, and what comes of their answers. These tests are ours.
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { mkdir, mkdtemp, realpath, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { afterEach, beforeEach, expect, test } from "vitest";
import { DaemonClient } from "../support/daemon-client.ts";
import { TestDaemon } from "../support/daemon-program.ts";
import { readPaseoWorktreeMetadata } from "../support/original-worktrees.ts";

const ORIGIN = "git@github.com:team/app.git";
const FORK = "git@github.com:Ann/app.git";
const TARGET = "api graphql -f query=\nquery PullRequestCheckoutTarget(";
const FROM_FORK = { kind: "change_request", forge: "github", number: 7, headRepository: "Ann/app" };

let root: string;
let repository: string;
let daemon: TestDaemon;
let client: DaemonClient;

beforeEach(async () => {
  root = await realpath(await mkdtemp(path.join(tmpdir(), "paseo-worktree-requests-")));
  repository = path.join(root, "repo");
  await mkdir(repository);
  git("init", "-q", "-b", "main");
  git("config", "commit.gpgsign", "false");
  await writeFile(path.join(repository, "README.md"), "hello\n");
  git("add", ".");
  git("commit", "-q", "-m", "one");
  daemon = await TestDaemon.start({ gh: true });
  client = new DaemonClient({ url: `ws://127.0.0.1:${daemon.port}/ws` });
  await client.connect();
  await client.patchDaemonConfig({ pluginsEnabled: true });
}, 60_000);

afterEach(async () => {
  await client.close();
  await daemon.close();
  await rm(root, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 });
}, 60_000);

function git(...args: string[]): string {
  const person = ["-c", "user.name=T", "-c", "user.email=t@example.com"];
  return execFileSync("git", [...person, ...args], { cwd: repository, encoding: "utf8", stdio: "pipe" }).trim();
}

const at = (name: string) => path.join(root, name);

/** A plugin that notes everything it is asked, and does it unless a file tells it something else. */
async function install(id: string): Promise<void> {
  const folder = at(id);
  await mkdir(folder);
  await writeFile(path.join(folder, "paseo-plugin.json"), JSON.stringify({ id, requirements: { paseo: ">=0.17.0" } }));
  await writeFile(
    path.join(folder, "index.server.ts"),
    `import { execFileSync } from "node:child_process";
import { appendFileSync, existsSync, readFileSync } from "node:fs";
import path from "node:path";

const wish = (task) => {
  const file = path.join(${JSON.stringify(root)}, "${id}-" + task);
  return existsSync(file) ? readFileSync(file, "utf8") : "";
};
export default function contribute(server) {
  const note = (task, request) =>
    appendFileSync(${JSON.stringify(at("asked.jsonl"))}, JSON.stringify({ plugin: "${id}", task, request }) + "\\n");
  const git = (request, ...args) => execFileSync("git", args, { cwd: request.repoRoot, stdio: "pipe" });
  return server.registerWorktreeManager({
    async create(request) {
      note("create", request);
      const wanted = wish("create");
      if (wanted === "decline") return;
      const target = path.join(${JSON.stringify(root)}, "${id}-" + request.slug);
      if (request.kind === "checkout-branch") git(request, "worktree", "add", target, request.branch);
      else git(request, "worktree", "add", "-b", request.branch, target, wanted || request.headSha || request.startPoint || request.baseRef);
      return { type: "created", path: target };
    },
    async restore(request) {
      note("restore", request);
      const wanted = wish("restore");
      if (wanted === "decline") return;
      const { target } = request;
      const place = wanted === "elsewhere" ? request.path + "-2" : request.path;
      const start = { branch: [target.branch], commit: ["--detach", target.commit], "from-base": ["-b", target.branch, target.baseRef] };
      const [last, ...options] = [...start[target.type]].reverse();
      git(request, "worktree", "add", ...options.reverse(), place, wanted === "wrong commit" ? "main" : last);
      return { type: "restored", path: place };
    },
    async remove(request) {
      note("remove", request);
      if (wish("remove") === "decline") return;
      git(request, "worktree", "remove", "--force", request.path);
      return { type: "removed" };
    },
  });
}
`,
  );
  expect((await client.installDirectoryPlugin(folder)).status).toBe("running");
}

const wish = (plugin: string, task: string, what: string) => writeFile(at(`${plugin}-${task}`), what);

/** What the plugins were asked since the last time. */
let read = 0;
beforeEach(() => void (read = 0));
function asked(): { plugin: string; task: string; request: Record<string, unknown> }[] {
  const file = at("asked.jsonl");
  const lines = existsSync(file) ? readFileSync(file, "utf8").trim().split("\n") : [];
  const news = lines.slice(read).map((line) => JSON.parse(line));
  read = lines.length;
  return news;
}

type Source = Omit<Extract<Parameters<DaemonClient["createWorkspace"]>[0]["source"], { kind: "worktree" }>, "kind">;

const create = (source: Source) =>
  client.createWorkspace({ source: { kind: "worktree", cwd: repository, ...source } });

async function made(source: Source): Promise<{ id: string; folder: string }> {
  const { workspace, error } = await create(source);
  expect(error).toBeNull();
  return { id: workspace!.id, folder: workspace!.workspaceDirectory };
}

/** The plugin that the daemon's list of workspaces names. */
function manager(id: string): unknown {
  const file = path.join(daemon.paseoHome, "projects", "workspaces.v2.json");
  const records = JSON.parse(readFileSync(file, "utf8")) as { workspaceId: string; worktreeManagerPluginId?: string }[];
  return records.find((record) => record.workspaceId === id)?.worktreeManagerPluginId;
}

test("plugins are asked in the order of their ids until one makes the worktree", async () => {
  await install("second");
  await install("first");
  await wish("first", "create", "decline");
  git("branch", "topic");

  const fresh = await made({ worktreeSlug: "fresh" });
  expect(fresh.folder).toBe(at("second-fresh"));
  expect(manager(fresh.id)).toBe("second");
  const creation = {
    repoRoot: repository,
    sourceCheckout: repository,
    branch: "fresh",
    slug: "fresh",
    path: expect.stringMatching(/\/fresh$/),
    kind: "branch-off",
    baseRef: "refs/heads/main",
    untrusted: false,
  };
  expect(asked()).toEqual([
    { plugin: "first", task: "create", request: creation },
    { plugin: "second", task: "create", request: creation },
  ]);

  const topic = await made({ action: "checkout", refName: "topic" });
  expect(topic.folder).toBe(at("second-topic"));
  const { baseRef: _, ...known } = { ...creation, branch: "topic", slug: "topic", kind: "checkout-branch" };
  expect(asked()[1]!.request).toEqual({ ...known, path: expect.stringMatching(/\/topic$/) });
  expect(await readPaseoWorktreeMetadata(topic.folder)).toMatchObject({
    baseRef: "refs/heads/main",
    worktreeManagerPluginId: "second",
  });

  // Only the one that made it is asked to delete it.
  expect((await client.archiveWorkspace(fresh.id)).error).toBeNull();
  expect(existsSync(fresh.folder)).toBe(false);
  expect(asked()).toEqual([
    {
      plugin: "second",
      task: "remove",
      request: { repoRoot: repository, path: fresh.folder, branch: "fresh", reason: "archive", force: false, untrusted: false },
    },
  ]);

  // If it does not want to, Git does it.
  await wish("second", "remove", "decline");
  expect((await client.archiveWorkspace(topic.id)).error).toBeNull();
  expect(existsSync(topic.folder)).toBe(false);
  expect(asked()).toHaveLength(1);
}, 60_000);

test("a worktree without a branch comes back with its commit, or not at all", async () => {
  await install("keeper");
  await client.fetchWorkspaces({ subscribe: {} });
  const { id, folder } = await made({ worktreeSlug: "apart" });
  const within = (...args: string[]) => git("-C", folder, ...args);
  within("checkout", "-q", "--detach");
  within("commit", "-q", "--allow-empty", "-m", "two");
  const commit = within("rev-parse", "HEAD");
  // The daemon has to see it before the folder goes.
  const branch = async () => {
    const { entries } = await client.fetchWorkspaces();
    return entries.find((entry) => entry.id === id)?.gitRuntime?.currentBranch;
  };
  await expect.poll(branch, { timeout: 15_000 }).toBeNull();
  expect((await client.archiveWorkspace(id)).error).toBeNull();
  expect(asked().at(-1)!.request).toMatchObject({ branch: null, reason: "archive" });

  await wish("keeper", "restore", "wrong commit");
  await expect(client.restoreWorkspace(id)).rejects.toThrow(
    `Plugin keeper did not restore the expected detached commit ${commit}`,
  );
  const restoring = {
    repoRoot: repository,
    path: folder,
    target: { type: "commit", commit },
    baseRef: "refs/heads/main",
    untrusted: false,
  };
  expect(asked()).toEqual([
    { plugin: "keeper", task: "restore", request: restoring },
    {
      plugin: "keeper",
      task: "remove",
      request: { repoRoot: repository, path: folder, branch: null, reason: "rollback", force: true, untrusted: false },
    },
  ]);
  expect(existsSync(folder)).toBe(false);

  await wish("keeper", "restore", "");
  await client.restoreWorkspace(id);
  expect(within("rev-parse", "HEAD")).toBe(commit);
  expect(within("branch", "--show-current")).toBe("");
  expect(manager(id)).toBe("keeper");
}, 60_000);

test("a worktree that a plugin puts elsewhere is deleted, and one that it does not want comes from Git", async () => {
  await install("keeper");
  const { id, folder } = await made({ worktreeSlug: "moved" });
  expect((await client.archiveWorkspace(id)).error).toBeNull();

  await wish("keeper", "restore", "elsewhere");
  await expect(client.restoreWorkspace(id)).rejects.toThrow(`Plugin keeper restored worktree to ${folder}-2, expected ${folder}`);
  expect([existsSync(folder), existsSync(`${folder}-2`)]).toEqual([false, false]);
  expect(manager(id)).toBe("keeper");

  await wish("keeper", "restore", "decline");
  await client.restoreWorkspace(id);
  expect(git("-C", folder, "branch", "--show-current")).toBe("moved");
  expect(manager(id)).toBeUndefined();
  expect(await readPaseoWorktreeMetadata(folder)).not.toHaveProperty("worktreeManagerPluginId");
}, 60_000);

test("a plugin gets the newest commit of a pull request, and has to check it out", async () => {
  const start = git("rev-parse", "HEAD");
  git("remote", "add", "origin", ORIGIN);
  for (const [name, address] of [["there", ORIGIN], ["fork", FORK]] as const) {
    git("init", "-q", "--bare", "-b", "main", at(`${name}.git`));
    git("config", `url.${at(`${name}.git`)}.insteadOf`, address);
  }
  git("push", "-q", "origin", "main");
  git("commit", "-q", "--allow-empty", "-m", "foreign");
  const head = git("rev-parse", "HEAD");
  git("push", "-q", "origin", "HEAD:refs/pull/7/head");
  git("push", "-q", FORK, "HEAD:refs/heads/fix");
  git("reset", "-q", "--hard", start);
  const pullRequest = {
    number: 7,
    baseRefName: "main",
    headRefName: "fix",
    isCrossRepository: true,
    headRepositoryOwner: { login: "Ann" },
    headRepository: { sshUrl: FORK, url: "https://github.com/Ann/app" },
  };
  daemon.gh.answer(
    { to: "api --hostname github.com --silent user" },
    { to: "repo view", json: { owner: { login: "team" }, name: "app", parent: null, defaultBranchRef: { name: "main" } } },
    { to: TARGET, json: { data: { repository: { pullRequest } } } },
  );
  await install("keeper");
  const source: Source = { action: "checkout", checkoutSource: { kind: "change_request", number: 7 } };

  await wish("keeper", "create", "main");
  const refused = await create(source);
  expect(refused.error).toContain(`Plugin keeper checked out ${start}, expected change request head ${head}`);
  const [creation, rollback] = asked();
  expect(creation!.request).toMatchObject({
    kind: "checkout-change-request",
    forge: "github",
    changeRequestNumber: 7,
    branch: "ann/fix",
    headRef: "fix",
    baseRef: "main",
    headSha: head,
    untrusted: true,
  });
  expect(rollback).toMatchObject({ task: "remove", request: { reason: "rollback", force: true, untrusted: true } });
  git("branch", "-D", "ann/fix");

  await wish("keeper", "create", "");
  const { id, folder } = await made(source);
  expect(git("-C", folder, "rev-parse", "HEAD")).toBe(head);
  expect(manager(id)).toBe("keeper");
  expect(await readPaseoWorktreeMetadata(folder)).toMatchObject({
    baseRef: "refs/remotes/origin/main",
    changeRequestLookupTarget: { headRef: "fix", headRepositoryOwner: "Ann", changeRequestNumber: 7, localBranchName: "ann/fix" },
    untrustedSource: FROM_FORK,
    worktreeManagerPluginId: "keeper",
  });
  expect(git("config", "branch.ann/fix.merge")).toBe("refs/heads/fix");
}, 60_000);
