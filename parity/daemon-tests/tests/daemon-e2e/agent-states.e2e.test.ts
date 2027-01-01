// Written for the port. Paseo has no test of this: a client that keeps a numbered copy of the list of agents hears of
// every state of an agent, also when the next one follows at once.
import { afterEach, beforeEach, expect, test } from "vitest";
import { createDaemonTestContext, type DaemonTestContext } from "../../support/daemon-test-context.ts";

let ctx: DaemonTestContext;

beforeEach(async () => {
  ctx = await createDaemonTestContext();
});
afterEach(() => ctx.cleanup(), 60_000);

test("a client hears of every state in a very short turn", async () => {
  await ctx.client.fetchAgents({ scope: "active", sync: {}, subscribe: {} });
  const cwd = ctx.daemon.workDir;
  const agent = await ctx.client.createAgent({ provider: "codex", cwd, modeId: "full-access" });
  const turn = async () => {
    const heard: string[] = [];
    const stop = ctx.client.on("agent_update", ({ payload }) => {
      // The context's own list has no numbers.
      if (payload.kind !== "upsert" || payload.seq === undefined || payload.agent.id !== agent.id) return;
      heard.push(payload.agent.status);
    });
    await ctx.client.sendMessage(agent.id, "Hello");
    await ctx.client.waitForFinish(agent.id, 30_000);
    await expect.poll(() => heard.at(-1)).toBe("idle");
    stop();
    return heard;
  };
  // More changes in the first one, such as what is needed to go on with the conversation later.
  await turn();
  // This comes a moment after the first one is over.
  await expect
    .poll(async () => (await ctx.client.fetchAgent({ agentId: agent.id }))?.agent.backgroundWork)
    .toEqual({ count: 0 });
  for (let count = 0; count < 10; count++) {
    expect(await turn()).toEqual(["running", "running", "running", "idle"]);
  }
}, 60_000);
