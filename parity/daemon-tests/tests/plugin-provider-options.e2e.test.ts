// From Paseo 0.22.4, packages/server/src/server/agent/plugin-provider.test.ts: the options of an agent whose AI provider
// is a plugin.
// Changed: there the provider is an object in the test. Here it is a plugin, and the test is a client of the daemon.
import { expect, test } from "vitest";
import { CAPABILITIES, emit, harness, PluginProvider, type Handle } from "../support/plugin-provider.ts";

type Shape = "controls" | "settings";

/** Its voice stays "direct" whatever it is asked, and it takes `loud` as given. */
const stubborn: Handle = (input, emit, memory) => {
  const { requestId, sessionId } = input;
  const choices = [
    { label: "Direct", value: "direct" },
    { label: "Other", value: "other" },
  ];
  const { voice, loud, budget } = memory;
  const report = () => {
    const { loud, budget } = memory;
    const shown =
      memory.shape === "controls"
        ? {
            controls: [
              { type: "select", key: "voice", label: "Voice", icon: "Mic", defaultValue: "direct", choices },
              { type: "toggle", key: "loud", label: "Loud", icon: "Volume2", defaultValue: false },
            ],
            providerOptions: { voice, loud, ...(budget !== null && { token_budget: budget }) },
          }
        : {
            settings: [
              { type: "select", id: "voice", label: "Voice", value: voice, options: choices },
              { type: "toggle", id: "loud", label: "Loud", value: loud },
            ],
          };
    const models = [{ id: "plugin-model", label: "Plugin model" }];
    const modes = [{ id: "build", label: "Build" }];
    const config = { model: "plugin-model", mode: "build", models, modes, thinkingOptions: [], ...shown };
    emit({ type: "session.config", sessionId, config });
  };
  if (input.type === "session.open") {
    const persistence = { version: 1, data: { token: "root" } };
    emit({ type: "session.opened", requestId, sessionId, capabilities: memory.capabilities, restoration: "core", persistence, cwd: input.config.cwd });
    report();
    emit({ type: "session.ready", requestId, sessionId });
    return true;
  }
  if (input.type === "session.prompt") {
    const text = input.prompt.input.content[0].text;
    if (text.startsWith("set:")) {
      Object.assign(memory, JSON.parse(text.slice(4)));
      report();
    }
    return false;
  }
  if (input.type === "session.configure") {
    const { loud: louder, token_budget: tokens } =
      (memory.shape === "settings" ? input.changes.settings : input.changes.providerOptions) ?? {};
    if (tokens !== undefined && typeof tokens !== "number") {
      emit({ type: "request.failed", requestId, error: { message: "bad budget" } });
      return true;
    }
    if (typeof louder === "boolean") memory.loud = louder;
    if (typeof tokens === "number") memory.budget = tokens;
    // Going loud takes the budget back to its default, by leaving it out.
    if (louder === true && tokens === undefined) memory.budget = null;
    report();
    emit(memory.refuses ? { type: "request.failed", requestId, error: { message: "no" } } : { type: "request.completed", requestId });
    return true;
  }
  return false;
};

const start = (shape: Shape, more: object = {}) =>
  PluginProvider.start(
    "plugin-direct",
    harness({ handle: stubborn, memory: { capabilities: CAPABILITIES, shape, voice: "direct", loud: false, budget: null, ...more } }),
  );
const set = (values: object) => `set:${JSON.stringify(values)}`;

async function options(plugin: PluginProvider, id: string) {
  return (await plugin.agent(id)).options ?? {};
}

const changes = (plugin: PluginProvider) => plugin.inputs("session.configure").map(({ changes }) => changes);

