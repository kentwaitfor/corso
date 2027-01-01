import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import path from "node:path";
import { test } from "node:test";

import { following, named, opened, ours, publicHalf, signed } from "./browser-list.mjs";

const CRATE = path.join(import.meta.dirname, "../clients/corso-browser-download");
/** A key that is good for nothing but tests. The tests of the app have the same. */
const SEED = "01".repeat(32);

const build = (system, speaks, version) => ({
  system,
  speaks,
  version,
  file: `corso-browser-${version}-${system}.tar.xz`,
  size: 4,
  sha256: "ab".repeat(32),
});

test("the app and this script agree on a signed list", () => {
  const list = { number: 7, builds: [build("linux-x64", 3, "156.0.8078.149")] };
  // The tests of the app open this file.
  const file = readFileSync(path.join(CRATE, "tests/signed.json"), "utf8");
  assert.equal(signed(list, SEED), file);
  assert.deepEqual(opened(file, [publicHalf("02".repeat(32)), publicHalf(SEED)]), list);
});

test("a list that somebody changed or signed with another key is refused", () => {
  const file = signed({ number: 1, builds: [] }, SEED);
  assert.throws(() => opened(file, [publicHalf("02".repeat(32))]), /None of our keys/);
  assert.throws(() => opened(file, []), /None of our keys/);
  assert.throws(() => opened(file.replace(":1,", ":2,"), [publicHalf(SEED)]), /None of our keys/);
});

test("the keys of the app can be read", () => {
  ours(readFileSync(path.join(CRATE, "keys.txt"), "utf8"));
  assert.deepEqual(ours(`# One\n${"ab".repeat(32)}\n`), ["ab".repeat(32)]);
  assert.throws(() => ours("abc\n"), /no key: abc/);
});

test("the name of an archive says what it is", () => {
  const wanted = { version: "156.0.8078.149", system: "darwin-arm64" };
  assert.deepEqual(named("corso-browser-156.0.8078.149-darwin-arm64.tar.gz"), wanted);
  assert.deepEqual(named("corso-browser-156.0.8078.149-2-darwin-arm64.tar.xz"), wanted);
  assert.throws(() => named("corso-browser-156.0.8078.149-win32-x64.tar.gz"), /what it is for/);
  assert.throws(() => named("browser.tar.gz"), /what it is for/);
});

test("new builds replace those for the same system and the same apps", () => {
  const [old, other, older] = [build("linux-x64", 2, "1.0.0.0"), build("darwin-arm64", 2, "1.0.0.0"), build("linux-x64", 1, "1.0.0.0")];
  const fresh = build("linux-x64", 2, "1.0.0.1");
  assert.deepEqual(following(undefined, [old]), { number: 1, builds: [old] });
  assert.deepEqual(following({ number: 8, builds: [old, other, older] }, [fresh]), { number: 9, builds: [other, older, fresh] });
});
