// From Paseo 0.22.4, packages/server/src/server/plugins/lifecycle.e2e.test.ts, those about hooks that change things.
// Changed: the daemon is a program, and Paseo's fake provider is the real `claude` with a scripted model. What a plugin
// does when an agent opens is in plugin-agent-openings.e2e.test.ts.
import { execFileSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { chmod, mkdir, mkdtemp, readFile, realpath, rm, stat, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { createPaseoClient } from "@getpaseo/client";
import { expect, test } from "vitest";
import { DaemonClient } from "../support/daemon-client.ts";
import { TestDaemon } from "../support/daemon-program.ts";
import { readSavedAgent } from "../support/saved-state.ts";

test("a plugin transforms workspace creation once across receipt replays and observes its committed lifecycle", async () => {
  const directory = await mkdtemp(path.join(tmpdir(), "paseo-lifecycle-"));
  const daemon = await TestDaemon.start();
  const client = new DaemonClient({ url: `ws://127.0.0.1:${daemon.port}/ws` });
  try {
    await writeFile(
      path.join(directory, "paseo-plugin.json"),
      JSON.stringify({ id: "lifecycle", requirements: { paseo: ">=0.8.0" } }),
    );
    await writeFile(
      path.join(directory, "index.server.ts"),
      `
export default function contribute(server) {
  server.before("workspace.create", ({ request }) => {
    console.log(JSON.stringify({ hook: "workspace.before" }));
    return { ...request, title: "Created through a hook" };
  });
  server.on("workspace.created", (event) => {
    console.log(JSON.stringify({ hook: "workspace.created", event }));
  });
  server.on("workspace.archived", (event) => {
    console.log(JSON.stringify({ hook: "workspace.archived", event }));
  });
  return () => {};
}
`,
    );
    await client.connect();
    await client.fetchAgents({ subscribe: {} });
    await client.patchDaemonConfig({ pluginsEnabled: true });
    await client.installDirectoryPlugin(directory);
    const created = await client.createWorkspace({
      idempotencyKey: "plugin-workspace",
      source: { kind: "directory", path: directory },
    });
    expect(created.workspace?.name).toBe("Created through a hook");
    const workspaceId = created.workspace!.id;
    const replay = await client.createWorkspace({
      idempotencyKey: "plugin-workspace",
      source: { kind: "directory", path: directory },
    });
    expect(replay.error).toBeNull();
    expect(replay.workspace?.id).toBe(workspaceId);
    await client.archiveWorkspace(workspaceId);
    await expect
      .poll(async () => {
        const logs = await client.getPluginLogs("lifecycle");
        return logs
          .filter((entry) => {
            return entry.message.startsWith('{"hook":');
          })
          .map((entry) => {
            return JSON.parse(entry.message);
          });
      })
      .toMatchObject([
        { hook: "workspace.before" },
        { hook: "workspace.created", event: { workspace: { id: workspaceId, cwd: directory } } },
        { hook: "workspace.archived", event: { workspace: { id: workspaceId } } },
      ]);
  } finally {
    await client.close();
    await daemon.close();
    await rm(directory, { recursive: true, force: true });
  }
}, 60_000);

test("addHook transforms workspace creation once across receipt replays and observes its committed lifecycle", async () => {
  const directory = await mkdtemp(path.join(tmpdir(), "paseo-lifecycle-"));
  const daemon = await TestDaemon.start();
  const client = new DaemonClient({ url: `ws://127.0.0.1:${daemon.port}/ws` });
  try {
    await writeFile(
      path.join(directory, "paseo-plugin.json"),
      JSON.stringify({ id: "lifecycle", requirements: { paseo: ">=0.8.0" } }),
    );
    await writeFile(
      path.join(directory, "index.server.ts"),
      `
export default function contribute(server) {
  server.addHook("workspace.create.before", async ({ request }) => {
    console.log(JSON.stringify({ hook: "workspace.before" }));
    return { ...request, title: "Created through a hook" };
  });
  server.addHook("workspace.create.after", async (event) => {
    console.log(JSON.stringify({ hook: "workspace.create.after", event }));
  });
  server.addHook("workspace.archive.after", async (event) => {
    console.log(JSON.stringify({ hook: "workspace.archive.after", event }));
  });
  return () => {};
}
`,
    );
    await client.connect();
    await client.fetchAgents({ subscribe: {} });
    await client.patchDaemonConfig({ pluginsEnabled: true });
    await client.installDirectoryPlugin(directory);
    const created = await client.createWorkspace({
      idempotencyKey: "plugin-workspace",
      source: { kind: "directory", path: directory },
    });
    expect(created.workspace?.name).toBe("Created through a hook");
    const workspaceId = created.workspace!.id;
    const replay = await client.createWorkspace({
      idempotencyKey: "plugin-workspace",
      source: { kind: "directory", path: directory },
    });
    expect(replay.error).toBeNull();
    expect(replay.workspace?.id).toBe(workspaceId);
    await client.archiveWorkspace(workspaceId);
    await expect
      .poll(async () => {
        const logs = await client.getPluginLogs("lifecycle");
        return logs
          .filter((entry) => {
            return entry.message.startsWith('{"hook":');
          })
          .map((entry) => {
            return JSON.parse(entry.message);
          });
      })
      .toMatchObject([
        { hook: "workspace.before" },
        {
          hook: "workspace.create.after",
          event: { workspace: { id: workspaceId, cwd: directory } },
        },
        { hook: "workspace.archive.after", event: { workspace: { id: workspaceId } } },
      ]);
  } finally {
    await client.close();
    await daemon.close();
    await rm(directory, { recursive: true, force: true });
  }
}, 60_000);

test("metadata set at creation reaches the hooks, a before hook can add to it, and snapshots carry it", async () => {
  const directory = await mkdtemp(path.join(tmpdir(), "paseo-metadata-hooks-"));
  const daemon = await TestDaemon.start({ claude: true });
  const client = new DaemonClient({ url: `ws://127.0.0.1:${daemon.port}/ws` });
  try {
    await writeFile(
      path.join(directory, "paseo-plugin.json"),
      JSON.stringify({
        id: "metadata-hooks",
        requirements: { paseo: ">=0.22.4" },
      }),
    );
    await writeFile(
      path.join(directory, "index.server.ts"),
      `
export default function contribute(server) {
  const log = (hook, metadata) => console.log(JSON.stringify({ hook, metadata }));
  server.addHook("workspace.create.before", async ({ request }) => {
    log("workspace.create.before", request.metadata);
    return request;
  });
  server.addHook("workspace.create.after", async ({ workspace }) => {
    log("workspace.create.after", workspace.metadata);
  });
  server.addHook("agent.create.before", async ({ request }) => {
    log("agent.create.before", request.metadata);
    return { ...request, metadata: { ...request.metadata, "hook.added": true } };
  });
  server.addHook("agent.create.after", async ({ agent }) => {
    log("agent.create.after", agent.metadata);
  });
  return () => {};
}
`,
    );
    await client.connect();
    await client.fetchAgents({ subscribe: {} });
    await client.patchDaemonConfig({ pluginsEnabled: true });
    await client.installDirectoryPlugin(directory);
    const workspace = await client.createWorkspace({
      source: { kind: "directory", path: directory },
      metadata: { "linear.issue": { id: "ENG-123" } },
    });
    expect(workspace.workspace?.metadata).toEqual({ "linear.issue": { id: "ENG-123" } });
    const agent = await client.createAgent({
      provider: "claude",
      cwd: directory,
      workspaceId: workspace.workspace!.id,
      metadata: { "linear.issue": { id: "ENG-123" } },
    });
    expect(agent.metadata).toEqual({ "linear.issue": { id: "ENG-123" }, "hook.added": true });
    await expect
      .poll(async () => {
        const logs = await client.getPluginLogs("metadata-hooks");
        return logs
          .filter((entry) => entry.message.startsWith('{"hook":'))
          .map((entry) => JSON.parse(entry.message));
      })
      .toMatchObject([
        { hook: "workspace.create.before", metadata: { "linear.issue": { id: "ENG-123" } } },
        { hook: "workspace.create.after", metadata: { "linear.issue": { id: "ENG-123" } } },
        { hook: "agent.create.before", metadata: { "linear.issue": { id: "ENG-123" } } },
        {
          hook: "agent.create.after",
          metadata: { "linear.issue": { id: "ENG-123" }, "hook.added": true },
        },
      ]);
  } finally {
    await client.close();
    await daemon.close();
    await rm(directory, { recursive: true, force: true });
  }
}, 60_000);

test("agent creation hooks change the provider and environment before the session opens", async () => {
  const directory = await mkdtemp(path.join(tmpdir(), "paseo-agent-hooks-"));
  const pluginDirectory = await createHookPlugin(
    directory,
    `
  server.addHook("agent.create.before", async ({ request }) => {
    console.log(JSON.stringify({ hook: "agent.create.before", request }));
    const config = { ...request.config, provider: "claude", modeId: "bypassPermissions", model: "haiku" };
    return { ...request, config, env: { ...request.env, HOOK_CREATE: "created" } };
  });
  server.addHook("agent.create.after", async (event) => {
    console.log(JSON.stringify({ hook: "agent.create.after", event }));
  });`,
  );
  const daemon = await TestDaemon.start({ claude: true });
  const client = new DaemonClient({ url: `ws://127.0.0.1:${daemon.port}/ws` });
  try {
    await client.connect();
    await client.fetchAgents({ subscribe: {} });
    await client.patchDaemonConfig({ pluginsEnabled: true });
    await client.installDirectoryPlugin(pluginDirectory);
    const workspace = await client.createWorkspace({ source: { kind: "directory", path: directory } });
    const workspaceId = workspace.workspace!.id;
    const agent = await client.createAgent({
      provider: "codex",
      cwd: directory,
      workspaceId,
      title: "Hook test",
      systemPrompt: "Saved instructions",
      env: { OWN: "kept" },
    });
    expect(agent.provider).toBe("claude");
    await expect
      .poll(() => readSavedAgent(daemon.paseoHome, agent.id))
      .toMatchObject({ provider: "claude", config: { model: "haiku", systemPrompt: "Saved instructions" } });
    await expect
      .poll(async () => {
        const logs = await client.getPluginLogs("hook-plugin");
        return logs.filter(({ message }) => message.startsWith('{"hook":')).map(({ message }) => JSON.parse(message));
      })
      .toEqual([
        {
          hook: "agent.create.before",
          request: {
            config: {
              provider: "codex",
              cwd: directory,
              title: "Hook test",
              systemPrompt: "Saved instructions",
            },
            env: { OWN: "kept" },
            metadata: {},
            workspaceId,
          },
        },
        {
          hook: "agent.create.after",
          event: { agent: expect.objectContaining({ id: agent.id, provider: "claude" }) },
        },
      ]);
    await client.sendMessage(agent.id, 'RUN echo "own:$OWN hook:$HOOK_CREATE"');
    await client.waitForFinish(agent.id, 30_000);
    const page = await client.fetchAgentTimeline(agent.id, { direction: "tail", limit: 20 });
    expect(JSON.stringify(page.entries)).toContain("own:kept hook:created");
    await client.archiveAgent(agent.id);
  } finally {
    await client.close();
    await daemon.close();
    await rm(directory, { recursive: true, force: true });
  }
}, 60_000);

test("plugins wrap or refuse terminals and worktree setup and teardown commands", async () => {
  const root = await realpath(await mkdtemp(path.join(tmpdir(), "paseo-terminal-hooks-")));
  const repository = path.join(root, "repository");
  const pluginDirectory = path.join(root, "plugin");
  const hookLog = path.join(root, "hooks.jsonl");
  // Spaces and cmd.exe syntax in the sandbox's install path, as in `C:\Program Files (x86)`.
  const sandboxDirectory = path.join(root, "sandbox launcher (x86)");
  await mkdir(sandboxDirectory);
  const launchLog = path.join(sandboxDirectory, "launches.jsonl");
  const launcher = path.join(sandboxDirectory, "launcher.cjs");
  // The sandbox stand-in: records the argv after its own two, marks the environment, runs the rest.
  await writeFile(
    launcher,
    `const { appendFileSync } = require("node:fs");
const { spawn } = require("node:child_process");
const [log, tag, command, ...args] = process.argv.slice(2);
appendFileSync(log, JSON.stringify({ tag, command, args }) + "\\n");
const child = spawn(command, args, { stdio: "inherit", env: { ...process.env, WRAPPED: tag } });
for (const signal of ["SIGTERM", "SIGHUP", "SIGINT"]) process.on(signal, () => child.kill(signal));
child.on("exit", (code) => process.exit(code ?? 1));
`,
  );
  const wrapPrefix = [process.execPath, launcher];
  // Node one-liners read the environment the same way under bash, PowerShell, and cmd.exe.
  const setupCommand = `node -e "require('fs').writeFileSync('setup.txt', 'setup:' + process.env.HOOK_MARK + ':' + process.env.WRAPPED)"`;
  const teardownCommand = `node -e "require('fs').writeFileSync(require('path').join(process.env.PASEO_SOURCE_CHECKOUT_PATH, '..', 'teardown.txt'), 'teardown:' + process.env.HOOK_MARK + ':' + process.env.WRAPPED)"`;
  const scriptCommand = `node -e "console.log('script:' + process.env.HOOK_MARK + ':' + process.env.WRAPPED)"`;
  execFileSync("git", ["init", "-b", "main", repository], { stdio: "pipe" });
  await writeFile(
    path.join(repository, "paseo.json"),
    JSON.stringify({
      worktree: { setup: setupCommand, teardown: teardownCommand },
      scripts: { greet: { command: scriptCommand } },
    }),
  );
  execFileSync("git", ["add", "paseo.json"], { cwd: repository, stdio: "pipe" });
  execFileSync(
    "git",
    [
      "-c",
      "user.name=Test",
      "-c",
      "user.email=test@example.com",
      "-c",
      "commit.gpgsign=false",
    ].concat(["commit", "-m", "initial"]),
    { cwd: repository, stdio: "pipe" },
  );
  await mkdir(pluginDirectory);
  await writeFile(
    path.join(pluginDirectory, "paseo-plugin.json"),
    JSON.stringify({ id: "terminal-hooks", requirements: { paseo: ">=0.8.0" } }),
  );
  await writeFile(
    path.join(pluginDirectory, "index.server.ts"),
    `
import { appendFile } from "node:fs/promises";
const log = (entry) => appendFile(${JSON.stringify(hookLog)}, JSON.stringify(entry) + "\\n");
const wrap = (tag) => [...${JSON.stringify(wrapPrefix)}, ${JSON.stringify(launchLog)}, tag];
export default function contribute(server) {
  server.addHook("terminal.create.before", async ({ request }) => {
    await log({ hook: "terminal", request });
    if (request.name === "Refused") throw new Error("terminals named Refused stay closed");
    return {
      ...request,
      env: { ...request.env, HOOK_MARK: request.source + ":" + request.workspaceId },
      wrap: wrap("terminal"),
    };
  });
  server.addHook("command.run.before", async ({ request }) => {
    await log({ hook: "command", request });
    return {
      ...request,
      env: { ...request.env, HOOK_MARK: request.purpose + "-hooked" },
      wrap: wrap(request.purpose),
    };
  });
  return () => {};
}
`,
  );
  const daemon = await TestDaemon.start();
  const client = new DaemonClient({ url: `ws://127.0.0.1:${daemon.port}/ws` });
  const sdk = createPaseoClient({ url: `ws://127.0.0.1:${daemon.port}/ws` });
  try {
    await client.connect();
    await client.fetchAgents({ subscribe: {} });
    await client.patchDaemonConfig({ pluginsEnabled: true });
    expect((await client.installDirectoryPlugin(pluginDirectory)).status).toBe("running");
    await sdk.connect();
    const created = await client.createWorkspace({
      source: { kind: "worktree", cwd: repository, branchName: "hooks", worktreeSlug: "hooks" },
    });
    expect(created.error).toBeNull();
    const workspaceId = created.workspace!.id;
    const worktree = created.workspace!.workspaceDirectory;

    // Setup runs after creation, behind the wrap, with the hook's environment.
    await expect
      .poll(() => readFile(path.join(worktree, "setup.txt"), "utf8").catch(() => ""), {
        timeout: 30_000,
      })
      .toBe("setup:setup-hooked:setup");

    const program = [
      "-e",
      "console.log('program:' + process.env.HOOK_MARK + ':' + process.env.WRAPPED); setInterval(() => {}, 1000)",
    ];
    const wrapped = await sdk.terminals.create({
      workspaceId,
      name: "Wrapped",
      command: process.execPath,
      args: program,
    });
    await expect
      .poll(async () => (await wrapped.capture({ stripAnsi: true })).lines.join("\n"))
      .toContain(`program:client:${workspaceId}:terminal`);

    await expect(sdk.terminals.create({ workspaceId, name: "Refused" })).rejects.toThrow(
      "Plugin terminal-hooks terminal.create.before failed: terminals named Refused stay closed",
    );

    // A script's command is typed into a default shell, and that shell runs behind the wrap.
    await client.startWorkspaceScript(workspaceId, "greet");
    await expect
      .poll(async () => {
        const script = (await sdk.terminals.list({ workspaceId })).entries.find(
          (entry) => entry.name === "greet",
        );
        if (!script) return "";
        return (await sdk.terminals.ref(script.id).capture({ stripAnsi: true })).lines.join("\n");
      })
      .toContain(`script:script:${workspaceId}:terminal`);

    await client.archiveWorkspace(workspaceId);
    await expect
      .poll(() => readFile(path.join(root, "teardown.txt"), "utf8").catch(() => ""), {
        timeout: 30_000,
      })
      .toBe("teardown:teardown-hooked:teardown");

    const entries = readJsonLines(hookLog);
    expect(entries.filter((entry) => entry.hook === "command")).toEqual([
      {
        hook: "command",
        request: {
          workspaceId,
          cwd: worktree,
          purpose: "setup",
          command: setupCommand,
          env: expect.any(Object),
        },
      },
      {
        hook: "command",
        request: {
          workspaceId,
          cwd: worktree,
          purpose: "teardown",
          command: teardownCommand,
          env: expect.any(Object),
        },
      },
    ]);
    expect(entries.filter((entry) => entry.hook === "terminal")).toEqual([
      {
        hook: "terminal",
        request: {
          workspaceId,
          cwd: worktree,
          source: "client",
          name: "Wrapped",
          command: process.execPath,
          args: program,
          input: null,
          env: {},
        },
      },
      {
        hook: "terminal",
        request: expect.objectContaining({ source: "client", name: "Refused" }),
      },
      {
        hook: "terminal",
        request: expect.objectContaining({
          workspaceId,
          source: "script",
          name: "greet",
          command: null,
          input: scriptCommand,
        }),
      },
    ]);
    // Paseo appended what it would have run: the shell for a command, the program, the default shell.
    const launches = await readJsonLines(launchLog);
    expect(launches.map(({ tag, command }) => ({ tag, command }))).toEqual([
      { tag: "setup", command: expect.any(String) },
      { tag: "terminal", command: process.execPath },
      { tag: "terminal", command: expect.any(String) },
      { tag: "teardown", command: expect.any(String) },
    ]);
    expect(launches[0]?.args.at(-1)).toBe(setupCommand);
    expect(launches[1]?.args).toEqual(program);
    expect(launches[3]?.args.at(-1)).toBe(teardownCommand);
  } finally {
    await sdk.close();
    await client.close();
    await daemon.close();
    await rm(root, { recursive: true, force: true });
  }
}, 120_000);

test.each(["paseo.json", "daemon config"])(
  "a port script from %s runs behind the command.run.before wrap, and a refusal stops the service",
  async (source) => {
    const root = await realpath(await mkdtemp(path.join(tmpdir(), "paseo-port-script-hook-")));
    const repository = path.join(root, "repository");
    const pluginDirectory = path.join(root, "plugin");
    const hookLog = path.join(root, "hooks.jsonl");
    const refusal = path.join(root, "refuse");
    await mkdir(repository);
    const recorder = createLaunchRecorder(root);
    const ports = { web: 41_873, api: 41_874 };
    const portScript = path.join(root, "portmake");
    await writeFile(
      portScript,
      `#!/bin/sh\nif [ "$1" = web ]; then echo ${ports.web}; else echo ${ports.api}; fi\n`,
    );
    await chmod(portScript, 0o755);
    const serviceCommand = `node -e "console.log('port:' + process.env.PASEO_PORT); setInterval(() => {}, 1000)"`;
    const servicePorts = { portScript };
    await writeFile(
      path.join(repository, "paseo.json"),
      JSON.stringify({
        ...(source === "paseo.json" ? { worktree: { servicePorts } } : {}),
        scripts: {
          web: { type: "service", command: serviceCommand },
          api: { type: "service", command: serviceCommand },
        },
      }),
    );
    await mkdir(pluginDirectory);
    await writeFile(
      path.join(pluginDirectory, "paseo-plugin.json"),
      JSON.stringify({ id: "port-script-hook", requirements: { paseo: ">=0.8.0" } }),
    );
    await writeFile(
      path.join(pluginDirectory, "index.server.ts"),
      `
import { existsSync } from "node:fs";
import { appendFile } from "node:fs/promises";
export default function contribute(server) {
  server.addHook("command.run.before", async ({ request }) => {
    if (existsSync(${JSON.stringify(refusal)})) throw new Error("port scripts stay closed");
    await appendFile(${JSON.stringify(hookLog)}, JSON.stringify(request) + "\\n");
    return { ...request, wrap: ${JSON.stringify(recorder.wrap)} };
  });
  return () => {};
}
`,
    );
    const daemon = await TestDaemon.start();
    const client = new DaemonClient({
      url: `ws://127.0.0.1:${daemon.port}/ws`,
    });
    const sdk = createPaseoClient({ url: `ws://127.0.0.1:${daemon.port}/ws` });
    let createdWorkspaceId: string | undefined;
    try {
      await client.connect();
      await client.fetchAgents({ subscribe: {} });
      await client.patchDaemonConfig({ pluginsEnabled: true });
      expect((await client.installDirectoryPlugin(pluginDirectory)).status).toBe("running");
      if (source === "daemon config") {
        const configPath = path.join(daemon.paseoHome, "config.json");
        const config = JSON.parse(await readFile(configPath, "utf8"));
        await writeFile(configPath, JSON.stringify({ ...config, worktrees: { servicePorts } }));
      }
      await sdk.connect();
      const created = await client.createWorkspace({
        source: { kind: "directory", path: repository },
      });
      expect(created.error).toBeNull();
      const workspaceId = created.workspace!.id;
      createdWorkspaceId = workspaceId;

      const hookRequest = (scriptName: string) => ({
        workspaceId,
        cwd: repository,
        purpose: "port",
        command: portScript,
        env: {
          PASEO_SCRIPTNAME: scriptName,
          PASEO_WORKSPACE_ID: workspaceId,
          PASEO_BRANCH_NAME: "",
          PASEO_WORKTREE_PATH: repository,
        },
      });
      const launch = (scriptName: string) => ({
        command: portScript,
        args: [scriptName, workspaceId, "", repository],
      });
      const webService = async () =>
        (await client.listWorkspaceScripts(workspaceId)).scripts?.find(
          (script) => script.scriptName === "web",
        );
      const startWeb = async () => {
        const started = await client.startWorkspaceScript(workspaceId, "web");
        expect(started.error).toBeNull();
        await expect
          .poll(async () => {
            const terminal = sdk.terminals.ref(started.terminalId!);
            return (await terminal.capture({ stripAnsi: true })).lines.join("\n");
          })
          .toContain(`port:${ports.web}`);
      };
      const stopWeb = async () => {
        expect((await client.stopWorkspaceScript(workspaceId, "web")).error).toBeNull();
        await expect.poll(async () => (await webService())?.lifecycle).toBe("stopped");
      };

      // Starting one service allocates its peers too.
      await startWeb();
      expect(readJsonLines(hookLog)).toEqual([hookRequest("web"), hookRequest("api")]);
      expect(recorder.launches()).toEqual([launch("web"), launch("api")]);

      // A restart picks the port again.
      await stopWeb();
      await startWeb();
      expect(readJsonLines(hookLog).slice(2)).toEqual([hookRequest("web")]);
      expect(recorder.launches().slice(2)).toEqual([launch("web")]);

      await stopWeb();
      await writeFile(refusal, "");
      const refused = await client.startWorkspaceScript(workspaceId, "web");
      expect(refused.error).toContain("port scripts stay closed");
      expect((await webService())?.lifecycle).toBe("stopped");
      expect(recorder.launches()).toHaveLength(3);
    } finally {
      // Port reservations are process-wide and outlive the daemon; archiving releases them.
      if (createdWorkspaceId) await client.archiveWorkspace(createdWorkspaceId);
      await sdk.close();
      await client.close();
      await daemon.close();
      await rm(root, { recursive: true, force: true });
    }
  },
  120_000,
);

test("invalid output from an untyped plugin rejects creation before later callbacks run", async () => {
  const directory = await mkdtemp(path.join(tmpdir(), "paseo-invalid-hook-"));
  const daemon = await TestDaemon.start();
  const client = new DaemonClient({ url: `ws://127.0.0.1:${daemon.port}/ws` });
  try {
    await writeFile(
      path.join(directory, "paseo-plugin.json"),
      JSON.stringify({ id: "invalid-hook", requirements: { paseo: ">=0.8.0" } }),
    );
    await writeFile(
      path.join(directory, "index.server.ts"),
      `
export default function contribute(server) {
  server.addHook("workspace.create.before", async () => {
    return { source: { kind: "worktree", branchName: 42 } };
  });
  server.addHook("workspace.create.before", async ({ request }) => {
    console.log("Unexpected later callback");
    return request;
  });
  return () => {};
}
`,
    );
    await client.connect();
    await client.patchDaemonConfig({ pluginsEnabled: true });
    await client.installDirectoryPlugin(directory);
    const result = await client.createWorkspace({ source: { kind: "directory", path: directory } });
    expect(result.workspace).toBeNull();
    expect(result.error).toContain("Plugin invalid-hook workspace.create.before failed");
    const logs = await client.getPluginLogs("invalid-hook");
    expect(
      logs.some((entry) => {
        return entry.message.includes("Unexpected later callback");
      }),
    ).toBe(false);
  } finally {
    await client.close();
    await daemon.close();
    await rm(directory, { recursive: true, force: true });
  }
}, 60_000);

test("waiting hook failures reject the operation while notification failures are logged and later handlers run", async () => {
  const directory = await mkdtemp(path.join(tmpdir(), "paseo-hook-failures-"));
  const daemon = await TestDaemon.start();
  const client = new DaemonClient({ url: `ws://127.0.0.1:${daemon.port}/ws` });
  try {
    await writeFile(
      path.join(directory, "paseo-plugin.json"),
      JSON.stringify({
        id: "hook-failures",
        requirements: { paseo: ">=0.14.0-beta.1" },
      }),
    );
    await writeFile(
      path.join(directory, "index.server.ts"),
      `
export default function contribute(server) {
  server.addHook("workspace.create.before", async ({ request }) => {
    if (request.title === "reject") throw new Error("waiting hook rejected");
    return request;
  });
  server.addHook("workspace.create.after", async () => {
    throw new Error("notification rejected");
  });
  server.addHook("workspace.create.after", async ({ workspace }) => {
    console.log("Later notification for " + workspace.id);
  });
  return () => {};
}`,
    );
    await client.connect();
    await client.patchDaemonConfig({ pluginsEnabled: true });
    await client.installDirectoryPlugin(directory);
    const failed = await client.createWorkspace({
      title: "reject",
      source: { kind: "directory", path: directory },
    });
    expect(failed.workspace).toBeNull();
    expect(failed.error).toContain(
      "Plugin hook-failures workspace.create.before failed: waiting hook rejected",
    );
    const created = await client.createWorkspace({
      source: { kind: "directory", path: directory },
    });
    expect(created.error).toBeNull();
    expect(created.workspace?.workspaceDirectory).toBe(directory);
    await expect
      .poll(async () =>
        (await client.getPluginLogs("hook-failures")).map(({ message }) => message).join("\n"),
      )
      .toContain("Later notification for " + created.workspace!.id);
    const messages = (await client.getPluginLogs("hook-failures"))
      .map(({ message }) => message)
      .join("\n");
    expect(messages).toContain("Lifecycle hook workspace.create.after failed");
    expect(messages).toContain("notification rejected");
    expect(messages).toContain("Later notification for " + created.workspace!.id);
  } finally {
    await client.close();
    await daemon.close();
    await rm(directory, { recursive: true, force: true });
  }
}, 60_000);

test.each([false, true])(
  "worktree creation waits for plugins before its first agent and rolls back failures (firstAgentContext: %s)",
  async (withFirstAgentContext) => {
    const root = await mkdtemp(path.join(tmpdir(), "paseo-worktree-hook-"));
    const repository = path.join(root, "repository");
    execFileSync("git", ["init", "-b", "main", repository], { stdio: "pipe" });
    execFileSync(
      "git",
      [
        "-c",
        "user.name=Test",
        "-c",
        "user.email=test@example.com",
        "-c",
        "commit.gpgsign=false",
        "commit",
        "--allow-empty",
        "-m",
        "initial",
      ],
      { cwd: repository, stdio: "pipe" },
    );
    execFileSync("git", ["checkout", "-b", "plugin-base"], { cwd: repository, stdio: "pipe" });
    await writeFile(path.join(repository, "from-plugin-base.txt"), "base");
    execFileSync("git", ["add", "."], { cwd: repository, stdio: "pipe" });
    execFileSync(
      "git",
      [
        "-c",
        "user.name=Test",
        "-c",
        "user.email=test@example.com",
        "-c",
        "commit.gpgsign=false",
        "commit",
        "-m",
        "plugin base",
      ],
      { cwd: repository, stdio: "pipe" },
    );
    execFileSync("git", ["checkout", "main"], { cwd: repository, stdio: "pipe" });
    const orderFile = path.join(root, "order.jsonl");
    // Each hook records itself synchronously as it starts, so the file shows the order Paseo
    // fired the hooks. workspace.create.after is a notification Paseo does not wait for, so an
    // asynchronous write could finish after the next hook's write.
    const pluginDirectory = await createHookPlugin(
    root,
    `
  server.addHook("worktree.create.before", async ({ request }) => {
    appendFileSync(${JSON.stringify(orderFile)}, JSON.stringify({ hook: "worktree.create.before", request }) + "\\n");
    return { ...request, path: ${JSON.stringify(path.join(root, "elsewhere"))} + "/" + request.slug,
      branch: request.branch === "accept-hook" ? "plugin-branch" : request.branch,
      baseRef: request.branch === "accept-hook" ? "plugin-base" : request.baseRef };
  });
  server.addHook("worktree.create.after", async ({ worktree }) => {
    appendFileSync(${JSON.stringify(orderFile)}, JSON.stringify({ hook: "worktree.create.after", worktree }) + "\\n");
    const { writeFile } = await import("node:fs/promises");
    if (worktree.branch === "reject-hook") throw new Error("worktree rejected");
    await writeFile(worktree.path + "/plugin-ready.txt", "ready");
  });
  server.addHook("workspace.create.after", async () => {
    appendFileSync(${JSON.stringify(orderFile)}, JSON.stringify({ hook: "workspace.create.after" }) + "\\n");
  });
  server.addHook("agent.create.before", async ({ request }) => {
    appendFileSync(${JSON.stringify(orderFile)}, JSON.stringify({ hook: "agent.create.before" }) + "\\n");
    const { readFile } = await import("node:fs/promises");
    const contents = await readFile(request.config.cwd + "/plugin-ready.txt", "utf8");
    if (contents !== "ready") throw new Error("missing plugin output");
    console.log(JSON.stringify({ hook: "first-agent-ready", cwd: request.config.cwd, contents }));
    return request;
  });`);
    const daemon = await TestDaemon.start({ claude: true });
    let client = new DaemonClient({ url: `ws://127.0.0.1:${daemon.port}/ws` });
    try {
      await client.connect();
      await client.patchDaemonConfig({ pluginsEnabled: true });
      const installed = await client.installDirectoryPlugin(pluginDirectory);
      expect(installed.status).toBe("running");
      const created = await client.createWorkspace({
        ...(withFirstAgentContext
          ? {
              firstAgentContext: { prompt: "Check the initialized worktree" },
              agent: {
                provider: "claude",
                cwd: repository,
                initialPrompt: "Check the initialized worktree",
              },
            }
          : {}),
        source: {
          kind: "worktree",
          cwd: repository,
          branchName: "accept-hook",
          worktreeSlug: "accept-hook",
        },
      });
      expect(created.error).toBeNull();
      const cwd = created.workspace!.workspaceDirectory;
      expect(created.workspace!.gitRuntime?.currentBranch).toBe("plugin-branch");
      const persisted = JSON.parse(
        await readFile(path.join(daemon.paseoHome, "projects", "workspaces.v2.json"), "utf8"),
      );
      expect(persisted).toContainEqual(
        expect.objectContaining({
          workspaceId: created.workspace!.id,
          branch: "plugin-branch",
          baseBranch: "refs/heads/plugin-base",
          worktreeRoot: cwd,
        }),
      );
      expect(cwd).toBe(path.join(await realpath(root), "elsewhere", "accept-hook"));
      expect(await readFile(path.join(cwd, "from-plugin-base.txt"), "utf8")).toBe("base");
      expect(
        execFileSync("git", ["branch", "--show-current"], { cwd, encoding: "utf8" }).trim(),
      ).toBe("plugin-branch");
      expect(await readFile(path.join(cwd, "plugin-ready.txt"), "utf8")).toBe("ready");
      const firstAgent = withFirstAgentContext
        ? created.agent!
        : await client.createAgent({
            provider: "claude",
            cwd,
            workspaceId: created.workspace!.id,
          });
      expect(firstAgent).toMatchObject({
        cwd,
        workspaceId: created.workspace!.id,
        provider: "claude",
      });
      await expect
        .poll(async () =>
          (await client.getPluginLogs("hook-plugin"))
            .filter(({ message }) => message.startsWith('{"hook":"first-agent-ready"'))
            .map(({ message }) => JSON.parse(message)),
        )
        .toContainEqual({
          hook: "first-agent-ready",
          cwd,
          contents: "ready",
        });
      const records = (await readFile(orderFile, "utf8"))
        .trim()
        .split("\n")
        .map((line) => JSON.parse(line));
      expect(records.map((record) => record.hook)).toEqual([
        "worktree.create.before",
        "worktree.create.after",
        "workspace.create.after",
        "agent.create.before",
      ]);
      expect({
        ...records[1].worktree,
        sourceCheckout: await realpath(records[1].worktree.sourceCheckout),
      }).toEqual({
        path: cwd,
        branch: "plugin-branch",
        sourceCheckout: await realpath(repository),
        untrusted: false,
      });
      expect((await client.fetchWorkspaces()).entries.map((workspace) => workspace.id)).toContain(
        created.workspace!.id,
      );
      // The hook creates an untracked fixture. This flow needs to restore after disk removal.
      const archived = await client.archiveWorkspace(created.workspace!.id, undefined, {
        force: true,
      });
      expect(archived.removedDirectory).toBe(true);
      await expect(stat(cwd)).rejects.toMatchObject({ code: "ENOENT" });
      const hookRecordsBeforeRestore = await readFile(orderFile, "utf8");
      await client.close();
      await daemon.restart();
      client = new DaemonClient({ url: `ws://127.0.0.1:${daemon.port}/ws` });
      await client.connect();
      await client.restoreWorkspace(created.workspace!.id);
      expect(await readFile(path.join(cwd, "from-plugin-base.txt"), "utf8")).toBe("base");
      expect(await readFile(orderFile, "utf8")).toBe(hookRecordsBeforeRestore);
      const beforeFailure = await client.fetchWorkspaces();
      const worktreesBeforeFailure = execFileSync("git", ["worktree", "list", "--porcelain"], {
        cwd: repository,
        encoding: "utf8",
      });
      const rejected = await client.createWorkspace({
        source: {
          kind: "worktree",
          cwd: repository,
          branchName: "reject-hook",
          worktreeSlug: "reject-hook",
        },
      });
      expect(rejected.workspace).toBeNull();
      expect(rejected.error).toContain(
        "Plugin hook-plugin worktree.create.after failed: worktree rejected",
      );
      const failedRecords = (await readFile(orderFile, "utf8"))
        .trim()
        .split("\n")
        .map((line) => JSON.parse(line));
      const failedPath = failedRecords.at(-1).worktree.path;
      await expect(stat(failedPath)).rejects.toMatchObject({ code: "ENOENT" });
      expect((await client.fetchWorkspaces()).entries.map(({ id }) => id).sort()).toEqual(
        beforeFailure.entries.map(({ id }) => id).sort(),
      );
      expect(
        execFileSync("git", ["worktree", "list", "--porcelain"], {
          cwd: repository,
          encoding: "utf8",
        }),
      ).toBe(worktreesBeforeFailure);
    } finally {
      await client.close();
      await daemon.close();
      await rm(root, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 });
    }
  },
  60_000,
);

test("worktree before hook rejects unsafe destinations with plugin attribution before creating branches", async () => {
  const root = await mkdtemp(path.join(tmpdir(), "paseo-worktree-before-invalid-"));
  const repository = path.join(root, "repository");
  execFileSync("git", ["init", "-b", "main", repository], { stdio: "pipe" });
  execFileSync(
    "git",
    [
      "-c",
      "user.name=Test",
      "-c",
      "user.email=test@example.com",
      "-c",
      "commit.gpgsign=false",
      "commit",
      "--allow-empty",
      "-m",
      "initial",
    ],
    { cwd: repository, stdio: "pipe" },
  );
  const daemon = await TestDaemon.start();
  const occupied = path.join(root, "occupied");
  await mkdir(occupied);
  const destinations = [
    occupied,
    "relative/path",
    repository,
    path.join(repository, ".git", "worktree"),
    root,
    path.parse(root).root,
    daemon.userHome,
  ];
  const pluginDirectory = await createHookPlugin(
    root,
    `
  server.addHook("worktree.create.before", async ({ request }) => {
    if (request.branch === "throws") throw new Error("creation denied");
    if (request.branch === "readonly") return { ...request, repoRoot: "/different-repository" };
    return { ...request, path: ${JSON.stringify(destinations)}[Number(request.branch.slice(4))] };
  });`);
  const client = new DaemonClient({ url: `ws://127.0.0.1:${daemon.port}/ws` });
  try {
    await client.connect();
    await client.patchDaemonConfig({ pluginsEnabled: true });
    await client.installDirectoryPlugin(pluginDirectory);
    for (const branchName of [
      ...destinations.map((_, index) => `bad-${index}`),
      "throws",
      "readonly",
    ]) {
      const created = await client.createWorkspace({
        source: { kind: "worktree", cwd: repository, branchName, worktreeSlug: branchName },
      });
      expect(created.workspace).toBeNull();
      expect(created.error).toContain(
        "Plugin hook-plugin worktree.create.before failed:",
      );
      expect(
        execFileSync("git", ["branch", "--format=%(refname:short)"], {
          cwd: repository,
          encoding: "utf8",
        }).trim(),
      ).toBe("main");
      expect(
        execFileSync("git", ["worktree", "list", "--porcelain"], {
          cwd: repository,
          encoding: "utf8",
        }).match(/^worktree /gm),
      ).toHaveLength(1);
    }
    expect((await client.fetchWorkspaces()).entries).toEqual([]);
  } finally {
    await client.close();
    await daemon.close();
    await rm(root, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 });
  }
}, 60_000);

