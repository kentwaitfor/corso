import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { chmodSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir, userInfo } from "node:os";
import path from "node:path";
import { test } from "node:test";

import { named } from "../scripts/browser-list.mjs";
import { archiveName, holdsNoPlace, pack } from "./archive.mjs";

const CEF = "156.0.35+gee5e2fa+chromium-156.0.8078.149";

function inFolder(use) {
  return async () => {
    const folder = mkdtempSync(path.join(tmpdir(), "corso-archive-"));
    try {
      await use(folder);
    } finally {
      rmSync(folder, { recursive: true });
    }
  };
}

test("the list understands the name of an archive", () => {
  const name = archiveName(CEF, undefined, "linux-x64");
  assert.equal(name, "corso-browser-156.0.8078.149-linux-x64.tar.xz");
  assert.deepEqual(named(name), { version: "156.0.8078.149", system: "linux-x64" });
  assert.deepEqual(named(archiveName(CEF, "2", "darwin-arm64")), { version: "156.0.8078.149", system: "darwin-arm64" });
  assert.throws(() => archiveName("156.0.35"), /which Chromium/);
  assert.throws(() => archiveName(CEF, "two"), /number/);
});

test("the program is at the top of the archive, and nobody's name is in it", inFolder(async (folder) => {
  const built = path.join(folder, "built");
  const program = process.platform === "darwin" ? "corso-browser-host.app/Contents/MacOS/corso-browser-host" : "corso-browser-host";
  mkdirSync(path.dirname(path.join(built, program)), { recursive: true });
  writeFileSync(path.join(built, program), "#!/bin/sh\n");
  chmodSync(path.join(built, program), 0o755);
  const archive = await pack(built, path.join(folder, "out"), archiveName(CEF));
  const told = execFileSync("tar", ["-tvf", archive], { encoding: "utf8" });
  const line = told.split("\n").find((each) => each.endsWith(` ${program}`));
  assert.match(line, /^-rwxr-xr-x/);
  const { username } = userInfo();
  if (username !== "root") assert.ok(!told.includes(username), told);
}));

test("a program with the folder of its builder is refused", inFolder(async (folder) => {
  const program = path.join(folder, "program");
  writeFileSync(program, "nothing");
  holdsNoPlace(folder, [program]);
  writeFileSync(program, `panicked at ${folder}/src/main.rs`);
  assert.throws(() => holdsNoPlace(folder, [program]), /holds the path/);
}));
