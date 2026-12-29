import { mkdir, mkdtemp, realpath, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { expect } from "vitest";
import { owner, Tools, type Fields } from "./agent-tools.ts";
import { DaemonClient } from "./daemon-client.ts";
import { TestDaemon, type TestDaemonOptions } from "./daemon-program.ts";

/** One opening of an agent's conversation in a program of its own. */
export interface Launch {
  pid: number;
  reopened: boolean;
  /** What the program was started with, as far as the names begin with TEST_. */
  env: Record<string, string>;
  /** The servers with tools that it was told about. */
  mcpServers: Record<string, Fields>;
  instructions: string;
}

/** A daemon with plugins and agents of the stand-in for `codex`, which notes how each of them is opened. */
export class PluginAgents {
  readonly daemon: TestDaemon;
  readonly client: DaemonClient;
  /** The folder of the agents. Each plugin has a folder with its id in it. */
  readonly directory: string;

  private constructor(daemon: TestDaemon, client: DaemonClient, directory: string) {
    this.daemon = daemon;
    this.client = client;
    this.directory = directory;
  }

  /** `source` is the program of the plugin "tools-test". */
  static async start(source: string, options: TestDaemonOptions = {}): Promise<PluginAgents> {
    const directory = await realpath(await mkdtemp(path.join(tmpdir(), "paseo-agent-tools-")));
    const daemon = await TestDaemon.start(options);
    const client = new DaemonClient({ url: `ws://127.0.0.1:${daemon.port}/ws` });
    const agents = new PluginAgents(daemon, client, directory);
    try {
      await client.connect();
      await client.fetchAgents({ subscribe: {} });
      await client.patchDaemonConfig({ pluginsEnabled: true });
      await agents.install("tools-test", source);
      return agents;
    } catch (error) {
      await agents.close();
      throw error;
    }
  }

  async install(id: string, code: string): Promise<void> {
    const folder = path.join(this.directory, id);
    await mkdir(folder);
    await writeFile(path.join(folder, "paseo-plugin.json"), JSON.stringify({ id, requirements: { paseo: ">=0.14.0-beta.1" } }));
    await this.write(id, code);
    await this.client.installDirectoryPlugin(folder);
  }

  /** Changes a plugin's program. It is used from its next start on. */
  async write(id: string, code: string): Promise<void> {
    await writeFile(path.join(this.directory, id, "index.server.ts"), code);
  }

  create(labels: Record<string, string> = {}, more: Fields = {}) {
    return this.client.createAgent({ provider: "codex", cwd: this.directory, title: "Chosen title", labels, ...more });
  }

  launches(): Launch[] {
    return this.daemon.codex
      .requests("thread/start", "thread/resume")
      .filter(({ params }) => !params.ephemeral)
      .map(({ pid, method, variables, params }) => ({
        pid,
        reopened: method === "thread/resume",
        env: variables,
        mcpServers: serversIn((params.config ?? {}) as Fields),
        instructions: String(params.developerInstructions ?? ""),
      }));
  }

  lastLaunch(): Launch {
    return this.launches().at(-1)!;
  }

  /** The daemon's tools in the way that the agent opened last was told about them. */
  given(): Tools {
    const { url, http_headers: headers } = this.lastLaunch().mcpServers.paseo as { url: string; http_headers: HeadersInit };
    return new Tools(url, { headers });
  }

  /** The tools of an agent, for the owner of the daemon. */
  tools(agentId: string): Promise<Tools> {
    return owner(this.daemon, agentId);
  }

  async names(agentId: string): Promise<string[]> {
    return (await this.tools(agentId)).names();
  }

  async sendAndFinish(agentId: string, text: string): Promise<void> {
    const before = this.daemon.codex.prompts().length;
    await this.client.sendMessage(agentId, text, { activeTurnBehavior: "steer" });
    await expect.poll(() => this.daemon.codex.prompts().length).toBe(before + 1);
    await this.idle(agentId);
  }

  async idle(agentId: string): Promise<void> {
    expect((await this.client.waitForFinish(agentId, 15_000)).status).toBe("idle");
  }

  /** Starts a turn that runs until it is stopped or the function that this returns is called. */
  async holdTurn(agentId: string, text: string): Promise<() => Promise<void>> {
    const release = path.join(this.directory, `release-${Date.now()}`);
    const before = this.daemon.codex.prompts().length;
    const wait = `run: while [ ! -e '${release}' ]; do sleep 0.05; done # ${text}`;
    await this.client.sendMessage(agentId, wait, { activeTurnBehavior: "steer" });
    await expect.poll(() => this.daemon.codex.prompts().length).toBe(before + 1);
    await expect.poll(async () => (await this.client.fetchAgent(agentId))?.agent.status).toBe("running");
    return () => writeFile(release, "");
  }

  async subagents(agentId: string): Promise<string[]> {
    const { subagents } = await this.client.listProviderSubagents(agentId);
    return subagents.map(({ status }) => status);
  }

  async close(): Promise<void> {
    await this.client.close();
    await this.daemon.close();
    await rm(this.directory, { recursive: true, force: true });
  }
}

/** Codex takes them as one table, or each with a name of its own. */
function serversIn(config: Fields): Record<string, Fields> {
  const single = Object.entries(config)
    .filter(([name]) => name.startsWith("mcp_servers."))
    .map(([name, server]) => [name.slice("mcp_servers.".length), server]);
  return { ...(config.mcp_servers as Record<string, Fields>), ...Object.fromEntries(single) };
}
