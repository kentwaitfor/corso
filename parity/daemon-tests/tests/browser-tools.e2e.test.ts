// From Paseo 0.22.4, packages/server/src/server/browser-tools/tools.test.ts and broker.test.ts, websocket-server.browser-tools.test.ts,
// and the browser tools of agent/mcp-server.test.ts. Changed: the daemon is a program, so a client of the test is the app
// with the web pages, and an agent's tools are called as the agent calls them. There is no real browser here.
import { randomUUID } from "node:crypto";
import { readFile } from "node:fs/promises";
import { afterEach, describe, expect, test } from "vitest";
import { type Fields, owner, type ToolResult, type Tools } from "../support/agent-tools.ts";
import { DaemonClient } from "../support/daemon-client.ts";
import type { TestDaemonOptions } from "../support/daemon-program.ts";
import { createDaemonTestContext, type DaemonTestContext } from "../support/daemon-test-context.ts";

/** What the Rust daemon tells agents. The original has to say the same. */
const DESCRIPTIONS = new URL("../../../crates/corso-agents/src/agent_tools/tools.json", import.meta.url);
const TAB = "11111111-1111-4111-8111-111111111111";
const OTHER_TAB = "1234567890123-abc";
const COMMANDS = [
  "list_tabs", "new_tab", "snapshot", "click", "fill", "wait", "type", "keypress", "navigate", "back", "forward", "reload",
  "screenshot", "upload", "hover", "select", "drag", "logs", "evaluate", "scroll", "resize", "close_tab",
] as const;
const TOOLS = ["list_hosts", ...COMMANDS].map((command) => `browser_${command}`);
const NOT_REAL = "browserId: browserId must be a real id returned by browser_new_tab or browser_list_tabs";
const NO_CONDITION = "browser_wait requires exactly one of text or url";
const NO_REF = "Invalid string: must match pattern /^@e\\d+$/";
const NOT_THE_WEB = "url: URL must use http/https only";
const EMPTY = "Too small: expected string to have >=1 characters";
const NOBODY = {
  code: "browser_no_host",
  message: "No browser automation host is connected.",
  retryable: true,
};
const LEFT = { ...NOBODY, message: "The browser automation host disconnected before responding." };
const PAGE = { url: "https://example.com/", title: "Example", workspaceId: "w" };

interface Asked {
  type: string;
  requestId: string;
  subscriptionId?: string;
  agentId?: string;
  cwd?: string;
  workspaceId?: string;
  command: { command: string; args: Fields };
}
type Answer = { ok: true; result: Fields; dialogs?: Fields[] } | { ok: false; error: Fields; dialogs?: Fields[] };

const text = (result: ToolResult) => result.content[0]!.text;
const facts = (result: ToolResult) => result.structuredContent as Fields & { error: Fields; result: Fields };
const ok = (result: Fields, dialogs?: Fields[]): Answer => ({ ok: true, result, ...(dialogs && { dialogs }) });

/** An app that offers web pages. The test says what happens in them. */
class App {
  readonly client: DaemonClient;
  readonly #waiting: Asked[] = [];
  readonly asked: Asked[] = [];

  constructor(url: string, capabilities?: Fields) {
    this.client = new DaemonClient({
      url,
      clientId: randomUUID(),
      reconnect: { enabled: false },
      ...(capabilities && { capabilities }),
    } as ConstructorParameters<typeof DaemonClient>[0]);
    this.client.on("browser.automation.execute.request", (request) => {
      this.asked.push(request as unknown as Asked);
      this.#waiting.push(request as unknown as Asked);
    });
  }

  async offer(more: Fields = {}) {
    const offer = { hostKind: "desktop app", supportedCommands: [...COMMANDS], ...more };
    const registration = this.client.registerBrowserHost(offer as Parameters<DaemonClient["registerBrowserHost"]>[0]);
    const { subscriptionId } = await registration.ready;
    return { id: subscriptionId, release: () => registration.release() };
  }

