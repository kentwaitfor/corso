import { existsSync, readFileSync } from "node:fs";
import { mkdir, mkdtemp, realpath, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { expect, onTestFinished } from "vitest";
import { DaemonClient } from "./daemon-client.ts";
import { TestDaemon, type TestDaemonOptions } from "./daemon-program.ts";

type Fields = Record<string, unknown>;
export type CreateOptions = Partial<Parameters<DaemonClient["createAgent"]>[0]>;

export const PLUGIN_ID = "provider-plugin";

/** A daemon with a plugin that is an AI provider. */
export class PluginProvider {
  readonly root: string;
  /** The folder of the agents. */
  readonly workspace: string;
  readonly daemon: TestDaemon;
  readonly client: DaemonClient;
  readonly id: string;

  private constructor(root: string, daemon: TestDaemon, client: DaemonClient, id: string) {
    this.root = root;
    this.workspace = path.join(root, "workspace");
    this.daemon = daemon;
    this.client = client;
    this.id = id;
  }

  /** `source` gives the plugin's program. Its files can be in the folder that it gets. */
  static async start(
    id: string,
    source: (root: string) => string | Promise<string>,
    options: TestDaemonOptions = {},
  ): Promise<PluginProvider> {
    const root = await realpath(await mkdtemp(path.join(tmpdir(), "plugin-provider-")));
    onTestFinished(() => rm(root, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 }));
    const folder = path.join(root, "plugin");
    await mkdir(folder);
    await mkdir(path.join(root, "workspace"));
    await writeFile(
      path.join(folder, "paseo-plugin.json"),
      JSON.stringify({ id: PLUGIN_ID, requirements: { paseo: ">=0.22.0" } }),
    );
    await writeFile(path.join(folder, "index.server.ts"), await source(root));
    const plugins = { [PLUGIN_ID]: { source: "directory", path: folder, enabled: true } };
    const daemon = await TestDaemon.start({ ...options, config: { pluginsEnabled: true, plugins } });
    onTestFinished(() => daemon.close());
    const client = new DaemonClient({ url: `ws://127.0.0.1:${daemon.port}/ws` });
    onTestFinished(() => client.close());
    await client.connect();
    await client.fetchAgents({ subscribe: {} });
    // The daemon listens before its plugins have started.
    await expect.poll(async () => (await client.listPlugins())[0]?.status, { timeout: 30_000 }).toBe("running");
    return new PluginProvider(root, daemon, client, id);
  }

  create(options: CreateOptions = {}) {
    return this.client.createAgent({ provider: this.id, cwd: this.workspace, title: "Provider agent", ...options });
  }

  /** Sends a message, and returns how the agent is afterwards. */
  async say(agentId: string, text: string, messageId?: string): Promise<string> {
    await this.client.sendMessage(agentId, text, messageId ? { messageId } : undefined);
    return (await this.client.waitForFinish(agentId, 30_000)).status;
  }

  async items(agentId: string) {
    const { entries } = await this.client.fetchAgentTimeline(agentId, {
      direction: "tail",
      limit: 0,
      projection: "canonical",
    });
    return entries.map(({ item }) => item);
  }

  /** What was said, without anything else. */
  async messages(agentId: string): Promise<string[]> {
    const items = await this.items(agentId);
    return items.flatMap((item) =>
      item.type === "user_message" || item.type === "assistant_message" ? [item.text] : [],
    );
  }

  async agent(agentId: string) {
    return (await this.client.fetchAgent(agentId))!.agent;
  }

  /** What the daemon told the provider so far, if its program is a `harness`. */
  inputs(type?: string): Fields[] {
    const file = path.join(this.root, INPUTS);
    const lines = existsSync(file) ? readFileSync(file, "utf8").split("\n").filter(Boolean) : [];
    const all = lines.map((line) => JSON.parse(line) as Fields);
    return type ? all.filter((input) => input.type === type) : all;
  }
}

const INPUTS = "inputs.jsonl";

/**
 * Runs in the plugin, for each input from the daemon, and returns whether it dealt with it. It can use only what it is
 * given. `memory` stays as long as the plugin runs.
 */
// biome-ignore lint/suspicious/noExplicitAny: Its program is text for the plugin, where nobody checks types.
export type Handle = (input: any, emit: (event: Fields) => void, memory: any) => boolean;

export const CAPABILITIES = [
  "prompt.message",
  "session.configure",
  "session.persistence",
  "session.subsession",
  "permission",
];

