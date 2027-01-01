#!/usr/bin/env node
// Tells whether people can still download a Chromium with all security fixes. Fails when a fix has been out for more than
// 7 days, as docs/adr/2026-12-26-show-web-pages-with-chromium-on-desktops.md wants it.
//
// It looks at the list that the app reads, and not at browser/build.mjs: what was built but not published helps nobody.

import { readFileSync } from "node:fs";
import path from "node:path";
import { setTimeout } from "node:timers/promises";
import { pathToFileURL } from "node:url";

import { opened, ours } from "./browser-list.mjs";

/** Where the app gets the list too. */
const LIST = "https://github.com/kentwaitfor/corso/releases/download/browser/browser-list.json";
/** Every build of CEF, which is Chromium as a library. */
const BUILDS = "https://cef-builds.spotifycdn.com/index.json";
/** What Google gave to the extended channel. It has no list for Linux, where the numbers are the same. */
const EXTENDED = "https://chromiumdash.appspot.com/fetch_releases?channel=Extended&platform=Mac&num=100";

const DAY = 24 * 60 * 60 * 1000;
const PATIENCE = 7 * DAY;
const PLATFORMS = { "linux-x64": "linux64", "linux-arm64": "linuxarm64", "darwin-arm64": "macosarm64" };

const major = (version) => Number(version.split(".")[0]);

export function compare(one, other) {
  const [left, right] = [one, other].map((version) => version.split(".").map(Number));
  const at = left.findIndex((part, index) => part !== right[index]);
  return at < 0 ? 0 : left[at] - right[at];
}

/** The builds that could be shipped, with the time since when. */
function usable(index, system) {
  const stable = index[PLATFORMS[system]].versions.filter((build) => build.channel === "stable");
  const files = stable.flatMap(({ chromium_version: version, files }) =>
    files.filter((file) => file.type === "minimal").map((file) => ({ version, since: Date.parse(file.last_modified) })),
  );
  if (!files.length) throw new Error(`CEF's list has nothing for ${system}.`);
  return files;
}

/** Gives a line for each system, and whether it is too old. */
export function judge(list, index, extended, now) {
  const isOld = (since) => now - since > PATIENCE;
  const settled = extended.filter((release) => isOld(release.time)).map((release) => major(release.version));
  if (!settled.length) throw new Error("Google's list of the extended channel is empty.");
  return Object.keys(PLATFORMS).map((system) => {
    const shipped = list.builds.filter((build) => build.system === system).map((build) => build.version).sort(compare);
    if (!shipped.length) return { system, isLate: false, says: "nothing published" };
    const version = shipped.at(-1);
    const builds = usable(index, system);
    // A new number of Chromium counts as soon as the extended channel and CEF both have it.
    const numbers = settled.filter((number) => builds.some((build) => major(build.version) === number && isOld(build.since)));
    const wanted = Math.max(major(version), ...numbers);
    const newer = builds.filter((build) => compare(build.version, version) > 0 && major(build.version) <= wanted);
    const fitting = newer.filter((build) => major(build.version) === wanted || major(build.version) === major(version));
    if (!fitting.length) return { system, isLate: false, says: `${version} is the newest` };
    const newest = fitting.map((build) => build.version).sort(compare).at(-1);
    const days = Math.floor((now - Math.min(...fitting.map((build) => build.since))) / DAY);
    const isLate = fitting.some((build) => isOld(build.since));
    return { system, isLate, says: `${version} is published, and ${newest} could be. It has been behind for ${days} days` };
  });
}

/** Tries again, because a server that is away for a moment says nothing about the browser. */
async function read(address, isMissing) {
  for (const pause of [5_000, 60_000]) {
    try {
      return await readOnce(address, isMissing);
    } catch (error) {
      console.error(`${error.message} Trying again.`);
      await setTimeout(pause);
    }
  }
  return readOnce(address, isMissing);
}

async function readOnce(address, isMissing = () => false) {
  const answer = await fetch(address, { signal: AbortSignal.timeout(60_000) });
  if (isMissing(answer.status)) return undefined;
  if (!answer.ok) throw new Error(`${new URL(address).host} answers with ${answer.status}.`);
  return answer.text();
}

async function main() {
  const file = await read(LIST, (status) => status === 404);
  if (!file) {
    console.log("No browser is published yet.");
    return;
  }
  const keys = path.join(import.meta.dirname, "../clients/corso-browser-download/keys.txt");
  const list = opened(file, ours(readFileSync(keys, "utf8")));
  const [index, extended] = await Promise.all([read(BUILDS), read(EXTENDED)]);
  const found = judge(list, JSON.parse(index), JSON.parse(extended), Date.now());
  for (const { system, isLate, says } of found) console.log(`${isLate ? "LATE" : "ok  "} ${system}: ${says}`);
  if (found.some((system) => system.isLate)) process.exitCode = 1;
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) {
  try {
    await main();
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
}
