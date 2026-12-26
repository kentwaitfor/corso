// This is our own test. Someone can start the daemon through a link in another folder. It must still find what came with
// it, which is beside the real file. The real `claude` runs, with a scripted model.
import { chmod, copyFile, mkdir, mkdtemp, readFile, realpath, rm, symlink, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { expect, onTestFinished, test } from "vitest";
import { createDaemonTestContext } from "../../support/daemon-test-context.ts";

const HELPER = path.join(import.meta.dirname, "../../../../crates/paseo-daemon/claude-helper");

test.skipIf(!process.env.PARITY_DAEMON)("finds its files when a link starts it", { timeout: 60_000 }, async () => {
  const root = await realpath(await mkdtemp(path.join(tmpdir(), "started-through-a-link-")));
  onTestFinished(() => rm(root, { recursive: true, force: true }));
  const [installed, links] = [path.join(root, "installed"), path.join(root, "links")];
  await mkdir(path.join(installed, "web-ui"), { recursive: true });
  await mkdir(links);
  await copyFile(process.env.PARITY_DAEMON!, path.join(installed, "paseo-daemon"));
  await writeFile(path.join(installed, "web-ui", "index.html"), "<title>The web app beside the daemon</title>");
  await symlink(HELPER, path.join(installed, "claude-helper"));
  const starts = path.join(root, "node-starts.log");
  const node = path.join(installed, "node");
  await writeFile(node, `#!/bin/sh\necho "$*" >> "${starts}"\nexec "${process.execPath}" "$@"\n`);
  await chmod(node, 0o755);
  const program = path.join(links, "paseo-daemon");
  await symlink(path.join("..", "installed", "paseo-daemon"), program);

  const { client, daemon, cleanup } = await createDaemonTestContext({
    program,
    claude: true,
    env: { PASEO_WEB_UI_ENABLED: "1" },
  });
  onTestFinished(() => cleanup());
  const page = await fetch(`http://127.0.0.1:${daemon.port}/`);
  expect(await page.text()).toContain("The web app beside the daemon");
  const { id } = await client.createAgent({ provider: "claude", cwd: daemon.workDir });
  await client.sendMessage(id, "Hello");
  expect((await client.waitForFinish(id, 30_000)).status).toBe("idle");
  // The Node beside the daemon ran the helper beside the daemon.
  expect(await readFile(starts, "utf8")).toContain(path.join(installed, "claude-helper", "helper.mjs"));
});
