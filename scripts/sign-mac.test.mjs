import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { chmodSync, copyFileSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { test } from "node:test";

import { infoPlist, PACKAGE } from "./package.mjs";
import { entitlements, isProgram, programsIn, sign, signer } from "./sign-mac.mjs";

const MAC = { skip: process.platform !== "darwin" && "needs a Mac" };

function inFolder(use) {
  return async () => {
    const folder = mkdtempSync(path.join(tmpdir(), "corso-sign-"));
    try {
      await use(folder);
    } finally {
      rmSync(folder, { recursive: true });
    }
  };
}

test("nobody signs unless the environment says who", () => {
  assert.equal(signer({}), undefined);
});

test("signing without Apple's check is only for a trial", () => {
  assert.deepEqual(signer({ CORSO_SIGNING_IDENTITY: "-" }), { identity: "-", profile: undefined, isTrial: true });
  assert.throws(() => signer({ CORSO_SIGNING_IDENTITY: "someone" }), /needs CORSO_NOTARY_PROFILE/);
  assert.throws(() => signer({ CORSO_NOTARY_PROFILE: "a login" }), /needs CORSO_SIGNING_IDENTITY/);
  assert.throws(() => signer({ CORSO_SIGNING_IDENTITY: "-", CORSO_NOTARY_PROFILE: "a login" }), /nobody signed/);
});

test("programs are found by what they are, not by their name", inFolder((folder) => {
  mkdirSync(path.join(folder, "deep/er"), { recursive: true });
  writeFileSync(path.join(folder, "deep/er/tool"), Buffer.from("cffaedfe0c000001", "hex"));
  writeFileSync(path.join(folder, "script"), "#!/bin/sh\n");
  writeFileSync(path.join(folder, "empty"), "");
  assert.deepEqual(programsIn(folder), [path.join(folder, "deep/er/tool")]);
  assert.equal(isProgram(path.join(folder, "empty")), false);
}));

test("only Node gets exceptions, and every program the hardened runtime", MAC, inFolder(async (folder) => {
  const app = path.join(folder, "Tried.app");
  const programs = path.join(app, "Contents/MacOS");
  const inner = path.join(app, "Contents/Resources/modules/tool");
  mkdirSync(programs, { recursive: true });
  mkdirSync(path.dirname(inner), { recursive: true });
  writeFileSync(path.join(app, "Contents/Info.plist"), infoPlist("0.22.4"));
  const all = [path.join(programs, PACKAGE), path.join(programs, "node"), inner];
  for (const file of all) {
    copyFileSync("/usr/bin/true", file);
    chmodSync(file, 0o755);
  }
  await sign(app, { identity: "-", isTrial: true }, folder);
  // codesign tells about a signature on the channel for errors.
  const about = (file) => execFileSync("sh", ["-c", 'codesign -d --verbose --entitlements - "$1" 2>&1', "sh", file], { encoding: "utf8" });
  for (const file of all) assert.match(about(file), /flags=.*runtime/, file);
  const names = (file) => about(file).match(/com\.apple\.security\.[\w.-]+/g) ?? [];
  assert.deepEqual(names(path.join(programs, "node")).sort(), entitlements([
    "allow-jit",
    "allow-unsigned-executable-memory",
    "disable-library-validation",
  ]).match(/com\.apple\.security\.[\w.-]+/g));
  for (const file of [all[0], inner]) assert.deepEqual(names(file), []);
}));