test("the placement example creates a sibling worktree, opens its first agent there, lists and archives it", async () => {
  const root = await mkdtemp(path.join(tmpdir(), "paseo-placement-example-"));
  const repository = path.join(root, "repository");
  execFileSync("git", ["init", "-b", "main", repository], { stdio: "pipe" });
  execFileSync(
    "git",
    [
      "-c",
      "user.name=Test",
      "-c",
      "user.email=test@example.com",
      "-c",
      "commit.gpgsign=false",
      "commit",
      "--allow-empty",
      "-m",
      "initial",
    ],
    { cwd: repository, stdio: "pipe" },
  );
  // From plugin-examples/worktree-placement.
  const placement = await createHookPlugin(
    root,
    `
  server.addHook("worktree.create.before", async ({ request }) => ({
    ...request,
    path: join(
      dirname(request.sourceCheckout),
      basename(request.sourceCheckout) + "." + request.branch.replaceAll("/", "-"),
    ),
  }));`,
    "worktree-placement",
  );
  const daemon = await TestDaemon.start({ claude: true });
  const client = new DaemonClient({ url: `ws://127.0.0.1:${daemon.port}/ws` });
  try {
    await client.connect();
    await client.patchDaemonConfig({ pluginsEnabled: true });
    const installed = await client.installDirectoryPlugin(placement);
    expect(installed.status).toBe("running");
    const created = await client.createWorkspace({
      source: {
        kind: "worktree",
        cwd: repository,
        branchName: "feature/x",
        worktreeSlug: "feature-x",
      },
    });
    expect(created.error).toBeNull();
    const cwd = path.join(await realpath(root), "repository.feature-x");
    expect(created.workspace!.workspaceDirectory).toBe(cwd);
    expect((await stat(cwd)).isDirectory()).toBe(true);
    expect((await client.fetchWorkspaces()).entries.map((workspace) => workspace.id)).toContain(
      created.workspace!.id,
    );
    const worktrees = await client.getPaseoWorktreeList({ cwd: repository });
    expect(worktrees.error).toBeNull();
    expect(worktrees.worktrees).toContainEqual(
      expect.objectContaining({ worktreePath: cwd, branchName: "feature/x" }),
    );
    const collision = await client.createWorkspace({
      source: {
        kind: "worktree",
        cwd: repository,
        branchName: "feature/x",
        worktreeSlug: "another-slug",
      },
    });
    expect(collision.workspace).toBeNull();
    expect(collision.error).toContain("Plugin worktree-placement worktree.create.before failed:");
    expect(collision.error).toContain("already exists");
    const agent = await client.createAgent({
      provider: "claude",
      cwd,
      workspaceId: created.workspace!.id,
    });
    expect(agent.cwd).toBe(cwd);
    await client.archiveWorkspace(created.workspace!.id);
    await expect(stat(cwd)).rejects.toMatchObject({ code: "ENOENT" });
  } finally {
    await client.close();
    await daemon.close();
    await rm(root, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 });
  }
}, 60_000);

