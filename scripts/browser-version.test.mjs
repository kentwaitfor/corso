import assert from "node:assert/strict";
import { test } from "node:test";

import { compare, judge } from "./browser-version.mjs";

const DAY = 24 * 60 * 60 * 1000;
const NOW = Date.parse("2027-01-31T00:00:00Z");
const ago = (days) => NOW - days * DAY;

const built = (version, days, channel = "stable") => ({
  channel,
  chromium_version: version,
  files: [{ type: "minimal", last_modified: new Date(ago(days)).toISOString() }],
});

/** What it says about Linux, when this is published and these were built. */
function about(published, builds, extended = [["156.0.1.0", 60]]) {
  const list = { builds: published.map((version) => ({ system: "linux-x64", version })) };
  const all = { versions: builds };
  const index = { linux64: all, linuxarm64: all, macosarm64: all };
  const releases = extended.map(([version, days]) => ({ version, time: ago(days) }));
  return judge(list, index, releases, NOW)[0];
}

test("versions are compared by their numbers", () => {
  assert(compare("156.0.10.0", "156.0.9.9") > 0);
  assert(compare("99.0.0.0", "156.0.0.0") < 0);
  assert.equal(compare("156.0.1.0", "156.0.1.0"), 0);
});

test("the newest one is good, and so is a fix of the last days", () => {
  const old = built("156.0.1.0", 30);
  assert.deepEqual(about(["156.0.1.0"], [old]), { system: "linux-x64", isLate: false, says: "156.0.1.0 is the newest" });
  assert.equal(about(["156.0.1.0"], [old, built("156.0.2.0", 6)]).isLate, false);
  assert.match(about(["156.0.1.0"], [old, built("156.0.2.0", 6)]).says, /156\.0\.2\.0 could be\. .* 6 days/);
});

test("it is late from the first fix that is missing, not from the last", () => {
  const builds = [built("156.0.1.0", 30), built("156.0.2.0", 8), built("156.0.3.0", 1)];
  assert.equal(about(["156.0.1.0"], builds).isLate, true);
  assert.equal(about(["156.0.1.0", "156.0.2.0"], builds).isLate, false);
});

test("a new number counts when the extended channel and CEF have it", () => {
  const builds = [built("156.0.1.0", 30), built("158.0.1.0", 20), built("160.0.1.0", 9)];
  const extended = [["156.0.1.0", 60]];
  // 158 is never in the extended channel.
  assert.equal(about(["156.0.1.0"], builds, extended).isLate, false);
  assert.equal(about(["156.0.1.0"], builds, [...extended, ["160.0.1.0", 3]]).isLate, false);
  assert.equal(about(["156.0.1.0"], builds, [...extended, ["160.0.1.0", 9]]).isLate, true);
  const beta = [built("156.0.1.0", 30), built("160.0.1.0", 20, "beta")];
  assert.equal(about(["156.0.1.0"], beta, [...extended, ["160.0.1.0", 9]]).isLate, false);
});

test("a source that is empty is an error and not good news", () => {
  assert.throws(() => about(["156.0.1.0"], [built("156.0.1.0", 30)], []), /is empty/);
  assert.throws(() => about(["156.0.1.0"], []), /has nothing for/);
  assert.equal(about([], [built("156.0.1.0", 30)]).says, "nothing published");
});
