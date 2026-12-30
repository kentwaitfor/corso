// From Paseo 0.22.4, packages/server/src/server/agent/plugin-provider.test.ts: going back in a conversation of an agent
// whose AI provider is a plugin.
// Changed: there the provider is an object in the test. Here it is a plugin, and the test is a client of the daemon.
import { expect, test } from "vitest";
import { CAPABILITIES, harness, PluginProvider, type Handle } from "../support/plugin-provider.ts";

const REVERTS = ["session.revert.conversation", "session.revert.files", "session.revert.both"];

interface Rewinding {
  /** Answers have the same name whatever they answer. */
  reusesNames?: boolean;
  /** Going back makes a new conversation, and the old one keeps everything. */
  forks?: boolean;
  /** The first time that it opens again fails. */
  failsReplay?: boolean;
  failsRevert?: boolean;
}

/** Keeps its messages, as an AI provider does, and can go back in them. */
const provider: Handle = (input, emit, memory) => {
  memory.messages ??= [];
  const { requestId, sessionId } = input;
  const show = (text: string, index: number, clientMessageId?: string) => {
    const user = { type: "user_message", id: `user-${text}`, text, revertToken: text };
    emit({ type: "timeline.item", sessionId, item: { ...user, ...(clientMessageId && { clientMessageId }) } });
    const id = memory.reusesNames ? `answer-${index + 1}` : `answer-${text}`;
    emit({ type: "timeline.item", sessionId, item: { type: "assistant_message", id, text: `Reply ${text}` } });
  };
  const fail = (message: string) => {
    emit({ type: "request.failed", requestId, error: { message } });
    return true;
  };
  if (input.type === "session.open" && input.history === "replay") {
    if (memory.failsReplay) {
      memory.failsReplay = false;
      return fail("replay failed");
    }
    const { persistence } = input;
    const { capabilities } = memory;
    emit({ type: "session.opened", requestId, sessionId, capabilities, restoration: "core", persistence, cwd: input.config.cwd });
    const old = memory.forks && persistence.data.token === "root" && memory.original;
    for (const [index, text] of (old || memory.messages).entries()) show(text, index);
    emit({ type: "session.ready", requestId, sessionId });
    return true;
  }
  if (input.type === "session.prompt") {
    const text = input.prompt.input.content.map((part: { text?: string }) => part.text ?? "").join("");
    const { clientMessageId } = input.prompt;
    memory.messages.push(text);
    const turnId = `turn-${text}`;
    emit({ type: "session.prompt_result", sessionId, clientMessageId, result: { type: "turn", turnId } });
    emit({ type: "session.turn", sessionId, turnId, state: "started" });
    show(text, memory.messages.length - 1, clientMessageId);
    emit({ type: "session.turn", sessionId, turnId, state: "completed" });
    return true;
  }
  if (input.type === "session.revert") {
    if (memory.failsRevert) return fail("native rewind failed");
    if (memory.forks && input.scope !== "files") {
      memory.original = [...memory.messages];
      emit({ type: "session.persistence", sessionId, persistence: { version: 1, data: { token: "fork" } } });
    }
    if (input.scope !== "files") memory.messages.splice(memory.messages.indexOf(String(input.token)));
    emit({ type: "request.completed", requestId });
    return true;
  }
  return false;
};

/** An agent that heard A, B and C, which are also the ids of these messages. */
async function talked(memory: Rewinding = {}, capabilities = [...CAPABILITIES, ...REVERTS]) {
  const source = harness({ capabilities, handle: provider, memory: { capabilities, ...memory } });
  const plugin = await PluginProvider.start("plugin-direct", source);
  const { id } = await plugin.create();
  for (const text of ["A", "B", "C"]) await plugin.say(id, text, `client-${text}`);
  expect(await plugin.messages(id)).toEqual(["A", "Reply A", "B", "Reply B", "C", "Reply C"]);
  const rewind = (text: string, mode: "conversation" | "files" | "both" = "conversation") =>
    plugin.client.rewindAgent(id, `client-${text}`, mode);
  return { plugin, id, rewind };
}

test("going back in the conversation drops the later turns, also after the next message", async () => {
  const { plugin, id, rewind } = await talked();

  await rewind("B");

  expect(await plugin.messages(id)).toEqual(["A", "Reply A"]);
  expect(plugin.inputs("session.revert")).toMatchObject([{ token: "B", scope: "conversation" }]);
  await plugin.say(id, "D", "client-D");
  expect(await plugin.messages(id)).toEqual(["A", "Reply A", "D", "Reply D"]);
});