/** A plugin with these hooks. */
async function createHookPlugin(root: string, hooks: string, id = "hook-plugin"): Promise<string> {
  const directory = path.join(root, "plugin");
  await mkdir(directory, { recursive: true });
  await writeFile(
    path.join(directory, "paseo-plugin.json"),
    JSON.stringify({ id, requirements: { paseo: ">=0.22.4" } }),
  );
  await writeFile(
    path.join(directory, "index.server.ts"),
    `import { appendFileSync } from "node:fs";
import { basename, dirname, join } from "node:path";
export default function contribute(server) {${hooks}
  return () => {};
}
`,
  );
  return directory;
}

function readJsonLines(file: string) {
  return readFileSync(file, "utf8")
    .trim()
    .split("\n")
    .map((line) => JSON.parse(line));
}

/**
 * A stand-in for a sandbox launcher. A command started behind `wrap` runs as usual, and `launches`
 * returns what each one received, with `HOOK_MARK` from its environment when set.
 */
function createLaunchRecorder(directory: string) {
  const script = path.join(directory, "launch-recorder.cjs");
  const log = path.join(directory, "launches.jsonl");
  writeFileSync(
    script,
    `const { appendFileSync } = require("node:fs");
const { spawnSync } = require("node:child_process");
const [log, command, ...args] = process.argv.slice(2);
appendFileSync(log, JSON.stringify({ command, args, mark: process.env.HOOK_MARK }) + "\\n");
const child = spawnSync(command, args, { stdio: "inherit" });
process.exit(child.status ?? 1);
`,
  );
  const wrap: [string, ...string[]] = [process.execPath, script, log];
  return { wrap, launches: () => readJsonLines(log) };
}
