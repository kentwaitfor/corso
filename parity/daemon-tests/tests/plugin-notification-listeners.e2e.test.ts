// The port's own tests of who hears what plugins tell the user. Paseo has no tests of these.
import { expect, test } from "vitest";
import { PluginAgents } from "../support/plugin-agents.ts";
import { PushRecorder } from "../support/push-recorder.ts";

const PLUGIN = `
import { defineRpc } from "@getpaseo/plugin";
import { z } from "zod";
const rpc = (name) => defineRpc({ name, input: z.unknown(), output: z.unknown() });
export default function contribute(server) {
  const heard = [];
  server.handle(rpc("send"), (input) => server.notifications.send(input));
  server.handle(rpc("listen"), async (_, { paseo }) => {
    const feed = paseo.observeEvents(["plugin.notification", "status.daemon_config_changed"], { notifications: true });
    feed.subscribe({ snapshot: () => undefined, update: ({ type }) => heard.push(type) });
    await feed.ready;
    return null;
  });
  server.handle(rpc("heard"), () => heard);
  return () => {};
}
`;

const SENT = { status: "sent", notificationId: expect.any(String) };
const DEDUPLICATED = { status: "deduplicated" };

test("plugins do not hear notifications, and a phone without previews gets none of a plugin's texts", async () => {
  const pushes = await PushRecorder.start();
  const h = await PluginAgents.start(PLUGIN, { env: pushes.env });
  const call = (method: string, input: unknown = null) => h.client.invokePluginRpc("tools-test", method, input);
  try {
    await call("listen");
    h.client.registerPushToken("ExponentPushToken[hidden]", { hidePreviews: true } as never);
    const notification = {
      title: "Secret title",
      body: "Secret body",
      key: "one",
      open: { type: "screen", screenId: "report", params: { log: "secret" } },
      data: { more: "secret" },
    };
    const sent = (await call("send", notification)) as { notificationId: string };
    expect(sent).toEqual(SENT);
    await expect.poll(async () => (await pushes.sent()).length).toBe(1);
    expect((await pushes.sent())[0]).toEqual({
      tokens: ["ExponentPushToken[hidden]"],
      payload: {
        title: "Plugin notification",
        body: "Open Paseo to view.",
        data: {
          kind: "plugin",
          serverId: expect.any(String),
          pluginId: "tools-test",
          notificationId: sent.notificationId,
          open: { type: "screen", screenId: "report" },
        },
      },
    });
    // This comes later, so the plugin would have heard of the notification by now.
    await h.client.patchDaemonConfig({ autoArchiveAfterMerge: true });
    await expect.poll(() => call("heard")).toContain("status");
    expect(await call("heard")).not.toContain("plugin.notification");
  } finally {
    await h.close();
    pushes.remove();
  }
}, 60_000);

test("a plugin that starts again may send the same notification again", async () => {
  const h = await PluginAgents.start(PLUGIN);
  const send = () => h.client.invokePluginRpc("tools-test", "send", { title: "Done", body: "", key: "one" });
  try {
    expect(await send()).toEqual(SENT);
    expect(await send()).toEqual(DEDUPLICATED);
    await h.client.reloadPlugin("tools-test");
    expect(await send()).toEqual(SENT);
  } finally {
    await h.close();
  }
}, 60_000);