  async next(): Promise<Asked> {
    await expect.poll(() => this.#waiting.length, { timeout: 10_000 }).toBeGreaterThan(0);
    return this.#waiting.shift()!;
  }

  say(to: Asked, answer: Answer): void {
    const response = { type: "browser.automation.execute.response", payload: { requestId: to.requestId, ...answer } };
    this.client.sendBrowserAutomationExecuteResponse(response as never);
  }

  async answer(answer: Answer): Promise<Asked> {
    const request = await this.next();
    this.say(request, answer);
    return request;
  }
}

describe("tools for web pages", { timeout: 60_000 }, () => {
  let ctx: DaemonTestContext;
  let apps: App[] = [];

  afterEach(async () => {
    await Promise.all(apps.map(({ client }) => client.close()));
    apps = [];
    await ctx.cleanup();
  });

  async function start(options?: TestDaemonOptions): Promise<void> {
    ctx = await createDaemonTestContext(options);
  }

  async function agent() {
    const cwd = ctx.daemon.workDir;
    const agent = await ctx.client.createAgent({ provider: "codex", cwd, modeId: "full-access" });
    return { ...agent, tools: await owner(ctx.daemon, agent.id) };
  }

  /** An agent on a daemon whose user turned the tools on. */
  async function ready() {
    await start();
    await ctx.client.patchDaemonConfig({ browserTools: { enabled: true } });
    const it = await agent();
    return { ...it, context: { agentId: it.id, cwd: it.cwd, workspaceId: it.workspaceId } };
  }

  async function app(capabilities?: Fields): Promise<App> {
    const app = new App(ctx.daemon.url, capabilities);
    apps.push(app);
    await app.client.connect();
    return app;
  }

  /** Has the agent use a tool while the app does this. */
  async function during(tools: Tools, tool: string, args: Fields, app: App, answer: Answer) {
    const [result, request] = await Promise.all([tools.call(`browser_${tool}`, args), app.answer(answer)]);
    return { result, request };
  }

  const opened = (browserId: string) => ok({ command: "new_tab", browserId, workspaceId: "w", url: PAGE.url });
  const clicked = (browserId: string) => ok({ command: "click", browserId, ref: "@e1" });

  async function hosts(tools: Tools): Promise<{ browserHostId: string; label: string; canOpenTabs: boolean }[]> {
    return facts(await tools.call("browser_list_hosts")).browserHosts as never;
  }

  test("agents have the tools only if the user turned them on, and the user never has them", async () => {
    await start();
    const { tools } = await agent();
    const has = async (tools: Tools) => (await tools.names()).filter((name) => name.startsWith("browser_"));
    expect(await has(tools)).toEqual([]);
    expect((await ctx.client.getDaemonConfig()).config).toMatchObject({
      browserTools: { enabled: false },
      tools: { groups: { browser: false } },
    });

    await ctx.client.patchDaemonConfig({ browserTools: { enabled: true } });
    expect(await has(tools)).toEqual(TOOLS);
    expect((await tools.names()).slice(0, TOOLS.length + 1)).toEqual([...TOOLS, "list_hosts"]);
    expect(await has(await owner(ctx.daemon))).toEqual([]);
    expect((await ctx.client.getDaemonConfig()).config).toMatchObject({
      browserTools: { enabled: true },
      tools: { groups: { browser: true } },
    });

    await ctx.client.patchDaemonConfig({ tools: { groups: { browser: false } } } as never);
    expect(await has(tools)).toEqual([]);
    expect((await ctx.client.getDaemonConfig()).config).toMatchObject({ browserTools: { enabled: false } });
  });

  test("a provider can go without some of them", async () => {
    await start({ providerOverrides: { codex: { paseoTools: { disabledTools: ["browser_evaluate"] } } } });
    await ctx.client.patchDaemonConfig({ browserTools: { enabled: true } });
    const names = await (await agent()).tools.names();
    expect(names).toContain("browser_click");
    expect(names).not.toContain("browser_evaluate");
  });

  test("agents read Paseo's descriptions of the tools", async () => {
    const { tools } = await ready();
    const ours = JSON.parse(await readFile(DESCRIPTIONS, "utf8")) as { name: string }[];
    const browser = (list: { name: string }[]) => list.filter(({ name }) => name.startsWith("browser_"));
    expect(browser(await tools.list())).toEqual(browser(ours));
  });

  const CASES: [tool: string, args: Fields, ...mistakes: string[]][] = [
    ["new_tab", { url: "ftp://a.b" }, NOT_THE_WEB],
    ["new_tab", { url: "" }, NOT_THE_WEB],
    ["new_tab", { url: "javascript:alert(1)" }, NOT_THE_WEB],
    ["new_tab", { url: "a b" }, NOT_THE_WEB],
    ["new_tab", { url: "HTTP://x y" }, NOT_THE_WEB],
    ["new_tab", { url: 1 }, "url: Invalid input: expected string, received number"],
    ["new_tab", { url: null }, "url: Invalid input: expected string, received null"],
    ["new_tab", { browserHostId: "" }, `browserHostId: ${EMPTY}`],
    ["new_tab", { browserHostId: "x".repeat(129) }, "browserHostId: Too big: expected string to have <=128 characters"],
    ["new_tab", { url: "ftp://a", browserHostId: "" }, NOT_THE_WEB, `browserHostId: ${EMPTY}`],
    ["snapshot", {}, NOT_REAL],
    ["snapshot", { browserId: "tab-1" }, NOT_REAL],
    ["snapshot", { browserId: "" }, NOT_REAL, NOT_REAL],
    ["snapshot", { browserId: 4 }, NOT_REAL],
    ["click", {}, "ref: Invalid input: expected string, received undefined", NOT_REAL],
    ["click", { ref: "e1", browserId: TAB }, `ref: ${NO_REF}`],
    ["click", { ref: "", browserId: TAB, modifiers: "Alt" }, `ref: ${NO_REF}`, "modifiers: Invalid input: expected array, received string"],
    [
      "click",
      { ref: "@e1", browserId: "x", button: "up", doubleClick: "a", modifiers: ["Alt", "Hyper"] },
      NOT_REAL,
      'button: Invalid option: expected one of "left"|"right"|"middle"',
      "doubleClick: Invalid input: expected boolean, received string",
      'modifiers.1: Invalid option: expected one of "Alt"|"Control"|"Meta"|"Shift"',
    ],
    ["fill", { ref: "@e1", browserId: TAB }, "value: Invalid input: expected string, received undefined"],
    ["wait", { browserId: TAB }, NO_CONDITION],
    ["wait", {}, NOT_REAL],
    ["wait", { browserId: "x" }, NOT_REAL, NO_CONDITION],
    ["wait", { browserId: TAB, text: "a", url: "b" }, NO_CONDITION],
    ["wait", { browserId: TAB, text: "", url: "b" }, `text: ${EMPTY}`],
    ["wait", { browserId: TAB, text: "" }, `text: ${EMPTY}`, NO_CONDITION],
    ["wait", { browserId: TAB, text: 1 }, "text: Invalid input: expected string, received number"],
    ["wait", { browserId: TAB, timeoutMs: 40_000 }, "timeoutMs: Too big: expected number to be <=30000", NO_CONDITION],
    ["wait", { browserId: TAB, timeoutMs: 1.5 }, "timeoutMs: Invalid input: expected int, received number"],
    ["wait", { browserId: TAB, text: "a", timeoutMs: 0 }, "timeoutMs: Too small: expected number to be >0"],
    ["type", { browserId: TAB, text: "a", ref: "x" }, `ref: ${NO_REF}`],
    ["keypress", { browserId: TAB, key: "" }, `key: ${EMPTY}`],
    ["navigate", { browserId: TAB }, "url: Invalid input: expected string, received undefined"],
    ["navigate", { browserId: "x", url: "file:///etc" }, NOT_THE_WEB, NOT_REAL],
    ["screenshot", { browserId: TAB, fullPage: 1 }, "fullPage: Invalid input: expected boolean, received number"],
    ["upload", { browserId: TAB, ref: "@e1", filePaths: [] }, "filePaths: Too small: expected array to have >=1 items"],
    ["upload", { browserId: TAB, ref: "@e1", filePaths: ["", 1] }, `filePaths.0: ${EMPTY}`, "filePaths.1: Invalid input: expected string, received number"],
    ["drag", { browserId: TAB, sourceRef: "a", targetRef: "b" }, `sourceRef: ${NO_REF}`, `targetRef: ${NO_REF}`],
    ["logs", { browserId: TAB, maxEntries: 201 }, "maxEntries: Too big: expected number to be <=200"],
    ["evaluate", { browserId: TAB, function: "" }, `function: ${EMPTY}`],
    ["scroll", { browserId: TAB, deltaX: "1", deltaY: 2 }, "deltaX: Invalid input: expected number, received string"],
    ["resize", { browserId: TAB, width: 0, height: 1.5 }, "width: Too small: expected number to be >0", "height: Invalid input: expected int, received number"],
  ];

  test("wrong arguments are named and do not reach the app", async () => {
    const { tools } = await ready();
    const here = await app();
    await here.offer();
    for (const [command, args, ...mistakes] of CASES) {
      const tool = `browser_${command}`;
      const message = `Input validation error: Invalid arguments for tool ${tool}: ${mistakes.join(", ")}`;
      expect.soft(await tools.call(tool, args), `${tool} ${JSON.stringify(args)}`).toEqual({
        content: [{ type: "text", text: message }],
        isError: true,
      });
    }
    expect(here.asked).toEqual([]);
  });

  test("without an app, the agent hears that nothing can show the page", async () => {
    const { tools, context } = await ready();
    expect(await tools.call("browser_list_hosts")).toEqual({
      content: [{ type: "text", text: "No browser hosts are connected." }],
      structuredContent: { browserHosts: [] },
    });
    for (const [tool, args, more] of [
      ["browser_list_tabs", { extra: 1 }, {}],
      ["browser_new_tab", { url: " example.com " }, {}],
      ["browser_snapshot", { browserId: TAB }, { browserId: TAB }],
    ] as const) {
      expect(await tools.call(tool, args)).toEqual({
        content: [{ type: "text", text: NOBODY.message }],
        structuredContent: { ok: false, error: NOBODY, context: { ...context, ...more } },
      });
    }
  });

  const at = { browserId: TAB };
  const USES: [command: string, given: Fields, sent: Fields, result: Fields, text: string][] = [
    ["click", { ...at, ref: "@e1" }, { button: "left", doubleClick: false, modifiers: [] }, { ref: "@e1", x: 1.5, y: 2 }, "Clicked browser element @e1."],
    ["click", { ...at, ref: "@e1", button: "right", doubleClick: true, modifiers: ["Shift"] }, {}, { ref: "@e1" }, "Clicked browser element @e1."],
    ["fill", { ...at, ref: "@e2", value: "" }, {}, { ref: "@e2" }, "Filled browser element @e2."],
    ["wait", { ...at, text: "Done" }, {}, { matched: "text" }, "Browser wait matched text."],
    ["wait", { ...at, url: "/done", timeoutMs: 30 }, {}, { matched: "url" }, "Browser wait matched url."],
    ["type", { ...at, text: "a" }, {}, {}, "Typed into the focused browser element."],
    ["type", { ...at, text: "a", ref: "@e3" }, {}, { ref: "@e3" }, "Typed into browser element @e3."],
    ["keypress", { ...at, key: "Enter" }, {}, { key: "Enter" }, "Pressed Enter in the browser."],
    ["keypress", { ...at, key: "Enter", ref: "@e3" }, {}, { key: "Enter", ref: "@e3" }, "Pressed Enter on browser element @e3."],
    ["navigate", { ...at, url: "\u00a0localhost:3000/a " }, { url: "http://localhost:3000/a" }, { url: "http://localhost:3000/a" }, "Navigated browser to http://localhost:3000/a."],
    ["navigate", { ...at, url: "HTTPS://Example.com" }, {}, { url: "https://example.com/" }, "Navigated browser to https://example.com/."],
    ["back", at, {}, {}, "Browser back complete."],
    ["forward", at, {}, {}, "Browser forward complete."],
    ["reload", at, {}, {}, "Browser reload complete."],
    ["upload", { ...at, ref: "@e1", filePaths: ["a.txt"] }, {}, { ref: "@e1", filePaths: ["/a.txt"] }, "Uploaded 1 file to browser element @e1."],
    ["upload", { ...at, ref: "@e1", filePaths: ["a", "b"] }, {}, { ref: "@e1", filePaths: ["/a", "/b"] }, "Uploaded 2 files to browser element @e1."],
    ["hover", { ...at, ref: "@e1" }, {}, { ref: "@e1" }, "Hovered browser element @e1."],
    ["select", { ...at, ref: "@e1", value: "b" }, {}, { ref: "@e1", value: "b" }, "Selected b in browser element @e1."],
    ["drag", { ...at, sourceRef: "@e1", targetRef: "@e2" }, {}, { sourceRef: "@e1", targetRef: "@e2" }, "Dragged browser element @e1 to @e2."],
    ["logs", at, { maxEntries: 50 }, { console: [{ level: "log", message: "hi", timestamp: 1 }], network: [] }, "Read 1 console log and 0 network entries."],
    ["evaluate", { ...at, function: "() => 1" }, {}, { resultJson: "1", truncated: false }, "Browser evaluate returned:\n1"],
    ["evaluate", { ...at, function: "() => 1", ref: "@e1" }, {}, { resultJson: '"a', truncated: true }, 'Browser evaluate returned:\n"a\nResult was truncated.'],
    ["scroll", { ...at, deltaX: 0, deltaY: 400.5 }, {}, { deltaX: 0, deltaY: 400.5 }, "Scrolled browser by 0, 400.5."],
    ["scroll", { ...at, deltaX: -1, deltaY: 4, ref: "@e1" }, {}, { deltaX: -1, deltaY: 4, ref: "@e1" }, "Scrolled browser element @e1 by -1, 4."],
    ["resize", { ...at, width: 1024, height: 768 }, {}, { width: 1024, height: 768 }, "Resized browser viewport to 1024x768."],
    [
      "snapshot",
      at,
      {},
      { ...PAGE, title: "", format: "aria-yaml", snapshot: "- document", truncated: false, stats: { nodeCount: 1, refCount: 0, textLength: 10 } },
      "Snapshot captured 1 node with 0 refs.\nTitle: Untitled\nURL: https://example.com/\n\n- document",
    ],
    ["close_tab", at, {}, {}, `Closed browser tab ${TAB}.`],
  ];

  test("each command reaches the app, and the agent reads what became of it", async () => {
    const { tools, context } = await ready();
    const here = await app();
    const { id } = await here.offer();
    for (const [command, given, sent, more, says] of USES) {
      const result = { command, browserId: TAB, ...more };
      const use = await during(tools, command, given, here, ok(result));
      expect.soft(use.request, command).toEqual({
        type: "browser.automation.execute.request",
        requestId: expect.stringMatching(/^browser_[0-9a-f-]{36}$/),
        subscriptionId: id,
        ...context,
        command: { command, args: { ...given, ...sent } },
      });
      expect.soft(use.result, command).toEqual({
        content: [{ type: "text", text: says }],
        structuredContent: { ok: true, result, context: { ...context, browserId: TAB } },
      });
    }
  });

  test("tabs are listed and opened with the app that has them", async () => {
    const { tools, context } = await ready();
    const here = await app();
    await here.offer({ label: " Laptop · Window 1 " });
    const [host] = await hosts(tools);
    expect(host).toEqual({ browserHostId: expect.stringMatching(/^[0-9a-f]{64}$/), label: "Laptop · Window 1", canOpenTabs: true });
    expect(text(await tools.call("browser_list_hosts"))).toBe(`Connected browser hosts\n- Laptop · Window 1 (${host!.browserHostId})`);

    const none = await during(tools, "list_tabs", {}, here, ok({ command: "list_tabs", tabs: [] }));
    expect(none.request.command).toEqual({ command: "list_tabs", args: {} });
    expect(none.result).toEqual({
      content: [{ type: "text", text: "No Paseo browser tabs are open. Call browser_new_tab to create one." }],
      structuredContent: { ok: true, result: { command: "list_tabs", tabs: [] }, context },
    });

    const tabs = [
      { browserId: TAB, ...PAGE, isActive: true },
      { browserId: OTHER_TAB, ...PAGE, title: "", isLoading: true },
    ];
    const some = await during(tools, "list_tabs", {}, here, ok({ command: "list_tabs", tabs }));
    expect(text(some.result)).toBe(
      [
        "Found 2 Paseo browser tabs. Use these browserId values for tab-scoped browser tools.",
        `- browserId=${TAB} active title="Example" url=https://example.com/ host="Laptop · Window 1"`,
        `- browserId=${OTHER_TAB} title="Untitled" url=https://example.com/ host="Laptop · Window 1"`,
      ].join("\n"),
    );
    expect(facts(some.result).result.tabs).toEqual([
      { ...tabs[0], isLoading: false, browserHost: host },
      { ...tabs[1], isActive: false, browserHost: host },
    ]);

    const plain = await during(tools, "new_tab", {}, here, opened(TAB));
    expect(plain.request.command).toEqual({ command: "new_tab", args: {} });
    const wished = { url: "example.com", browserHostId: host!.browserHostId };
    const { request, result } = await during(tools, "new_tab", wished, here, opened(TAB));
    expect(request.command).toEqual({ command: "new_tab", args: { url: "http://example.com" } });
    expect(result).toEqual({
      content: [
        {
          type: "text",
          text: `Created browser tab browserId=${TAB} url=https://example.com/ on Laptop · Window 1. Use this browserId for tab-scoped browser tools.`,
        },
      ],
      structuredContent: { ok: true, result: { command: "new_tab", browserId: TAB, workspaceId: "w", url: PAGE.url, browserHost: host }, context },
    });
  });

  test("a screenshot is a picture for the agent", async () => {
    const { tools } = await ready();
    const here = await app();
    await here.offer();
    const shot = { command: "screenshot", browserId: TAB, mimeType: "image/png", width: 2, height: 1 };
    const { request, result } = await during(tools, "screenshot", at, here, ok({ ...shot, dataBase64: "aGk=" }));
    expect(request.command.args).toEqual({ browserId: TAB, fullPage: false });
    expect(result.content).toEqual([
      { type: "text", text: "Captured browser screenshot (2x1)." },
      { type: "image", data: "aGk=", mimeType: "image/png" },
    ]);
    expect(facts(result).result).toEqual(shot);
  });

  test("what went wrong in the page is no fault of the tool", async () => {
    const { tools, context } = await ready();
    const here = await app();
    await here.offer();
    const failed = async (error: Fields, says: string) => {
      const { result } = await during(tools, "click", { ...at, ref: "@e1" }, here, { ok: false, error });
      expect(result).toEqual({
        content: [{ type: "text", text: says }],
        structuredContent: { ok: false, error: { retryable: false, ...error }, context: { ...context, browserId: TAB } },
      });
    };
    await failed({ code: "browser_stale_ref", message: "x", retryable: true }, "That browser element reference is stale. Take a new browser snapshot and try again.");
    await failed({ code: "browser_disabled", message: "x" }, "Browser tools are disabled. Enable browser tools on the host, then try again.");
    await failed({ code: "browser_tab_not_found", message: "No such tab.", retryable: false }, "No such tab.");
  });

  test("the agent hears about questions of the page", async () => {
    const { tools } = await ready();
    const here = await app();
    await here.offer();
    const one = { type: "alert", message: 'Say "hi"\n', action: "accepted", timestamp: 1 };
    const two = { type: "prompt", message: "Name?", defaultValue: "a", action: "dismissed", promptText: "b", timestamp: 2 };
    const click = { ...at, ref: "@e1" };
    const result = { command: "click", ...click };
    const single = await during(tools, "click", click, here, ok(result, [one]));
    expect(text(single.result)).toBe('Clicked browser element @e1.\nHandled browser dialog: accepted alert "Say \\"hi\\"\\n".');
    const error = { code: "browser_timeout", message: "Too slow.", retryable: true };
    const both = await during(tools, "click", click, here, { ok: false, error, dialogs: [one, two] });
    expect(text(both.result)).toBe('Too slow.\nHandled browser dialogs: accepted alert "Say \\"hi\\"\\n"; dismissed prompt "Name?".');
    expect(facts(both.result).dialogs).toEqual([one, two]);
    const list = await during(tools, "list_tabs", {}, here, ok({ command: "list_tabs", tabs: [] }, [one]));
    expect(text(list.result)).toBe("No Paseo browser tabs are open. Call browser_new_tab to create one.");
    expect(facts(list.result).dialogs).toEqual([one]);
  });

  test("with several apps the agent chooses one, and a tab stays with its app", async () => {
    const { tools } = await ready();
    const [first, second, lister] = [await app(), await app(), await app()];
    await first.offer({ label: "Laptop" });
    await second.offer();
    await lister.offer({ hostKind: "small", supportedCommands: ["list_tabs"] });
    const known = await hosts(tools);
    expect(known.map(({ label, canOpenTabs }) => [label, canOpenTabs])).toEqual([
      ["Laptop", true],
      ["desktop app · Connection 2", true],
      ["small · Connection 3", false],
    ]);
    const lines = known.map(({ browserHostId, label }) => `- ${label} (${browserHostId})`);
    expect(text(await tools.call("browser_list_hosts"))).toBe(["Connected browser hosts", ...lines].join("\n") + " (cannot open tabs)");

    const unsure = await tools.call("browser_new_tab");
    expect(text(unsure)).toBe(["Choose a browser host and retry with its browserHostId.", ...lines.slice(0, 2)].join("\n"));
    expect(facts(unsure).error).toEqual({
      code: "browser_host_ambiguous",
      message: "Choose a browser host and retry with its browserHostId.",
      retryable: false,
      browserHosts: known.slice(0, 2),
    });
    const refused = async (browserHostId: string) => facts(await tools.call("browser_new_tab", { browserHostId })).error;
    expect(await refused("nope")).toEqual({
      code: "browser_no_host",
      message: "The selected browser host is not connected. Call browser_list_hosts to choose a connected host.",
      retryable: false,
    });
    expect(await refused(known[2]!.browserHostId)).toEqual({
      code: "browser_unsupported",
      message: 'Browser automation command "new_tab" is not supported by the small.',
      retryable: false,
    });
    expect(facts(await tools.call("browser_click", { ...at, ref: "@e1" })).error).toEqual({
      code: "browser_tab_not_found",
      message: `Browser tab ${TAB} is not associated with a connected browser automation host. Call browser_list_tabs and use one of the returned browserId values.`,
      retryable: false,
    });
    for (const { asked } of [first, second, lister]) expect(asked).toEqual([]);

    await during(tools, "new_tab", { browserHostId: known[1]!.browserHostId }, second, opened(TAB));
    await during(tools, "click", { ...at, ref: "@e1" }, second, clicked(TAB));
    expect(first.asked).toEqual([]);

    const tabs = (...ids: string[]) => ok({ command: "list_tabs", tabs: ids.map((browserId) => ({ browserId, ...PAGE })) });
    const [list, ...requests] = await Promise.all([
      tools.call("browser_list_tabs"),
      first.answer(tabs(OTHER_TAB)),
      second.answer(tabs(TAB)),
      lister.answer(tabs()),
    ]);
    const found = facts(list).result.tabs as { browserId: string; browserHost: unknown }[];
    expect(found.map(({ browserId, browserHost }) => [browserId, browserHost])).toEqual([
      [OTHER_TAB, known[0]],
      [TAB, known[1]],
    ]);
    for (const { requestId, subscriptionId } of requests) expect(requestId.endsWith(`:${subscriptionId}`)).toBe(true);
    await during(tools, "click", { browserId: OTHER_TAB, ref: "@e1" }, first, clicked(OTHER_TAB));

    const pending = tools.call("browser_list_tabs");
    const slow = { code: "browser_timeout", message: "Too slow.", retryable: true };
    await Promise.all([first.answer(tabs(OTHER_TAB)), second.answer({ ok: false, error: slow }), lister.answer(tabs())]);
    expect(facts(await pending).error).toEqual(slow);

    await during(tools, "close_tab", at, second, ok({ command: "close_tab", ...at }));
    expect(facts(await tools.call("browser_back", at)).error.code).toBe("browser_tab_not_found");
  });

  test("a window that connects again has its tabs again", async () => {
    const { tools } = await ready();
    const instanceId = randomUUID();
    const [old, other] = [await app(), await app()];
    await old.offer({ instanceId, label: "Laptop" });
    await other.offer();
    const [host] = await hosts(tools);
    await during(tools, "new_tab", { browserHostId: host!.browserHostId }, old, opened(TAB));

    const pending = tools.call("browser_back", at);
    await old.next();
    const again = await app();
    const offer = await again.offer({ instanceId, label: "Laptop" });
    expect(facts(await pending).error).toEqual(LEFT);
    expect((await hosts(tools)).map(({ browserHostId }) => browserHostId)).toContain(host!.browserHostId);
    await old.client.close();
    await during(tools, "back", at, again, ok({ command: "back", ...at }));

    await offer.release();
    const gone = { ...NOBODY, message: `The app hosting browser tab ${TAB} disconnected.` };
    expect(facts(await tools.call("browser_back", at)).error).toEqual(gone);
    expect(other.asked).toEqual([]);
  });

  test("a command ends when its app leaves or says nothing", async () => {
    const { tools } = await ready();
    const here = await app();
    const offer = await here.offer();
    const released = tools.call("browser_back", at);
    await here.next();
    await offer.release();
    expect(facts(await released).error).toEqual(LEFT);

    await here.offer();
    const started = Date.now();
    const slow = await tools.call("browser_wait", { ...at, text: "a", timeoutMs: 200 });
    expect(Date.now() - started).toBeGreaterThanOrEqual(1_190);
    expect(facts(slow).error).toEqual({
      code: "browser_timeout",
      message: "The browser host did not respond within 1200ms. Try again or check the browser host.",
      retryable: true,
    });
    await here.next();

    const closed = tools.call("browser_back", at);
    await here.next();
    await here.client.close();
    expect(facts(await closed).error).toEqual(LEFT);
    expect(await hosts(tools)).toEqual([]);
  });

  test("only the app that was asked can answer", async () => {
    const { tools } = await ready();
    const [here, other] = [await app(), await app()];
    await here.offer();
    const pending = tools.call("browser_evaluate", { ...at, function: "() => 1" });
    const request = await here.next();
    const result = { command: "evaluate", ...at, truncated: false };
    other.say(request, ok({ ...result, resultJson: "1" }));
    await other.offer();
    other.say(request, ok({ ...result, resultJson: "2" }));
    await other.client.ping();
    here.say(request, ok({ ...result, resultJson: "3" }));
    expect(facts(await pending).result.resultJson).toBe("3");
  });

  test("apps from before 0.8 offer their pages when they connect", async () => {
    const { tools } = await ready();
    const old = { owned_subscriptions: false, explicit_event_subscriptions: false };
    const offer = { supportedCommands: ["back", "list_tabs", "from_the_future"] };
    const here = await app({ ...old, browser_host: offer });
    await expect.poll(async () => (await hosts(tools)).length).toBe(1);
    expect((await hosts(tools))[0]).toMatchObject({ label: "browser host · Connection 1", canOpenTabs: false });
    const { request, result } = await during(tools, "back", at, here, ok({ command: "back", ...at }));
    expect(request).not.toHaveProperty("subscriptionId");
    expect(text(result)).toBe("Browser back complete.");
    expect(text(await tools.call("browser_reload", at))).toBe('Browser automation command "reload" is not supported by the browser host.');

    await app({ browser_host: offer });
    await expect(app({ browser_host: { supportedCommands: ["from_the_future"] } })).rejects.toThrow("Invalid hello");
    expect(await hosts(tools)).toHaveLength(1);
    await here.client.close();
    await expect.poll(async () => (await hosts(tools)).length).toBe(0);
  });
});
