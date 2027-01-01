import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";

import { CHANGES, change, missed } from "./bundle.mjs";
import { usualHome } from "./own.mjs";

test("the data folder is ours, or the one from before the port was called Corso", () => {
  const user = mkdtempSync(path.join(os.tmpdir(), "corso-command-"));
  try {
    assert.equal(usualHome(user), path.join(user, ".corso"));
    mkdirSync(path.join(user, ".paseo-rs"));
    assert.equal(usualHome(user), path.join(user, ".paseo-rs"));
    mkdirSync(path.join(user, ".corso"));
    assert.equal(usualHome(user), path.join(user, ".corso"));
  } finally {
    rmSync(user, { recursive: true });
  }
});

test("what to type gets our name, and Paseo keeps its own", () => {
  const { code } = change('"Start with: paseo daemon start. Then paseo --help.","@Paseo have a look","paseo have a look"', []);
  assert.equal(code, '"Start with: corso daemon start. Then corso --help.","@Paseo have a look","paseo have a look"');
});

test("code that asks for something of ours gets it", () => {
  const { code } = change('let raw = env.PASEO_HOME ?? "~/.paseo";', []);
  assert.match(code, /^import \* as \$own from ".+own\.mjs";\nlet raw = env\.PASEO_HOME \?\? \$own\.usualHome\(\);$/);
});

test("a change that fits too often or never is told", () => {
  const found = CHANGES.map(({ times }) => times ?? 1);
  assert.deepEqual(missed(found), []);
  found[0] += 1;
  found[1] = 0;
  assert.deepEqual(missed(found).map(({ was }) => was), [CHANGES[0].times + 1, 0]);
});