test("going back in the files keeps the conversation", async () => {
  const { plugin, id, rewind } = await talked();
  const all = ["A", "Reply A", "B", "Reply B", "C", "Reply C"];

  await rewind("B", "files");

  expect(await plugin.messages(id)).toEqual(all);
  expect(plugin.inputs("session.open")).toHaveLength(1);
  await plugin.say(id, "D");
  expect(await plugin.messages(id)).toEqual([...all, "D", "Reply D"]);
});

test("going back in both, and then to the first message", async () => {
  const { plugin, id, rewind } = await talked();

  await rewind("B", "both");
  expect(plugin.inputs("session.revert")).toMatchObject([{ token: "B", scope: "both" }]);
  expect(await plugin.messages(id)).toEqual(["A", "Reply A"]);

  await rewind("A");
  expect(await plugin.messages(id)).toEqual([]);
  await plugin.say(id, "D");
  expect(await plugin.messages(id)).toEqual(["D", "Reply D"]);
});

test("an answer may reuse the name of one that is gone", async () => {
  const { plugin, id, rewind } = await talked({ reusesNames: true });

  await rewind("B");
  await plugin.say(id, "B revised");

  expect(await plugin.messages(id)).toEqual(["A", "Reply A", "B revised", "Reply B revised"]);
});

test("after going back, the provider opens what it saved last", async () => {
  const { plugin, id, rewind } = await talked({ forks: true });

  await rewind("B");

  expect(plugin.inputs("session.open").at(-1)).toMatchObject({
    persistence: { version: 1, data: { token: "fork" } },
    history: "replay",
  });
  expect(await plugin.messages(id)).toEqual(["A", "Reply A"]);
});

test("a rewind that the provider refuses changes nothing", async () => {
  const { plugin, id, rewind } = await talked({ failsRevert: true });

  await expect(rewind("B")).rejects.toThrow("Paseo could not confirm whether the conversation was rewound.");

  expect(await plugin.messages(id)).toEqual(["A", "Reply A", "B", "Reply B", "C", "Reply C"]);
  expect(plugin.inputs("session.open")).toHaveLength(1);
});

test.each(["B", "A"])("if opening again fails after going back to %s, a reload repairs it", async (text) => {
  const { plugin, id, rewind } = await talked({ failsReplay: true });
  const left = text === "B" ? ["A", "Reply A"] : [];

  await expect(rewind(text)).rejects.toThrow("replay failed");
  expect(await plugin.messages(id)).toEqual(left);
  await plugin.client.sendMessage(id, "D").catch(() => undefined);
  expect(await plugin.client.waitForFinish(id, 15_000)).toMatchObject({
    status: "error",
    error: expect.stringContaining("Retry the rewind or reload"),
  });

  await plugin.client.refreshAgent(id);
  await plugin.say(id, "E");
  expect((await plugin.messages(id)).slice(-2)).toEqual(["E", "Reply E"]);
  expect((await plugin.messages(id)).slice(0, left.length)).toEqual(left);
  expect(plugin.inputs("session.prompt").at(-1)).toMatchObject({ prompt: { input: { content: [{ text: "E" }] } } });
});

test("if opening again fails, the same rewind can be tried again, and the provider goes back only once", async () => {
  const { plugin, id, rewind } = await talked({ failsReplay: true });
  await expect(rewind("B")).rejects.toThrow("replay failed");

  await rewind("B").catch(() => undefined);

  expect(plugin.inputs("session.revert")).toHaveLength(1);
  expect(await plugin.messages(id)).toEqual(["A", "Reply A"]);
});

test("a reload after opening again failed goes on with the new conversation", async () => {
  const { plugin, id, rewind } = await talked({ failsReplay: true, forks: true });
  await expect(rewind("B")).rejects.toThrow("replay failed");

  await plugin.client.refreshAgent(id);

  expect(await plugin.messages(id)).toEqual(["A", "Reply A"]);
});

test("a provider that keeps nothing can go back in files only", async () => {
  const kept = CAPABILITIES.filter((name) => name !== "session.persistence");
  const { plugin, id, rewind } = await talked({}, [...kept, ...REVERTS]);
  expect((await plugin.agent(id)).capabilities).toMatchObject({
    supportsRewindConversation: false,
    supportsRewindFiles: true,
  });

  await expect(rewind("B")).rejects.toThrow();
  expect(plugin.inputs("session.revert")).toEqual([]);
  await rewind("B", "files");
  expect(plugin.inputs("session.revert")).toMatchObject([{ scope: "files" }]);
});

test("a message that the provider gave no token for is not sent to it", async () => {
  const { plugin, rewind } = await talked();
  await expect(rewind("unknown")).rejects.toThrow();
  expect(plugin.inputs("session.revert")).toEqual([]);
});
