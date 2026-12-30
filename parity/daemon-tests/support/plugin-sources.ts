// From Paseo 0.22.4, packages/server/src/server/plugins/agent-tools.e2e.test.ts: plugins that change how agents open.

/** Gives agents with the label x=y a tool, and tells their program how they were opened. */
export const ECHO = `
import { z } from "zod";
import { defineAgentTool } from "@getpaseo/plugin/server";
let calls = 0;
const tool = defineAgentTool({
  name: "plugin_echo", description: "Echo for the chosen agent",
  input: z.object({ text: z.string().min(1).refine(value => value !== "forbidden", "Forbidden by plugin").describe("Message") }),
  async execute(input, { agent, paseo, signal }) {
    calls++;
    if (input.text === "throw") throw new Error("handler failed");
    return { text: JSON.stringify({ agent, input, calls, sdk: typeof paseo.agents.ref, aborted: signal.aborted }) };
  },
});
export default function contribute(server) {
  server.addHook("agent.open.before", async ({ request }) => {
    if (request.labels.x !== "y") return;
    return { ...request, env: { ...request.env, TEST_OPEN_INFO: JSON.stringify({ title: request.title, labels: request.labels, reason: request.reason }) }, tools: [...request.tools, tool] };
  });
  return () => {};
}
`;

/** Gives each agent a tool that tells how often the plugin saw an agent open. */
export const OPENS = `
import { z } from "zod";
import { defineAgentTool } from "@getpaseo/plugin/server";
let opens = 0;
const tool = defineAgentTool({
  name: "other_opens", description: "How often this plugin saw the session open",
  input: z.object({}),
  async execute() { return { text: String(opens) }; },
});
export default function contribute(server) {
  server.addHook("agent.open.before", async ({ request }) => {
    opens++;
    return { ...request, tools: [...request.tools, tool] };
  });
  return () => {};
}
`;

/** Gives each agent the tool breakable_ping, and fails while the file is there. */
export const breakable = (arm: string) => `
import { existsSync } from "node:fs";
import { z } from "zod";
import { defineAgentTool } from "@getpaseo/plugin/server";
const tool = defineAgentTool({
  name: "breakable_ping", description: "Ping",
  input: z.object({}),
  async execute() { return { text: "pong" }; },
});
export default function contribute(server) {
  server.addHook("agent.open.before", async ({ request }) => {
    if (existsSync(${JSON.stringify(arm)})) throw new Error("broken edit");
    return { ...request, tools: [...request.tools, tool] };
  });
  return () => {};
}
`;

export const COMPANY_SERVER = { type: "http", url: "https://tools.example.com/mcp" } as const;

/** Tells the program of each agent about one more server with tools. */
export const COMPANY = `
export default function contribute(server) {
  server.addHook("agent.open.before", async ({ request }) => {
    if (request.provider !== "codex") return;
    return { ...request, mcpServers: { ...request.mcpServers, company: ${JSON.stringify(COMPANY_SERVER)} },
      env: { ...request.env, TEST_OPEN_REASON: request.reason } };
  });
  return () => {};
}
`;

/** The program of a plugin with this at the place of its hook. */
export const opening = (result: string) => `
export default function contribute(server) {
  server.addHook("agent.open.before", async ({ request }) => (${result}));
  return () => {};
}
`;

/** Replaces a part that has to be there. */
export function edited(source: string, part: string, by: string): string {
  if (!source.includes(part)) throw new Error(`The plugin has no ${part}`);
  return source.replace(part, () => by);
}