test.each<Shape>(["controls", "settings"])("the options of a plugin that reports %s", async (shape) => {
  const plugin = await start(shape);
  const { id } = await plugin.create({ providerOptions: { voice: "other" } });
  const both = (values: object) =>
    shape === "settings" ? { providerOptions: values, settings: values } : { providerOptions: values };

  // It opened with other ones than it was given.
  expect(await options(plugin, id)).toEqual({ voice: "direct", loud: false });
  const { controls } = await plugin.agent(id);
  expect(controls?.map((control) => ("key" in control ? control.key : null))).toEqual(["voice", "loud"]);

  await plugin.client.setAgentOptions(id, { loud: true });
  expect(await options(plugin, id)).toEqual({ voice: "direct", loud: true });
  await plugin.client.setAgentOptions(id, { voice: "other" });
  expect(await options(plugin, id)).toEqual({ voice: "direct", loud: true });
  // It decides itself about one that it does not report.
  await plugin.client.setAgentOptions(id, { launch_key: "changed" });
  expect(await options(plugin, id)).toMatchObject({ voice: "direct", loud: true });
  expect(changes(plugin)).toEqual([both({ loud: true }), both({ voice: "other" }), both({ launch_key: "changed" })]);

  // It changes one on its own.
  await plugin.say(id, set({ loud: false }));
  expect(await options(plugin, id)).toMatchObject({ voice: "direct", loud: false });
});

test("a control keeps its icon, default and choices as the plugin declared them", async () => {
  const plugin = await start("controls");
  const { id } = await plugin.create();
  const choices = [
    { label: "Direct", value: "direct" },
    { label: "Other", value: "other" },
  ];
  expect((await plugin.agent(id)).controls?.[0]).toMatchObject({ icon: "Mic", defaultValue: "direct", choices });
});

test("an option that the plugin no longer reports is gone", async () => {
  const plugin = await start("controls");
  const { id } = await plugin.create();

  await plugin.say(id, set({ budget: 500 }));
  expect(await options(plugin, id)).toMatchObject({ token_budget: 500 });
  await plugin.say(id, set({ budget: null }));
  expect(await options(plugin, id)).not.toHaveProperty("token_budget");

  await plugin.say(id, set({ budget: 700 }));
  await plugin.client.setAgentOptions(id, { loud: true });
  expect(await options(plugin, id)).toEqual({ voice: "direct", loud: true });
});

test("a change that the plugin refuses is an error, and what it changed before that counts", async () => {
  const plugin = await start("controls", { refuses: true });
  const { id } = await plugin.create();

  await expect(plugin.client.setAgentOptions(id, { loud: true })).rejects.toThrow("no");

  await expect.poll(() => options(plugin, id)).toEqual({ voice: "direct", loud: true });
});

test("a plugin refuses a change as a whole", async () => {
  const plugin = await start("controls");
  const { id } = await plugin.create();

  await expect(plugin.client.setAgentOptions(id, { loud: true, token_budget: "lots" })).rejects.toThrow("bad budget");
  expect(await options(plugin, id)).toEqual({ voice: "direct", loud: false });
  await plugin.client.setAgentOptions(id, { token_budget: 3000 });
  expect(await options(plugin, id)).toEqual({ voice: "direct", loud: false, token_budget: 3000 });
});

test("taking an option away reaches the plugin as null", async () => {
  const plugin = await start("controls", { loud: true });
  const { id } = await plugin.create();

  await plugin.client.setAgentOptions(id, { loud: null });

  expect(changes(plugin)).toEqual([{ providerOptions: { loud: null } }]);
  expect(await options(plugin, id)).toEqual({ voice: "direct", loud: true });
});

const events = [{ type: "session.commands", commands: [] }];
test("an unknown option of a plugin that reports none is kept as it was given", async () => {
  const plugin = await PluginProvider.start("plugin-direct", harness());
  const { id } = await plugin.create({ providerOptions: { token_budget: 1000 } });
  await plugin.client.setAgentOptions(id, { token_budget: 2000 });
  await plugin.say(id, emit(...events));

  expect(await options(plugin, id)).toEqual({ token_budget: 2000 });
  await plugin.client.refreshAgent(id);
  const last = plugin.inputs("session.open").at(-1);
  expect(last).toMatchObject({ config: { providerOptions: { token_budget: 2000 } } });
});