export interface HarnessOptions {
  id?: string;
  capabilities?: string[];
  /** What it says between opening a conversation and being ready. Without a sessionId, it is about the conversation. */
  opening?: Fields[];
  handle?: Handle;
  /** What `memory` holds at first. */
  memory?: Fields;
  /** More fields for the provider, as in a program. `note` writes something to the inputs. */
  registration?: string;
  /** More lines for the plugin's start. `server` is what Paseo gives it. */
  hooks?: string;
}

/**
 * The provider of Paseo's plugin-provider.test.ts as a plugin. It answers "Hello", and a message that begins with emit:
 * makes it say the events that follow as JSON. In these too, the sessionId can be left out.
 */
export const harness =
  ({ id = "plugin-direct", capabilities = CAPABILITIES, opening = [], handle, memory = {}, registration, hooks }: HarnessOptions = {}) =>
  (root: string): string => `
import { appendFileSync } from "node:fs";
const note = (input) => appendFileSync(${JSON.stringify(path.join(root, INPUTS))}, JSON.stringify(input) + "\\n");
const CAPABILITIES = ${JSON.stringify(capabilities)};
const OPENING = ${JSON.stringify(opening)};
const handle = ${handle?.toString() ?? "() => false"};
const memory = ${JSON.stringify(memory)};
const config = {
  model: "plugin-model", mode: "build",
  models: [{ id: "plugin-model", label: "Plugin model" }],
  modes: [{ id: "build", label: "Build" }],
  thinkingOptions: [],
};
let turn = 0;
function answer(input, emit) {
  const { requestId, sessionId } = input;
  if (input.type === "catalog") {
    emit({ type: "catalog", requestId, catalog: {
      models: config.models, modes: config.modes, thinkingOptions: [{ id: "deep", label: "Deep" }],
      defaultModel: "plugin-model", defaultMode: "build", defaultThinkingOption: "deep",
    } });
    return;
  }
  if (input.type === "session.open") {
    emit({ type: "session.opened", requestId, sessionId, capabilities: CAPABILITIES, restoration: "core",
      ...(CAPABILITIES.includes("session.persistence") && { persistence: input.persistence ?? { version: 1, data: { token: "root" } } }),
      cwd: input.config.cwd });
    emit({ type: "session.config", sessionId, config });
    for (const event of OPENING) emit({ sessionId, ...event });
    emit({ type: "session.ready", requestId, sessionId });
    return;
  }
  if (input.type === "session.prompt") {
    const turnId = "turn-" + ++turn;
    const { clientMessageId } = input.prompt;
    const text = (input.prompt.input.content ?? []).map((part) => part.text ?? "").join("");
    emit({ type: "session.prompt_result", sessionId, clientMessageId, result: { type: "turn", turnId } });
    emit({ type: "session.turn", sessionId, turnId, state: "started" });
    if (text.startsWith("emit:")) {
      for (const event of JSON.parse(text.slice(5))) emit({ sessionId, ...event });
    } else {
      for (const part of ["Hel", "Hello"]) {
        emit({ type: "timeline.item", sessionId, item: { type: "assistant_message", id: "answer-" + turn, text: part } });
      }
    }
    emit({ type: "session.turn", sessionId, turnId, state: "completed" });
    return;
  }
  if (input.type === "session.permission") {
    emit({ type: "session.permission_resolved", sessionId, permissionId: input.permissionId });
    return;
  }
  if (input.type === "session.configure") {
    emit({ type: "session.config", sessionId, config: { ...config, model: input.changes.model ?? config.model } });
  }
  if (input.type === "session.close") emit({ type: "session.closed", sessionId });
  if (requestId) emit({ type: "request.completed", requestId });
}
async function connect(request) {
  note({ type: "connect", launch: request.launch });
  let listener = null;
  const emit = (event) => listener?.(event);
  return {
    version: 1,
    capabilities: CAPABILITIES,
    async send(input) {
      note(input);
      if (!handle(input, emit, memory)) answer(input, emit);
    },
    onEvent(next) {
      listener = next;
      return () => { if (listener === next) listener = null; };
    },
    async close() { note({ type: "close" }); },
  };
}
export default function contribute(server) {
  server.registerProvider({ id: ${JSON.stringify(id)}, label: "Plugin direct", connect, ${registration ?? ""} });
  ${hooks ?? ""}
  return () => {};
}
`;

export const emit = (...events: Fields[]): string => `emit:${JSON.stringify(events)}`;
