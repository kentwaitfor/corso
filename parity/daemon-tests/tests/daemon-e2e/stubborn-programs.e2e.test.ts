// Written for the port. Paseo asks a provider's program to end, and kills it if it is still there two seconds later.
import { chmod, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { expect, onTestFinished, test } from "vitest";
import { isRunning } from "../../support/codex-stand-in.ts";
import { createDaemonTestContext } from "../../support/daemon-test-context.ts";

/** A Claude Code that stays when it is asked to end, and writes down its process id. */
async function stubbornClaude(folder: string): Promise<{ program: string; pid: () => Promise<number> }> {
  const program = path.join(folder, "stubborn-claude.cjs");
  const note = path.join(folder, "stubborn-claude.pid");
  const usual = path.join(import.meta.dirname, "../../stand-ins/claude-with-helpers.cjs");
  const lines = [
    `#!${process.execPath}`,
    `if (!process.argv.includes("--version")) {`,
    `  require("node:fs").writeFileSync(${JSON.stringify(note)}, String(process.pid));`,
    `  process.on("SIGTERM", () => {});`,
    `  process.exit = () => {};`,
    `  setInterval(() => {}, 1000);`,
    `}`,
    `require(${JSON.stringify(usual)});`,
  ];
  await writeFile(program, `${lines.join("\n")}\n`);
  await chmod(program, 0o755);
  return { program, pid: async () => Number(await readFile(note, "utf8")) };
}

/** How long a program lasts after its agent is deleted, in milliseconds. */
async function lasts(pid: number, remove: () => Promise<unknown>): Promise<number> {
  expect(isRunning(pid)).toBe(true);
  const begin = performance.now();
  const removed = remove();
  while (isRunning(pid)) {
    if (performance.now() - begin > 15_000) throw new Error("The program is still there");
    await delay(10);
  }
  const lasted = performance.now() - begin;
  await removed;
  return lasted;
}

function expectTwoSeconds(lasted: number): void {
  expect(lasted).toBeGreaterThan(1_900);
  expect(lasted).toBeLessThan(2_800);
}

test("a Codex that does not end is killed after two seconds", async () => {
  const ctx = await createDaemonTestContext();
  onTestFinished(() => ctx.cleanup(), 60_000);
  const { client, daemon } = ctx;
  const agent = await client.createAgent({ provider: "codex", cwd: daemon.workDir });
  await client.sendMessage(agent.id, "Say hello");
  await client.waitForFinish(agent.id, 10_000);
  const pid = daemon.codex.requests("thread/start").at(-1)?.pid ?? 0;
  daemon.codex.hold("exit");
  onTestFinished(() => daemon.codex.release("exit"));
  const lasted = await lasts(pid, () => client.deleteAgent(agent.id));
  expectTwoSeconds(lasted);
}, 60_000);

test("a Claude Code that does not end is killed after two seconds", async () => {
  const folder = await mkdtemp(path.join(tmpdir(), "stubborn-"));
  onTestFinished(() => rm(folder, { recursive: true, force: true }));
  const claude = await stubbornClaude(folder);
  const ctx = await createDaemonTestContext({ providerOverrides: { claude: { command: [claude.program] } } });
  onTestFinished(() => ctx.cleanup(), 60_000);
  const { client, daemon } = ctx;
  const agent = await client.createAgent({ provider: "claude", cwd: daemon.workDir });
  await client.sendMessage(agent.id, "Any findings?");
  expect((await client.waitForFinish(agent.id, 10_000)).status).toBe("idle");
  const lasted = await lasts(await claude.pid(), () => client.deleteAgent(agent.id));
  expectTwoSeconds(lasted);
}, 60_000);
