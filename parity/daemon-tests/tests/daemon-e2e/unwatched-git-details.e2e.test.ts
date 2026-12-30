// Written for the port. Paseo tests this only below its daemon: what Git says about a folder is read again if an agent
// worked there while no app was connected.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { afterEach, beforeEach, expect, test } from "vitest";
import { DaemonClient } from "../../support/daemon-client.ts";
import { TestDaemon } from "../../support/daemon-program.ts";

let daemon: TestDaemon;
let root: string;
let cwd: string;

beforeEach(async () => {
  root = realpathSync(mkdtempSync(path.join(tmpdir(), "unwatched-")));
  cwd = path.join(root, "repo");
  mkdirSync(cwd);
  git("init", "-q", "-b", "main");
  writeFileSync(path.join(cwd, "file.txt"), "one\n");
  git("add", ".");
  git("commit", "-q", "-m", "one");
  daemon = await TestDaemon.start();
}, 60_000);

afterEach(async () => {
  await daemon.close();
  rmSync(root, { recursive: true, force: true });
}, 60_000);

function git(...args: string[]): void {
  const person = ["-c", "user.name=T", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false"];
  execFileSync("git", [...person, ...args], { cwd, stdio: "pipe" });
}

async function connected<T>(use: (client: DaemonClient) => Promise<T>): Promise<T> {
  const client = new DaemonClient({ url: daemon.url });
  try {
    await client.connect();
    return await use(client);
  } finally {
    await client.close();
  }
}

/** What an app shows of the workspace that only lists it. */
const listed = (branch: string) =>
  connected(async (client) => {
    await client.fetchWorkspaces({ subscribe: {} });
    const shown = async () => {
      const { entries } = await client.fetchWorkspaces();
      return entries.find((workspace) => workspace.workspaceDirectory === cwd)?.gitRuntime?.currentBranch;
    };
    await expect.poll(shown, { timeout: 15_000 }).toBe(branch);
  });

test("an app shows the branch that an agent left while no app was connected", async () => {
  const id = await connected(async (client) => {
    await client.openProject(cwd);
    const agent = await client.createAgent({ provider: "codex", cwd, modeId: "full-access" });
    return agent.id;
  });
  // The daemon watches a folder for a while after an app opened it. It does not know of that after a restart.
  await daemon.restart();
  await listed("main");

  // This stands for an agent that works for a script, which shows no workspaces.
  await connected(async (client) => {
    git("switch", "-q", "-c", "topic");
    await client.sendMessage(id, "Hello");
    expect((await client.waitForFinish(id, 30_000)).status).toBe("idle");
  });
  await listed("topic");
}, 90_000);
